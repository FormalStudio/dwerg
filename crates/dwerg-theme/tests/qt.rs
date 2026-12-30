//! The files for Qt's apps: what is in them, that it can be read, and that the user's own come back.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
};

use dwerg_theme::{
    Variant, palette,
    qt::{Colours, Font, Installed, Look, Themes, Writer, contrast, give_back, gnome},
};

const BLUE: [u8; 3] = [0x35, 0x84, 0xe4];
const CT: Themes = Themes { ct: true, plasma: false };
const BOTH: Installed = Installed { qt5: Some(CT), qt6: Some(CT) };

/// Flexoki by Steph Ango (MIT), in the roles of `docs/design/shared/spec.md`: light, dark.
const FLEXOKI: [(&str, &str, &str); 18] = [
    ("window", "#fffcf0", "#100f0f"),
    ("view", "#fffcf0", "#100f0f"),
    ("sidebar", "#f2f0e5", "#1c1b1a"),
    ("window-card", "#f2f0e5", "#1c1b1a"),
    ("surface", "#f2f0e5", "#1c1b1a"),
    ("card", "#e6e4d9", "#282726"),
    ("border", "#dad8ce", "#343331"),
    ("text", "#100f0f", "#cecdc3"),
    ("text-second", "#6f6e69", "#9f9d96"),
    ("accent", "#205ea6", "#4385be"),
    ("on-accent", "#fffcf0", "#fffcf0"),
    ("focus", "#205ea6", "#4385be"),
    ("danger", "#af3029", "#af3029"),
    ("success", "#66800b", "#66800b"),
    ("warning", "#ad8301", "#ad8301"),
    ("osd", "#282726", "#282726"),
    ("on-osd", "#cecdc3", "#cecdc3"),
    ("visited", "#5e409d", "#8b7ec8"),
];

fn flexoki(dark: bool) -> Colours {
    Colours::new(FLEXOKI.map(|(name, light, of_dark)| (name, if dark { of_dark } else { light })), dark)
}

fn of_gnome(dark: bool) -> Colours {
    Colours::new(gnome(BLUE, dark), dark)
}

fn look(colours: impl Fn(bool) -> Colours, dark: bool) -> Look {
    let font = |family: &str, style: &str, points| Font { family: family.into(), style: style.into(), points };
    Look {
        dark,
        light_colours: colours(false),
        dark_colours: colours(true),
        interface: font("Adwaita Sans", "", 11.),
        monospace: font("Adwaita Mono", "Semi-Bold Italic", 10.5),
        icons: Some("Adwaita".into()),
    }
}

type Theme = fn(bool) -> Colours;

struct Home(tempfile::TempDir);

impl Home {
    fn new() -> Self {
        let home = Self(tempfile::tempdir().unwrap());
        fs::create_dir(home.path("run")).unwrap();
        home
    }

    fn path(&self, below: &str) -> PathBuf {
        self.0.path().join(below)
    }

    fn variable(&self, desktop: &'static str) -> impl Fn(&str) -> Option<OsString> {
        let home = self.0.path().to_owned();
        move |name| match name {
            "HOME" => Some(home.clone().into()),
            "XDG_RUNTIME_DIR" => Some(home.join("run").into()),
            "XDG_CURRENT_DESKTOP" => Some(desktop.into()),
            _ => None,
        }
    }

    fn session(&self) -> Writer {
        Writer::start(self.variable("Dwerg")).unwrap().unwrap()
    }

    fn give_back(&self) -> Option<usize> {
        give_back(self.variable("GNOME")).unwrap()
    }

