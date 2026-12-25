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
    give_back(gnome.session("GNOME")).unwrap()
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
    assert_eq!((end(&gnome), gnome.keys() == before), (0, false), "it is in use");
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
        end(&gnome);
        assert_eq!((gnome.keys(), gnome.ledger()), (before.clone(), None));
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
    assert_eq!((end(&gnome), gnome.keys().len()), (0, 5));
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
