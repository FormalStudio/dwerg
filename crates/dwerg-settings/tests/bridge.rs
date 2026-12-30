//! What Dwerg lends of the user's GNOME, for GTK's apps, and that all of it comes back.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod gnome;

use dwerg_settings::{Bridge, Origin, Settings, give_back};
use gnome::Gnome;

fn settings(text: &str) -> Settings {
    let (settings, mistakes) = Settings::from_layers([(Origin::User, text.to_owned())], &Settings::default());
    assert_eq!(mistakes, []);
    settings
}

/// What a user has set in GNOME who has much of it.
const OWN: [(&str, &str); 4] = [
    ("interface/color-scheme", "'prefer-dark'"),
    ("interface/font-name", "'Geist 11'"),
    ("interface/gtk-theme", "'Colloid-Dark'"),
    ("wm/preferences/button-layout", "'close,minimize,maximize:'"),
];
/// The same user's settings here.
const HERE: &str =
    "[appearance]\nstyle = \"light\"\n[fonts]\ninterface = \"Inter 11\"\nscale = 1.1\n[windows]\nbuttons = \"close\"\n";

fn gnome() -> Gnome {
    let gnome = Gnome::new(&[], &[]);
    OWN.iter().for_each(|(key, value)| gnome.set(key, value));
    gnome
}

fn begin(gnome: &Gnome, text: &str) -> Bridge {
    let mut bridge = Bridge::start(gnome.session("Dwerg")).unwrap().unwrap();
    bridge.tell(&settings(text)).unwrap();
    bridge
}

fn end(gnome: &Gnome) -> usize {
    give_back(gnome.session("GNOME")).unwrap().unwrap()
}

#[test]
fn every_key_that_gtk_reads_has_what_the_settings_say() {
    let gnome = Gnome::new(&[], &[]);
    let mut bridge = begin(
        &gnome,
        "[appearance]\nstyle = \"dark\"\naccent = \"teal\"\nicons = \"Papirus\"\ncursor = \"Bibata\"\ncursor-size = 32\n\
         sounds = \"Yaru\"\nevent-sounds = false\n\
         [fonts]\ninterface = 'Bob\\s \"11'\ndocument = \"Geist Serif 12\"\nmonospace = \"Geist Mono 10\"\nscale = 1.1\n\
         hinting = \"full\"\nantialiasing = \"subpixel\"\n\
         [mouse]\ndouble-click = 300\nmiddle-click-paste = true\n[motion]\nreduced = true\n[clock]\nformat = \"12h\"\n\
         [windows]\nbuttons-side = \"left\"\nbuttons = \"all\"",
    );
    let wanted = [
        "interface/accent-color='teal'",
        "interface/clock-format='12h'",
        "interface/color-scheme='prefer-dark'",
        "interface/cursor-size=32",
        "interface/cursor-theme='Bibata'",
        "interface/document-font-name='Geist Serif 12'",
        "interface/enable-animations=false",
        "interface/font-antialiasing='rgba'",
        "interface/font-hinting='full'",
        "interface/font-name='Bob\\\\s \"11'",
        "interface/font-rendering='manual'",
        "interface/gtk-enable-primary-paste=true",
        "interface/gtk-theme='adw-gtk3-dark'",
        "interface/icon-theme='Papirus'",
        "interface/monospace-font-name='Geist Mono 10'",
        "interface/text-scaling-factor=1.1",
        "peripherals/mouse/double-click=300",
        "sound/event-sounds=false",
        "sound/theme-name='Yaru'",
        "wm/preferences/button-layout='close,minimize,maximize:appmenu'",
    ];
    let keys =
        |gnome: &Gnome| gnome.keys().iter().map(|key| key.replace("1.1000000000000001", "1.1")).collect::<Vec<_>>();
    assert_eq!(keys(&gnome), wanted);

    bridge
        .tell(&settings(
            "[appearance]\nstyle = \"light\"\naccent = \"#4385be\"\n[fonts]\nhinting = \"none\"\n[clock]\nformat = \"24h\"\n\
             [motion]\nreduced = false\n[windows]\nbuttons-side = \"right\"",
        ))
        .unwrap();
    // GNOME has no accent of any colour.
    let wanted = [
        "interface/clock-format='24h'",
        "interface/color-scheme='default'",
        "interface/enable-animations=true",
        "interface/font-antialiasing='grayscale'",
        "interface/font-hinting='none'",
        "interface/font-rendering='manual'",
        "interface/gtk-theme='adw-gtk3'",
        "wm/preferences/button-layout='appmenu:close'",
    ];
    let keys: Vec<_> = keys(&gnome).into_iter().filter(|key| !key.contains("font-antialiasing")).collect();
    assert_eq!(keys, wanted.iter().filter(|key| !key.contains("font-antialiasing")).copied().collect::<Vec<_>>());
}