    fn write(&self, below: &str, text: &str) {
        let file = self.path(below);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    fn read(&self, below: &str) -> String {
        fs::read_to_string(self.path(below)).unwrap()
    }

    /// Every file of the user's by its name, without what Dwerg keeps for itself.
    fn files(&self) -> BTreeMap<String, String> {
        fn add(home: &Path, folder: &Path, all: &mut BTreeMap<String, String>) {
            for file in fs::read_dir(folder).unwrap().map(|file| file.unwrap().path()) {
                if file.is_dir() {
                    add(home, &file, all);
                } else {
                    let name = file.strip_prefix(home).unwrap().display().to_string();
                    all.insert(name, fs::read_to_string(file).unwrap());
                }
            }
        }
        let mut all = BTreeMap::new();
        for folder in [".config", ".local/share"].map(|name| self.path(name)).iter().filter(|folder| folder.is_dir()) {
            add(self.0.path(), folder, &mut all);
        }
        all
    }
}

fn value<'a>(text: &'a str, group: &str, key: &str) -> Option<&'a str> {
    let start = format!("[{group}]");
    let lines = text.lines().skip_while(|line| *line != start).skip(1).take_while(|line| !line.starts_with('['));
    lines.filter_map(|line| line.split_once('=')).find(|(name, _)| *name == key).map(|(_, value)| value)
}

const KDEGLOBALS: &str = ".config/kdeglobals";
const QT6CT: &str = ".config/qt6ct/qt6ct.conf";
const QT6CT_COLOURS: &str = ".config/qt6ct/colors/dwerg.conf";

/// With `DWERG_BLESS=1` the files are written instead.
#[test]
fn the_files_are_the_golden_ones() {
    let mut wrong = Vec::new();
    let all: [(&str, Theme); 2] = [("flexoki", flexoki), ("gnome-blue", of_gnome)];
    for (theme, colours) in all {
        for dark in [false, true] {
            let home = Home::new();
            home.session().tell(&look(colours, dark), BOTH).unwrap();
            let files = home.files();
            assert_eq!(files.len(), 7);
            let text: String = files.iter().map(|(name, text)| format!("=== {name}\n{text}\n")).collect();
            let text = text.replace(&*home.0.path().to_string_lossy(), "HOME");
            let name = format!("{theme}-{}.txt", if dark { "dark" } else { "light" });
            let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/qt").join(&name);
            if std::env::var_os("DWERG_BLESS").is_some_and(|bless| bless == "1") {
                fs::create_dir_all(golden.parent().unwrap()).unwrap();
                fs::write(golden, text).unwrap();
            } else if fs::read_to_string(golden).ok().as_ref() != Some(&text) {
                wrong.push(name);
            }
        }
    }
    assert!(wrong.is_empty(), "not as before: {wrong:?}. If it is right, run this with DWERG_BLESS=1");
}

fn rgb(text: &str) -> [u8; 3] {
    let parts: Vec<_> = match text.strip_prefix("#ff") {
        Some(hex) => [0, 2, 4].map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap()).to_vec(),
        None => text.split(',').map(|part| part.parse().unwrap()).collect(),
    };
    parts.try_into().unwrap()
}

/// Each pair that an app draws one on the other, in what was written for `colours`.
fn can_be_read(name: &str, colours: impl Fn(bool) -> Colours, dark: bool) {
    let home = Home::new();
    home.session().tell(&look(colours, dark), BOTH).unwrap();
    let of_kde = home.read(KDEGLOBALS);
    for group in ["Button", "Complementary", "Header", "Header][Inactive", "Selection", "Tooltip", "View", "Window"] {
        let of = |key: &str| rgb(value(&of_kde, &format!("Colors:{group}"), key).unwrap());
        for ground in ["BackgroundNormal", "BackgroundAlternate"] {
            for text in ["Normal", "Inactive", "Active", "Link", "Visited", "Negative", "Neutral", "Positive"] {
                let found = contrast(of(&format!("Foreground{text}")), of(ground));
                assert!(found >= 4.5, "{name}, dark {dark}: {text} on {ground} of {group} is {found:.2}");
            }
            for line in ["DecorationFocus", "DecorationHover"] {
                let found = contrast(of(line), of(ground));
                assert!(found >= 3., "{name}, dark {dark}: {line} on {ground} of {group} is {found:.2}");
            }
        }
    }
    let of_ct = home.read(QT6CT_COLOURS);
    for key in ["active_colors", "inactive_colors"] {
        let roles: Vec<_> = value(&of_ct, "ColorScheme", key).unwrap().split(", ").map(rgb).collect();
        assert_eq!(roles.len(), 21, "qt5ct takes no other number");
        for (text, ground) in [
            (0, 10),
            (6, 9),
            (6, 16),
            (8, 1),
            (13, 12),
            (14, 9),
            (14, 16),
            (15, 9),
            (15, 16),
            (19, 18),
            (20, 9),
            (20, 16),
        ] {
            let found = contrast(roles[text], roles[ground]);
            assert!(found >= 4.5, "{name}, dark {dark}: role {text} on {ground} is {found:.2}");
        }
    }
}

