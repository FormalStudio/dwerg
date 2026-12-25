//! Tells GTK's apps what the user has set, in the keys of GNOME that they read.

use std::{
    collections::BTreeMap,
    ffi::OsStr,
    io::{self, Write},
    process::{Command, Stdio},
};

use toml::Value;

use crate::{Accent, Antialiasing, Either, Hinting, Hours, Origin, Scheme, Settings, gnome};

/// All of the keys are under it.
const FOLDER: &str = "/org/gnome/desktop/";

/// A key of GNOME's, the settings it is made from, and its value. That is nothing where GNOME has none that fits.
type Key = (&'static str, &'static [&'static str], fn(&Settings) -> Option<Value>);

const KEYS: [Key; 20] = [
    ("interface/color-scheme", &["appearance.style"], |of| {
        Some(if is_dark(of) { "prefer-dark" } else { "default" }.into())
    }),
    ("interface/gtk-theme", &["appearance.gtk3-theme", "appearance.style"], |of| {
        let name = &of.appearance.gtk3_theme;
        Some(if is_dark(of) && !name.ends_with("-dark") { format!("{name}-dark") } else { name.clone() }.into())
    }),
    ("interface/accent-color", &["appearance.accent"], |of| match of.appearance.accent {
        Either::This(Accent::Wallpaper | Accent::Theme) | Either::That(_) => None,
        Either::This(accent) => Value::try_from(accent).ok(),
    }),
    ("interface/icon-theme", &["appearance.icons"], |of| Some((&*of.appearance.icons).into())),
    ("interface/cursor-theme", &["appearance.cursor"], |of| of.appearance.cursor.as_deref().map(Value::from)),
    ("interface/cursor-size", &["appearance.cursor-size"], |of| Some(of.appearance.cursor_size.into())),
    ("interface/font-name", &["fonts.interface"], |of| Some((&*of.fonts.interface).into())),
    ("interface/document-font-name", &["fonts.document"], |of| Some((&*of.fonts.document).into())),
    ("interface/monospace-font-name", &["fonts.monospace"], |of| Some((&*of.fonts.monospace).into())),
    ("interface/text-scaling-factor", &["fonts.scale"], |of| Some(of.fonts.scale.into())),
    ("interface/font-hinting", &["fonts.hinting"], |of| {
        Some(
            match of.fonts.hinting {
                Hinting::None => "none",
                Hinting::Slight => "slight",
                Hinting::Medium => "medium",
                Hinting::Full => "full",
            }
            .into(),
        )
    }),
    ("interface/font-antialiasing", &["fonts.antialiasing"], |of| {
        Some(
            match of.fonts.antialiasing {
                Antialiasing::None => "none",
                Antialiasing::Greyscale => "grayscale",
                Antialiasing::Subpixel => "rgba",
            }
            .into(),
        )
    }),
    ("interface/enable-animations", &["motion.reduced"], |of| Some((!of.motion.reduced).into())),
    ("interface/clock-format", &["clock.format"], |of| {
        of.clock.format.map(|hours| if hours == Hours::Day { "24h" } else { "12h" }.into())
    }),
    ("wm/preferences/button-layout", &["windows.buttons", "windows.buttons-side"], |of| {
        Some(of.windows.layout().into())
    }),
    ("interface/gtk-enable-primary-paste", &["mouse.middle-click-paste"], |of| {
        Some(of.mouse.middle_click_paste.into())
    }),
    ("peripherals/mouse/double-click", &["mouse.double-click"], |of| Some(of.mouse.double_click.into())),
    ("sound/theme-name", &["appearance.sounds"], |of| Some((&*of.appearance.sounds).into())),
    ("sound/event-sounds", &["appearance.event-sounds"], |of| Some(of.appearance.event_sounds.into())),
    ("calendar/show-weekdate", &["clock.week-numbers"], |of| Some(of.clock.week_numbers.into())),
];

fn is_dark(settings: &Settings) -> bool {
    settings.appearance.style == Scheme::Dark
}

/// What the user or a plugin says, by GNOME's keys. A default is not passed on, so that what is set in GNOME stays there
/// until it is set here as well.
fn said(settings: &Settings) -> BTreeMap<&'static str, Value> {
    let is_said = |keys: &[&str]| keys.iter().any(|key| *settings.origin(key) != Origin::Default);
    let all = KEYS.iter().filter(|(_, keys, _)| is_said(keys));
    all.filter_map(|(name, _, value)| Some((*name, value(settings)?))).collect()
}

/// Writes what the settings say into the keys that GTK's apps read, and takes back what they said `before` and do not any
/// more. Only what differs is written, all of it in one step.
///
/// It starts `dconf` and waits for it, so it is not for a thread that draws. The keys are those of the user's GNOME too:
/// only a session of Dwerg's may do this.
pub fn tell_gtk(settings: &Settings, before: Option<&Settings>) -> io::Result<()> {
    tell("dconf".as_ref(), settings, before)
}

fn tell(dconf: &OsStr, settings: &Settings, before: Option<&Settings>) -> io::Result<()> {
    let (now, before) = (said(settings), before.map(said));
    if before.as_ref().map_or(now.is_empty(), |before| *before == now) {
        return Ok(());
    }
    let there = gnome::parse(&gnome::dump(dconf, FOLDER)?);
    let there = |name: &str| {
        let (folder, key) = name.rsplit_once('/')?;
        there.get(&format!("{} {key}", folder.replace('/', "."))).and_then(Option::as_ref)
    };
    let mut text = String::new();
    for (name, value) in now.iter().filter(|(name, value)| there(name) != Some(value)) {
        if let Some((folder, key)) = name.rsplit_once('/') {
            text += &format!("[{folder}]\n{key}={}\n", variant(value));
        }
    }
    if !text.is_empty() {
        let mut load = Command::new(dconf).args(["load", FOLDER]).stdin(Stdio::piped()).spawn()?;
        let sent = load.stdin.take().map_or(Ok(()), |mut to| to.write_all(text.as_bytes()));
        ended(load.wait()?)?;
        sent?;
    }
    for name in before.iter().flat_map(BTreeMap::keys).filter(|name| !now.contains_key(*name) && there(name).is_some())
    {
        ended(Command::new(dconf).args(["reset", &format!("{FOLDER}{name}")]).stdin(Stdio::null()).status()?)?;
    }
    Ok(())
}

fn ended(how: std::process::ExitStatus) -> io::Result<()> {
    if how.success() { Ok(()) } else { Err(io::Error::other(format!("dconf: {how}"))) }
}

/// A value as GLib reads it.
fn variant(value: &Value) -> String {
    match value {
        Value::String(text) => {
            let escape = |c: char| match c {
                '\'' | '\\' => format!("\\{c}"),
                c if c.is_control() => format!("\\u{:04x}", u32::from(c)),
                c => c.into(),
            };
            format!("'{}'", text.chars().map(escape).collect::<String>())
        }
        value => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use super::*;
    use crate::{gnome::tests::scripted, tests::read};

    fn stored(dir: &Path) -> Vec<String> {
        let dump = gnome::dump(dir.join("dconf").as_os_str(), FOLDER).unwrap();
        gnome::parse(&dump).into_iter().map(|(key, value)| format!("{key} {}", value.unwrap())).collect()
    }

    #[test]
    fn gtk_hears_what_was_set_and_what_was_taken_back() {
        let dir = tempfile::tempdir().unwrap();
        let program = scripted(dir.path());
        let tell = |now: &Settings, before| tell(program.as_os_str(), now, before).unwrap();
        let runs = || fs::read_to_string(dir.path().join("log")).unwrap_or_default();

        let nothing = Settings::default();
        tell(&nothing, None);
        assert_eq!(runs(), "", "a default is not GNOME's business");

        let dark = read(
            "[appearance]\nstyle = \"dark\"\naccent = \"#4385be\"\n[fonts]\nscale = 1.1\ninterface = 'Bob\\s \"11'\n\
             [mouse]\ndouble-click = 300\n[motion]\nreduced = true\n[clock]\nformat = \"12h\"\n[windows]\nbuttons-side = \"left\"\nbuttons = \"all\"",
        );
        tell(&dark, Some(&nothing));
        let wanted = [
            "interface clock-format \"12h\"",
            "interface color-scheme \"prefer-dark\"",
            "interface enable-animations false",
            "interface font-name 'Bob\\s \"11'",
            "interface gtk-theme \"adw-gtk3-dark\"",
            "interface text-scaling-factor 1.1",
            "peripherals.mouse double-click 300",
            "wm.preferences button-layout \"close,minimize,maximize:appmenu\"",
        ];
        assert_eq!(stored(dir.path()), wanted);

        fs::remove_file(dir.path().join("log")).unwrap();
        let blurred = read("appearance.blur = 0.5\nappearance.style = \"dark\"");
        let same = read("appearance.blur = 0.2\nappearance.style = \"dark\"");
        tell(&same, Some(&blurred));
        assert_eq!(runs(), "", "nothing of GTK's changed");

        tell(&dark, None);
        assert_eq!(runs(), "dump /org/gnome/desktop/\n", "all of it is there");

        tell(&same, Some(&dark));
        let left = ["interface color-scheme \"prefer-dark\"", "interface gtk-theme \"adw-gtk3-dark\""];
        assert_eq!(stored(dir.path()), left);
        tell(&nothing, Some(&same));
        assert_eq!(stored(dir.path()), [""; 0]);
    }

    #[test]
    fn a_dconf_that_fails_or_is_not_there_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let dark = read("appearance.style = \"dark\"");
        tell(dir.path().join("none").as_os_str(), &dark, None).unwrap_err();
        let error = tell("false".as_ref(), &dark, None).unwrap_err();
        assert!(error.to_string().contains("dconf"), "{error}");
    }
}