#[test]
fn gtk_reads_what_the_user_needs_to_see_more() {
    let gnome = Gnome::new(&[], &[]);
    let _bridge = begin(&gnome, "[accessibility]\nhigh-contrast = true\nlarge-text = true");
    assert_eq!(gnome.keys(), ["a11y/interface/high-contrast=true", "interface/text-scaling-factor=1.25"]);
}

#[test]
fn gnome_is_as_it_was_after_a_session() {
    let gnome = gnome();
    let before = gnome.keys();
    let bridge = begin(&gnome, HERE);
    let during = [
        "interface/color-scheme='default'",
        "interface/font-name='Inter 11'",
        "interface/gtk-theme='adw-gtk3'",
        "interface/text-scaling-factor=1.1000000000000001",
        "wm/preferences/button-layout='appmenu:close'",
    ];
    let same = |key: &String| key.replace("=1.1000000000000001", "=1.1");
    assert_eq!(gnome.keys().iter().map(same).collect::<Vec<_>>(), during.map(|key| same(&key.into())));
    assert_eq!(give_back(gnome.session("GNOME")).unwrap(), None, "it is in use");
    assert!(gnome.keys() != before && gnome.ledger().is_some());
    drop(bridge);
    assert_eq!(end(&gnome), 5);
    assert_eq!((gnome.keys(), gnome.ledger()), (before, None));
    gnome.runs();
    assert_eq!((end(&gnome), gnome.runs()), (0, vec![]), "it ends at once when nothing is left");
}

#[test]
fn a_shell_that_starts_again_does_not_take_dwergs_values_for_the_users() {
    let gnome = gnome();
    let before = gnome.keys();
    for text in [HERE, HERE, "[fonts]\ninterface = \"Cantarell 12\"", HERE] {
        drop(begin(&gnome, text));
    }
    end(&gnome);
    assert_eq!(gnome.keys(), before);
}

#[test]
fn a_line_that_goes_gives_its_key_back() {
    let gnome = gnome();
    let before = gnome.keys();
    let mut bridge = begin(&gnome, HERE);
    bridge.tell(&settings("[fonts]\ninterface = \"Inter 11\"")).unwrap();
    let but_font = |keys: Vec<String>| keys.into_iter().filter(|key| !key.contains("font-name")).collect::<Vec<_>>();
    assert_eq!(but_font(gnome.keys()), but_font(before.clone()), "the others are back while it runs");
    assert!(gnome.keys().contains(&"interface/font-name='Inter 11'".into()));
    drop(bridge);
    // The file changes while no session is there.
    let bridge = begin(&gnome, "");
    assert_eq!((gnome.keys(), gnome.ledger()), (before, None));
    gnome.runs();
    drop(bridge);
    drop(begin(&gnome, ""));
    assert_eq!(gnome.runs(), [""; 0], "a default is not GNOME's business");
}

#[test]
fn whoever_changed_a_key_since_has_the_last_word() {
    let gnome = gnome();
    let mut bridge = begin(&gnome, HERE);
    gnome.set("interface/font-name", "'Mine 12'");
    gnome.set("interface/text-scaling-factor", "1.5");
    bridge.tell(&settings(&HERE.replace("light", "dark"))).unwrap();
    assert!(gnome.keys().contains(&"interface/font-name='Mine 12'".into()), "another setting does not write over it");
    bridge.tell(&settings(&HERE.replace("light", "dark").replace("Inter 11", "Inter 13"))).unwrap();
    assert!(gnome.keys().contains(&"interface/font-name='Inter 13'".into()), "its own does");
    drop(bridge);
    end(&gnome);
    let wanted = [
        "interface/color-scheme='prefer-dark'",
        "interface/font-name='Mine 12'",
        "interface/gtk-theme='Colloid-Dark'",
        "interface/text-scaling-factor=1.5",
        "wm/preferences/button-layout='close,minimize,maximize:'",
    ];
    assert_eq!(gnome.keys(), wanted);
}