#[test]
fn every_text_can_be_read_on_what_is_behind_it() {
    let seeds = [[128; 3], [0; 3], [255; 3], [255, 0, 0], [255, 255, 0], [0, 0, 255], [0, 255, 0], BLUE];
    for dark in [false, true] {
        can_be_read("flexoki", flexoki, dark);
        for seed in seeds {
            can_be_read(&format!("gnome with {seed:?}"), |dark| Colours::new(gnome(seed, dark), dark), dark);
            for variant in [Variant::TonalSpot, Variant::Vibrant, Variant::Monochrome, Variant::Fidelity] {
                can_be_read(
                    &format!("{variant:?} of {seed:?}"),
                    |dark| Colours::new(palette(seed, variant, dark), dark),
                    dark,
                );
            }
        }
    }
}

#[test]
fn a_colour_of_the_users_is_taken_and_one_that_is_none_is_not() {
    let home = Home::new();
    let colours = |dark| {
        let own = [("window", "#112233"), ("view", "#ffffff80"), ("card", "red"), ("no-such", "#000000")];
        let own = own.map(|(name, value)| (name, value.to_owned()));
        Colours::new(gnome(BLUE, dark).chain(own), dark)
    };
    home.session().tell(&look(colours, true), BOTH).unwrap();
    let now = home.read(KDEGLOBALS);
    assert_eq!(value(&now, "Colors:Window", "BackgroundNormal"), Some("17,34,51"));
    assert_eq!(value(&now, "Colors:View", "BackgroundNormal"), Some("136,145,153"), "half of white on the window");
    assert_eq!(value(&now, "Colors:Button", "BackgroundNormal"), Some("71,71,76"));
}

const OWN_KDE: &str = "# mine\n[$Version]\nupdate_info=a\n\n[General]\nColorScheme=BreezeDark\nfont=Noto Sans,10,-1,5,50,0,0,0,0,0\nTerminalApplication=ghostty\n\n[Colors:View]\nBackgroundNormal=1,2,3\n\n[KFileDialog Settings]\nSort by=Name";
const OWN_CT: &str = "[Appearance]\nstyle=Breeze\ncolor_scheme_path=/mine.conf\ncustom_palette=false\nicon_theme=breeze\n\n[Interface]\nstylesheets=@Invalid()\n";

#[test]
fn the_users_own_files_are_kept_and_come_back() {
    let home = Home::new();
    home.write(KDEGLOBALS, OWN_KDE);
    home.write(QT6CT, OWN_CT);
    fs::set_permissions(home.path(KDEGLOBALS), fs::Permissions::from_mode(0o600)).unwrap();
    let before = home.files();
    let session = home.session();
    for dark in [true, false, true] {
        session.tell(&look(of_gnome, dark), BOTH).unwrap();
        let now = home.read(KDEGLOBALS);
        assert_eq!(value(&now, "General", "ColorScheme"), Some(if dark { "DwergDark" } else { "DwergLight" }));
        assert_eq!(value(&now, "General", "font"), Some("Adwaita Sans,11,-1,5,50,0,0,0,0,0"));
        assert_eq!(value(&now, "General", "fixed"), Some("Adwaita Mono,10.5,-1,5,63,1,0,0,0,0"));
        assert_eq!(value(&now, "General", "TerminalApplication"), Some("ghostty"));
        assert_eq!(value(&now, "KFileDialog Settings", "Sort by"), Some("Name"));
        let now = home.read(QT6CT);
        assert_eq!(value(&now, "Appearance", "custom_palette"), Some("true"));
        assert_eq!(value(&now, "Appearance", "icon_theme"), Some("Adwaita"));
        assert_eq!(value(&now, "Appearance", "style"), Some("Breeze"), "the style is the user's");
        assert_eq!(value(&now, "Interface", "stylesheets"), Some("@Invalid()"));
    }
    assert_eq!(home.give_back(), None, "it is in use");
    drop(session);
    // A shell that starts again does not take Dwerg's for the user's.
    home.session().tell(&look(flexoki, false), BOTH).unwrap();
    assert_eq!(home.give_back(), Some(7));
    assert_eq!(home.files(), before);
    let rights = fs::metadata(home.path(KDEGLOBALS)).unwrap().permissions().mode();
    assert_eq!(rights & 0o777, 0o600);
    assert_eq!(home.give_back(), Some(0));
}

#[test]
fn what_was_not_there_is_gone_again() {
    let home = Home::new();
    let session = home.session();
    session.tell(&look(of_gnome, true), BOTH).unwrap();
    assert_eq!(home.files().len(), 7);
    // qt6ct is removed from the system.
    session.tell(&look(of_gnome, true), Installed { qt6: None, ..BOTH }).unwrap();
    assert!(!home.path(QT6CT).exists() && !home.path(QT6CT_COLOURS).exists());
    drop(session);
    assert_eq!(home.give_back(), Some(5));
    assert!(home.files().is_empty());
}

#[test]
fn what_an_app_or_the_user_has_changed_since_stays() {
    let home = Home::new();
    home.write(KDEGLOBALS, OWN_KDE);
    let session = home.session();
    session.tell(&look(of_gnome, true), Installed::default()).unwrap();
    let edited = home.read(KDEGLOBALS).replace("Sort by=Name", "Sort by=Date").replace("DwergDark", "Mine");
    home.write(KDEGLOBALS, &edited);
    session.tell(&look(of_gnome, true), Installed::default()).unwrap();
    assert_eq!(home.read(KDEGLOBALS), edited, "there is nothing new to say");
    drop(session);
    home.give_back().unwrap();
    let expected = OWN_KDE.replace("Sort by=Name", "Sort by=Date").replace("BreezeDark", "Mine");
    let now = home.read(KDEGLOBALS);
    let lines = |text: &str| text.lines().filter(|line| !line.is_empty()).map(ToOwned::to_owned).collect::<Vec<_>>();
    assert_eq!(lines(&now), lines(&expected));

    // An app has made its own entry in a file that began with Dwerg's.
    let home = Home::new();
    home.session().tell(&look(of_gnome, true), Installed::default()).unwrap();
    home.write(KDEGLOBALS, &(home.read(KDEGLOBALS) + "\n[KFileDialog Settings]\nSort by=Date\n"));
    home.give_back().unwrap();
    assert_eq!(lines(&home.read(KDEGLOBALS)), ["[KFileDialog Settings]", "Sort by=Date"]);
}

#[test]
fn a_write_that_was_cut_off_loses_nothing() {
    let home = Home::new();
    home.write(KDEGLOBALS, OWN_KDE);
    let kept = ".local/state/dwerg/qt/kdeglobals";
    home.session().tell(&look(of_gnome, false), Installed::default()).unwrap();
    let light = (home.read(KDEGLOBALS), home.read(&format!("{kept}/ours")));
    home.session().tell(&look(of_gnome, true), Installed::default()).unwrap();
    let dark = (home.read(KDEGLOBALS), home.read(&format!("{kept}/ours")));
    // The power went before the file was in its place, or right after it.
    for file in [&light.0, &dark.0] {
        for goes_on in [false, true] {
            home.write(KDEGLOBALS, file);
            home.write(&format!("{kept}/before"), OWN_KDE);
            home.write(&format!("{kept}/ours"), &light.1);
            home.write(&format!("{kept}/next"), &dark.1);
            if goes_on {
                home.session().tell(&look(of_gnome, true), Installed::default()).unwrap();
                assert_eq!(home.read(KDEGLOBALS), dark.0);
            }
            home.give_back().unwrap();
            assert_eq!(home.read(KDEGLOBALS), OWN_KDE);
        }
    }
}