#[test]
fn a_crash_in_the_middle_loses_nothing() {
    for after in [false, true] {
        let gnome = gnome();
        let before = gnome.keys();
        let mut bridge = Bridge::start(gnome.session("Dwerg")).unwrap().unwrap();
        for text in [HERE.to_owned(), HERE.replace("Inter 11", "Inter 13")] {
            gnome.crash(after);
            bridge.tell(&settings(&text)).unwrap_err();
            assert!(gnome.ledger().unwrap().contains("Geist 11"), "it is on the disk before anything is written");
            gnome.repair();
        }
        drop(bridge);
        gnome.runs();
        end(&gnome);
        assert_eq!((gnome.keys(), gnome.ledger()), (before.clone(), None));
        let wrote = gnome.runs().iter().any(|run| run.starts_with("load"));
        assert!(wrote, "what Dwerg wrote may still be on its way, so the old value is behind it in any case");
        // Where one good value was before that.
        let mut bridge = begin(&gnome, HERE);
        gnome.crash(after);
        bridge.tell(&settings(&HERE.replace("Inter 11", "Inter 13"))).unwrap_err();
        gnome.repair();
        let now = if after { "Inter 13" } else { "Inter 11" };
        assert!(gnome.keys().contains(&format!("interface/font-name='{now}'")));
        drop(bridge);
        end(&gnome);
        assert_eq!((gnome.keys(), gnome.ledger()), (before.clone(), None), "after the second of two");
        // Also when the way back is cut off.
        drop(begin(&gnome, HERE));
        gnome.crash(after);
        give_back(gnome.session("GNOME")).unwrap_err();
        gnome.repair();
        end(&gnome);
        assert_eq!((gnome.keys(), gnome.ledger()), (before, None));
    }
}

#[test]
fn a_locked_key_is_left_out_and_what_the_system_has_is_not_the_users() {
    let site = [("interface/gtk-theme", "'Site'"), ("interface/icon-theme", "'SiteIcons'")];
    let gnome = Gnome::new(&site, &["interface/gtk-theme"]);
    let before = gnome.keys();
    let bridge = begin(&gnome, "[appearance]\nstyle = \"dark\"\nicons = \"Papirus\"");
    let wanted =
        ["interface/color-scheme='prefer-dark'", "interface/gtk-theme='Site'", "interface/icon-theme='Papirus'"];
    assert_eq!(gnome.keys(), wanted);
    let ledger = gnome.ledger().unwrap();
    assert!(!ledger.contains("Site"), "{ledger}");
    drop(bridge);
    end(&gnome);
    assert_eq!((gnome.keys(), gnome.ledger()), (before, None));
}

#[test]
fn the_last_of_two_sessions_gives_back() {
    let gnome = gnome();
    let before = gnome.keys();
    let first = begin(&gnome, HERE);
    let second = begin(&gnome, HERE);
    drop(first);
    assert_eq!((give_back(gnome.session("GNOME")).unwrap(), gnome.keys().len()), (None, 5));
    drop(second);
    assert_eq!((end(&gnome), gnome.keys()), (5, before));
}

#[test]
fn only_a_theme_that_is_there_is_named() {
    for (name, style, wanted) in [
        ("Colloid-Dark", "dark", Some("Colloid-Dark")),
        ("Colloid-Dark", "light", Some("Colloid-Dark")),
        ("Colloid", "dark", Some("Colloid-Dark")),
        ("Colloid", "light", None),
        ("adw-gtk3", "dark", Some("adw-gtk3-dark")),
        ("HighContrast", "dark", Some("HighContrastInverse")),
        ("HighContrast", "light", Some("HighContrast")),
        ("Adwaita", "dark", Some("Adwaita-dark")),
        ("None", "dark", None),
        ("", "light", None),
    ] {
        let gnome = Gnome::new(&[], &[]);
        drop(begin(&gnome, &format!("[appearance]\nstyle = \"{style}\"\ngtk3-theme = \"{name}\"\n")));
        let theme = gnome.keys().iter().find_map(|key| Some(key.strip_prefix("interface/gtk-theme=")?.to_owned()));
        assert_eq!(theme, wanted.map(|wanted| format!("'{wanted}'")), "{name} in {style}");
    }
    let gnome = Gnome::new(&[], &[]);
    drop(begin(&gnome, "[appearance]\nicons = \"None\"\ncursor = \"Mine\"\nsounds = \"None\""));
    assert_eq!(gnome.keys(), ["interface/cursor-theme='Mine'"], "the user's own folders count too");
}

#[test]
fn nothing_is_lent_outside_of_a_session() {
    let gnome = gnome();
    let started = |session: &dyn Fn(&str) -> Option<std::ffi::OsString>| Bridge::start(session).unwrap().is_some();
    assert!(started(&gnome.session("Dwerg")) && started(&gnome.session("Dwerg:GNOME")));
    assert!(!started(&gnome.session("GNOME")) && !started(&gnome.session("")) && !started(&gnome.session("Dwergs")));
    for missing in ["DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR", "XDG_CURRENT_DESKTOP"] {
        let session = gnome.session("Dwerg");
        assert!(!started(&|name| session(name).filter(|_| name != missing)), "without {missing}");
    }
}

#[test]
fn a_dconf_that_is_not_there_is_told_and_nothing_is_lent() {
    let gnome = gnome();
    let session = gnome.session("Dwerg");
    let without = move |name: &str| if name == "PATH" { Some("/nowhere".into()) } else { session(name) };
    let mut bridge = Bridge::start(&without).unwrap().unwrap();
    // This finds the program of the container where there is one, but not its bus.
    if std::env::var_os("DWERG_DCONF").is_none() {
        bridge.tell(&settings(HERE)).unwrap_err();
        assert_eq!(gnome.ledger(), None);
    }
}

/// Whether this runs with the real `dconf`.
fn is_real() -> bool {
    std::env::var_os("DWERG_DCONF").is_some()
}

#[test]
fn what_is_still_on_its_way_when_the_shell_dies_does_not_stay() {
    if !is_real() {
        return;
    }
    let gnome = gnome();
    let before = gnome.own();
    let mut bridge = Bridge::start(gnome.session("Dwerg")).unwrap().unwrap();
    gnome.hold(true);
    let error = bridge.tell(&settings(HERE)).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    assert_eq!(gnome.own(), before, "none of it is on the disk yet");
    drop(bridge);
    let given = std::thread::scope(|both| {
        let session = gnome.session("GNOME");
        let gives = both.spawn(move || give_back(session));
        std::thread::sleep(std::time::Duration::from_secs(1));
        gnome.hold(false);
        gives.join().unwrap()
    });
    assert_eq!(given.unwrap(), Some(5));
    gnome.settle();
    assert_eq!((gnome.own(), gnome.ledger()), (before.clone(), None));

    // As long as it is held up, what was there is not forgotten.
    let bridge = begin(&gnome, HERE);
    drop(bridge);
    gnome.hold(true);
    give_back(gnome.session("GNOME")).unwrap_err();
    gnome.hold(false);
    end(&gnome);
    gnome.settle();
    assert_eq!((gnome.own(), gnome.ledger()), (before, None));
}

/// What the next test kills. Alone it does nothing.
#[test]
fn a_shell_to_be_killed() {
    let Some(path) = std::env::var_os("DWERG_DCONF_FOLDER") else { return };
    let session = move |name: &str| if name == "PATH" { Some(path.clone()) } else { std::env::var_os(name) };
    let mut bridge = Bridge::start(session).unwrap().unwrap();
    for size in (10..20).cycle() {
        bridge.tell(&settings(&HERE.replace("Inter 11", &format!("Inter {size}")))).unwrap();
        bridge.tell(&settings("[appearance]\nstyle = \"light\"\ncursor-size = 48")).unwrap();
    }
}