#[test]
fn a_link_stays_one_and_a_file_that_is_read_only_is_left_alone() {
    let home = Home::new();
    home.write("dotfiles/kdeglobals", OWN_KDE);
    home.write(QT6CT, OWN_CT);
    symlink(home.path("dotfiles/kdeglobals"), home.path(KDEGLOBALS)).unwrap();
    fs::set_permissions(home.path(QT6CT), fs::Permissions::from_mode(0o444)).unwrap();
    let session = home.session();
    let error = session.tell(&look(of_gnome, true), BOTH).unwrap_err().to_string();
    assert!(error.contains("qt6ct.conf: it is read-only"), "{error}");
    assert_eq!(home.read(QT6CT), OWN_CT);
    assert_eq!(value(&home.read("dotfiles/kdeglobals"), "General", "ColorScheme"), Some("DwergDark"));
    assert!(home.path(".config/qt5ct/qt5ct.conf").exists(), "the others have their turn");
    drop(session);
    home.give_back().unwrap();
    assert!(home.path(KDEGLOBALS).is_symlink());
    assert_eq!(home.read("dotfiles/kdeglobals"), OWN_KDE);
}

#[test]
fn kvantum_is_left_to_its_theme_in_the_right_style_and_only_when_it_is_the_users() {
    let home = Home::new();
    home.write(QT6CT, "[Appearance]\nstyle=kvantum\ncustom_palette=false\n");
    home.write(KDEGLOBALS, "[KDE]\nwidgetStyle=kvantum\n");
    let before = home.files();
    let session = home.session();
    for (dark, style) in [(true, "kvantum-dark"), (false, "kvantum"), (true, "kvantum-dark")] {
        session.tell(&look(of_gnome, dark), BOTH).unwrap();
        let now = home.read(QT6CT);
        assert_eq!(value(&now, "Appearance", "style"), Some(style));
        assert_eq!(value(&now, "Appearance", "custom_palette"), Some("false"));
        assert_eq!(value(&home.read(KDEGLOBALS), "KDE", "widgetStyle"), Some(style));
        assert!(!home.read(".config/qt5ct/qt5ct.conf").contains("style="), "nobody has chosen one there");
    }
    drop(session);
    home.give_back().unwrap();
    assert_eq!(home.files(), before);
}

/// qt6ct sees only what happens in its own folder, and its colours are one below.
#[test]
fn other_colours_alone_also_reach_qt6ct() {
    use std::os::unix::fs::MetadataExt;
    let home = Home::new();
    let session = home.session();
    session.tell(&look(of_gnome, true), BOTH).unwrap();
    let file = || fs::metadata(home.path(QT6CT)).unwrap().ino();
    let (first, text) = (file(), home.read(QT6CT));
    session.tell(&look(of_gnome, true), BOTH).unwrap();
    assert_eq!(file(), first, "nothing is new");
    // The old file is kept open, so that the new one cannot have its number.
    let _open = fs::File::open(home.path(QT6CT)).unwrap();
    session.tell(&look(flexoki, true), BOTH).unwrap();
    assert_ne!(file(), first);
    assert_eq!(home.read(QT6CT), text);
}

#[test]
fn nothing_is_written_outside_of_a_session_of_dwergs() {
    let home = Home::new();
    assert!(Writer::start(home.variable("GNOME")).unwrap().is_none());
    assert_eq!(home.give_back(), Some(0));
    assert!(home.files().is_empty());
}

#[test]
fn what_is_installed_is_found_where_distributions_have_it() {
    let root = tempfile::tempdir().unwrap();
    let find = || Installed::find(root.path(), None);
    let add = |file: &str| {
        let file = root.path().join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "").unwrap();
    };
    assert_eq!(find(), Installed::default());
    add("usr/lib/qt/plugins/platforms/libqxcb.so");
    assert_eq!(find(), Installed { qt5: Some(Themes::default()), qt6: None });
    add(&format!("usr/lib/{}-linux-gnu/qt6/plugins/platformthemes/libqt6ct.so", std::env::consts::ARCH));
    assert_eq!(find(), Installed { qt5: Some(Themes::default()), qt6: Some(CT) });
    add("usr/lib/qt/plugins/platformthemes/libqt5ct.so");
    assert_eq!(find(), BOTH);
    add("usr/lib64/qt6/plugins/platformthemes/KDEPlasmaPlatformTheme6.so");
    assert_eq!(find().qt6, Some(Themes { ct: true, plasma: true }));
    add("own/platformthemes/libqt6ct.so");
    let own = root.path().join("own");
    assert_eq!(Installed::find(Path::new("/no-such"), Some(own.as_os_str())), Installed { qt5: None, qt6: Some(CT) });
}