#[test]
fn a_shell_killed_at_any_time_leaves_gnome_as_it_was() {
    let gnome = gnome();
    let before = gnome.own();
    let mut random = 0x9e37_79b9_7f4a_7c15_u64;
    let mut lent = 0;
    let rounds = if is_real() { 300 } else { 15 };
    for round in 0..rounds {
        let session = gnome.session("Dwerg");
        let mut shell = std::process::Command::new(std::env::current_exe().unwrap());
        shell.args(["--exact", "a_shell_to_be_killed"]).stdout(std::process::Stdio::null());
        for name in ["HOME", "XDG_DATA_DIRS", "XDG_STATE_HOME", "XDG_RUNTIME_DIR", "XDG_CURRENT_DESKTOP"] {
            shell.env(name, session(name).unwrap());
        }
        shell.env("DBUS_SESSION_BUS_ADDRESS", "there").env("DWERG_DCONF_FOLDER", session("PATH").unwrap());
        let mut shell = shell.spawn().unwrap();
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        // Most from its first write on, and some while it starts.
        let start = std::time::Instant::now();
        while round % 5 != 0 && gnome.ledger().is_none() && start.elapsed().as_secs() < 20 {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        std::thread::sleep(std::time::Duration::from_micros(random % 150_000));
        shell.kill().unwrap();
        shell.wait().unwrap();
        lent += usize::from(gnome.ledger().is_some());
        end(&gnome);
        gnome.settle();
        assert_eq!((gnome.own(), gnome.ledger()), (before.clone(), None), "round {round}");
    }
    assert!(lent > rounds / 3, "only {lent} of {rounds} had lent something");
}

#[test]
fn after_a_write_that_failed_the_old_value_is_written_again() {
    let gnome = gnome();
    let mut bridge = begin(&gnome, HERE);
    gnome.crash(true);
    bridge.tell(&settings(&HERE.replace("Inter 11", "Inter 13"))).unwrap_err();
    gnome.repair();
    bridge.tell(&settings(HERE)).unwrap();
    assert!(gnome.keys().contains(&"interface/font-name='Inter 11'".into()), "{:?}", gnome.keys());
}

#[test]
fn a_dconf_that_hangs_is_not_waited_for_without_end() {
    let gnome = gnome();
    let before = gnome.keys();
    let mut bridge = Bridge::start(gnome.session("Dwerg")).unwrap().unwrap();
    gnome.hang();
    assert_eq!(bridge.tell(&settings(HERE)).unwrap_err().kind(), std::io::ErrorKind::TimedOut);
    gnome.repair();
    drop(bridge);
    end(&gnome);
    assert_eq!((gnome.keys(), gnome.ledger()), (before, None));
}

#[test]
fn one_bad_value_does_not_keep_the_others() {
    let gnome = gnome();
    let before = gnome.keys();
    drop(begin(&gnome, HERE));
    gnome.spoil("'Geist 11'", "'Geist 11");
    let error = give_back(gnome.session("GNOME")).unwrap_err().to_string();
    assert!(error.contains("/org/gnome/desktop/interface/font-name is not written"), "{error}");
    let but_font = |keys: Vec<String>| keys.into_iter().filter(|key| !key.contains("font-name")).collect::<Vec<_>>();
    assert_eq!(but_font(gnome.keys()), but_font(before.clone()));
    let ledger = gnome.ledger().unwrap();
    assert!(ledger.contains("Inter 11") && !ledger.contains("color-scheme"), "{ledger}");
    gnome.spoil("'Geist 11", "'Geist 11'");
    assert_eq!(end(&gnome), 1);
    assert_eq!((gnome.keys(), gnome.ledger()), (before, None));
}

#[test]
fn a_key_that_was_set_to_what_the_system_has_stays_set() {
    let gnome = Gnome::new(&[("interface/icon-theme", "'SiteIcons'")], &[]);
    gnome.set("interface/icon-theme", "'SiteIcons'");
    let before = gnome.own();
    assert_eq!(before, ["interface/icon-theme='SiteIcons'"]);
    drop(begin(&gnome, "[appearance]\nicons = \"Papirus\""));
    assert_eq!(gnome.own(), ["interface/icon-theme='Papirus'"]);
    end(&gnome);
    assert_eq!((gnome.own(), gnome.ledger()), (before, None));
}

#[test]
fn a_key_that_is_locked_while_it_is_lent_goes_back_when_it_can() {
    let gnome = gnome();
    let before = gnome.own();
    let mut bridge = begin(&gnome, HERE);
    gnome.lock(&["interface/font-name"]);
    bridge.tell(&settings(&HERE.replace("light", "dark").replace("Inter 11", "Inter 13"))).unwrap();
    assert!(gnome.own().contains(&"interface/color-scheme='prefer-dark'".into()), "the others go on");
    drop(bridge);
    assert_eq!(end(&gnome), 4);
    let but_font = |keys: Vec<String>| keys.into_iter().filter(|key| !key.contains("font-name")).collect::<Vec<_>>();
    assert_eq!(but_font(gnome.own()), but_font(before.clone()));
    assert!(gnome.ledger().unwrap().contains("Geist 11"));
    gnome.lock(&[]);
    assert_eq!(end(&gnome), 1);
    assert_eq!((gnome.own(), gnome.ledger()), (before, None));
}

/// After a power cut in between, nobody would know what the keys had.
#[test]
fn what_is_given_back_is_on_the_disk_before_it_is_forgotten() {
    const UNLINK: &str = if cfg!(target_arch = "x86_64") { "catch syscall unlink" } else { "catch syscall unlinkat" };
    let gnome = gnome();
    drop(begin(&gnome, HERE));
    let environment = gnome.session("GNOME");
    let names = ["HOME", "XDG_RUNTIME_DIR", "XDG_CONFIG_HOME", "XDG_STATE_HOME", "XDG_DATA_HOME", "XDG_DATA_DIRS"];
    // The script that stands in for `dconf` needs the system's programs too.
    let mut path = environment("PATH").unwrap();
    path.push(":");
    path.push(std::env::var_os("PATH").unwrap());
    let traced = std::process::Command::new("/usr/bin/gdb")
        .args(["-batch", "-ex", "set confirm off", "-ex", "catch syscall syncfs", "-ex", UNLINK])
        .args((0..40).flat_map(|n| ["-ex", if n == 0 { "run" } else { "continue" }]))
        .arg(env!("CARGO_BIN_EXE_dwerg-give-back"))
        .envs(names.iter().filter_map(|name| Some((name, environment(name)?))))
        .env("PATH", path)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&traced.stdout);
    let lines: Vec<_> = text.lines().collect();
    let last = |what: &str| lines.iter().rposition(|line| line.contains("(call to") && line.contains(what));
    let (synced, forgotten) = (last("syncfs"), last("unlink"));
    assert!(synced.is_some() && synced < forgotten, "{text}{}", String::from_utf8_lossy(&traced.stderr));
}

#[test]
fn material_changes_live_and_returns_the_selected_theme_without_touching_user_css() {
    use std::{fs, path::PathBuf};
    let gnome = gnome();
    let env = gnome.session("Dwerg");
    let home = PathBuf::from(env("HOME").unwrap());
    let json = PathBuf::from(env("XDG_STATE_HOME").unwrap()).join("dwerg/theme.json");
    let css = home.join(".config/gtk-3.0/gtk.css");
    fs::create_dir_all(css.parent().unwrap()).unwrap();
    fs::write(&css, "/* personal */").unwrap();
    let base = home.join(".themes/Custom/gtk-3.0/gtk.css");
    fs::create_dir_all(base.parent().unwrap()).unwrap();
    fs::write(&base, "").unwrap();
    let chosen = settings("appearance.gtk3-theme = 'Custom'");
    let mut bridge = Bridge::start(&env).unwrap().unwrap();
    let first = ("window { color: red; }", r##"{"light":{"text":"#ff0000"}}"##);
    bridge.tell_themed(&chosen, Some(first)).unwrap();
    let check = |slot: &str| assert!(gnome.keys().contains(&format!("interface/gtk-theme='{slot}'")));
    check(".dwerg-material-a");
    let theme = home.join(".local/share/themes/.dwerg-material-a/gtk-3.0/gtk.css");
    let rules = fs::read_to_string(theme).unwrap();
    assert!(rules.contains(base.to_str().unwrap()) && rules.ends_with(first.0));
    assert!(fs::read_to_string(&json).unwrap().contains(first.1));
    bridge.tell_themed(&chosen, Some(first)).unwrap();
    check(".dwerg-material-a");
    bridge.tell_themed(&chosen, Some(("window { color: blue; }", "{}"))).unwrap();
    check(".dwerg-material-b");
    bridge.tell(&chosen).unwrap();
    check("Custom");
    assert!(!json.exists());
    fs::write(&json, "{}").unwrap();
    bridge.tell_themed(&chosen, Some(first)).unwrap();
    bridge.tell(&chosen).unwrap();
    assert_eq!(fs::read_to_string(&json).unwrap(), "{}");
    assert_eq!(fs::read_to_string(css).unwrap(), "/* personal */");
    drop(bridge);
    end(&gnome);
    check("Colloid-Dark");
}
