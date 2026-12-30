//! What an app is told of the settings, on a bus with a stand-in for GTK's backend, which has keys of its own.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use async_io::block_on;
use zbus::{
    Connection, MessageStream, Proxy,
    connection::Builder,
    export::ordered_stream::OrderedStreamExt,
    interface,
    object_server::SignalEmitter,
    zvariant::{OwnedValue, Value},
};

const NAME: &str = "org.freedesktop.impl.portal.desktop.dwerg";
const PATH: &str = "/org/freedesktop/portal/desktop";
const INTERFACE: &str = "org.freedesktop.impl.portal.Settings";
const LOOK: &str = "org.freedesktop.appearance";
const GNOME: &str = "org.gnome.desktop.interface";

type Namespaces = HashMap<String, HashMap<String, OwnedValue>>;

struct Runs(Child);

impl Drop for Runs {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

fn start(command: &mut Command) -> Runs {
    #[allow(clippy::disallowed_methods, reason = "this process is no compositor that has to protect what it starts")]
    Runs(command.stdout(Stdio::piped()).spawn().unwrap())
}

/// Says that light is chosen, which is not what the user's file has.
struct Gtk;

#[interface(name = "org.freedesktop.impl.portal.Settings")]
impl Gtk {
    fn read_all(&self, _namespaces: Vec<String>) -> Namespaces {
        let one = |key: &str, value: Value<'_>| HashMap::from([(key.to_owned(), value.try_to_owned().unwrap())]);
        [(LOOK, one("color-scheme", 0_u32.into())), (GNOME, one("font-name", "Inter 11".into()))]
            .map(|(name, keys)| (name.to_owned(), keys))
            .into()
    }

    fn read(&self, _namespace: &str, _key: &str) -> OwnedValue {
        Value::from("Inter 11").try_to_owned().unwrap()
    }

    #[zbus(signal)]
    async fn setting_changed(to: &SignalEmitter<'_>, namespace: &str, key: &str, value: Value<'_>) -> zbus::Result<()>;
}

const FRONTEND: &str = "org.freedesktop.portal.Desktop";

fn portal(home: &Path) -> Command {
    let mut portal = Command::new(env!("CARGO_BIN_EXE_dwerg-portal"));
    portal.env("DBUS_SESSION_BUS_ADDRESS", address(home)).env("HOME", home);
    // Its `dconf` is the one of the test.
    let path = std::env::join_paths([home.join("bin"), "/usr/bin".into(), "/bin".into()]).unwrap();
    portal.env("PATH", path);
    portal.env_remove("XDG_CONFIG_HOME").env_remove("XDG_STATE_HOME");
    portal
}

fn address(home: &Path) -> String {
    format!("unix:path={}", home.join("bus").display())
}

struct Desk {
    app: Connection,
    gtk: Connection,
    _portal: Runs,
    _bus: Runs,
}

impl Desk {
    /// Does not wait for the portal.
    fn begin(home: &Path) -> Self {
        let desk = Self::without_frontend(home);
        block_on(desk.app.request_name(FRONTEND)).unwrap();
        desk
    }

    /// Whose `app` has no name yet.
    fn without_frontend(home: &Path) -> Self {
        let address = address(home);
        let mut bus = start(Command::new("dbus-daemon").args([
            "--session",
            "--nofork",
            "--print-address",
            "--address",
            &address,
        ]));
        // It listens once it has said where.
        BufReader::new(bus.0.stdout.take().unwrap()).read_line(&mut String::new()).unwrap();
        let on_bus = || Builder::address(&*address).unwrap();
        let gtk = on_bus().name("org.freedesktop.impl.portal.desktop.gtk").unwrap().serve_at(PATH, Gtk).unwrap();
        let gtk = block_on(gtk.build()).unwrap();
        let app = block_on(on_bus().build()).unwrap();
        Self { app, gtk, _portal: start(&mut portal(home)), _bus: bus }
    }

    fn start(home: &Path) -> Self {
        let desk = Self::begin(home);
        desk.waits_for_portal();
        desk
    }

    fn waits_for_portal(&self) {
        let names = block_on(zbus::fdo::DBusProxy::new(&self.app)).unwrap();
        let begin = Instant::now();
        while !block_on(names.name_has_owner(NAME.try_into().unwrap())).unwrap() {
            assert!(begin.elapsed() < Duration::from_secs(20), "the portal does not come");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn portals_owner(&self) -> String {
        let names = block_on(zbus::fdo::DBusProxy::new(&self.app)).unwrap();
        block_on(names.get_name_owner(NAME.try_into().unwrap())).unwrap().to_string()
    }

    fn portal(&self) -> Proxy<'_> {
        block_on(Proxy::new(&self.app, NAME, PATH, INTERFACE)).unwrap()
    }

    fn all(&self, namespaces: &[&str]) -> Namespaces {
        block_on(self.portal().call("ReadAll", &(namespaces,))).unwrap()
    }

    fn read(&self, namespace: &str, key: &str) -> zbus::Result<OwnedValue> {
        block_on(self.portal().call("Read", &(namespace, key)))
    }
}

fn write(home: &Path, text: &str) {
    fs::create_dir_all(home.join(".config/dwerg")).unwrap();
    let new = home.join(".config/dwerg/new");
    fs::write(&new, text).unwrap();
    fs::rename(new, home.join(".config/dwerg/settings.toml")).unwrap();
}

#[test]
fn an_app_reads_the_users_look_and_gnomes_keys() {
    let home = tempfile::tempdir().unwrap();
    write(home.path(), "[appearance]\nstyle = \"dark\"\naccent = \"#ff0080\"\n[motion]\nreduced = true\n");
    let desk = Desk::start(home.path());
    assert_eq!(u32::try_from(desk.read(LOOK, "color-scheme").unwrap()).unwrap(), 1);
    assert_eq!(<(f64, f64, f64)>::try_from(desk.read(LOOK, "accent-color").unwrap()).unwrap(), (1., 0., 128. / 255.));
    assert_eq!(u32::try_from(desk.read(LOOK, "contrast").unwrap()).unwrap(), 0);
    assert_eq!(u32::try_from(desk.read(LOOK, "reduced-motion").unwrap()).unwrap(), 1);
    assert!(desk.read(LOOK, "no-such-key").is_err());
    let font = desk.read(GNOME, "font-name").unwrap();
    assert_eq!(<&str>::try_from(&font).unwrap(), "Inter 11");

    let all = desk.all(&[]);
    assert_eq!(u32::try_from(&all[LOOK]["color-scheme"]).unwrap(), 1);
    assert_eq!(all[LOOK].len(), 4);
    assert!(all[GNOME].contains_key("font-name"));
    assert!(desk.all(&["org.freedesktop.*"]).contains_key(LOOK));
    assert!(desk.all(&[LOOK]).contains_key(LOOK));
    assert!(!desk.all(&["org.gnome.*"]).contains_key(LOOK));
}

#[test]
fn an_app_hears_of_each_change_once_and_only_from_the_users_file() {
    let home = tempfile::tempdir().unwrap();
    write(home.path(), "[appearance]\nstyle = \"dark\"\n");
    let desk = Desk::start(home.path());
    let rule = "type='signal',sender='org.freedesktop.impl.portal.desktop.dwerg',member='SettingChanged'";
    let mut heard = block_on(MessageStream::for_match_rule(rule, &desk.app, None)).unwrap();
    let mut next = || {
        let message = block_on(heard.next()).unwrap().unwrap();
        let (namespace, key, value): (String, String, OwnedValue) = message.body().deserialize().unwrap();
        (namespace, key, value)
    };

    let to = SignalEmitter::new(&desk.gtk, PATH).unwrap();
    let gtk = |namespace, key, value| block_on(Gtk::setting_changed(&to, namespace, key, value)).unwrap();
    gtk(LOOK, "color-scheme", 0_u32.into());
    gtk(GNOME, "font-name", "Inter 12".into());
    let (namespace, key, value) = next();
    assert_eq!((&*namespace, &*key, <&str>::try_from(&value).unwrap()), (GNOME, "font-name", "Inter 12"));

    write(home.path(), "[appearance]\nstyle = \"light\"\n");
    let (namespace, key, value) = next();
    assert_eq!((&*namespace, &*key, u32::try_from(&value).unwrap()), (LOOK, "color-scheme", 0));
    write(home.path(), "[appearance]\nstyle = \"light\"\naccent = \"red\"\n");
    let (_, key, value) = next();
    assert_eq!(key, "accent-color");
    assert_eq!(value, desk.read(LOOK, "accent-color").unwrap());
    write(home.path(), "[appearance]\nstyle = \"light\"\naccent = \"red\"\n[accessibility]\nhigh-contrast = true\n");
    let (namespace, key, value) = next();
    assert_eq!((&*namespace, &*key, u32::try_from(&value).unwrap()), (LOOK, "contrast", 1));
    assert_eq!(u32::try_from(desk.read(LOOK, "contrast").unwrap()).unwrap(), 1);
}

#[test]
fn a_second_portal_ends_and_the_first_still_answers() {
    let home = tempfile::tempdir().unwrap();
    write(home.path(), "[appearance]\nstyle = \"dark\"\n");
    let desk = Desk::start(home.path());
    let first = desk.portals_owner();
    let mut second = start(&mut portal(home.path()));
    let begin = Instant::now();
    let ended = loop {
        if let Some(status) = second.0.try_wait().unwrap() {
            break status;
        }
        assert!(begin.elapsed() < Duration::from_secs(10), "the second portal stays");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(ended.code(), Some(1));
    assert_eq!(desk.portals_owner(), first);
    assert_eq!(u32::try_from(desk.read(LOOK, "color-scheme").unwrap()).unwrap(), 1);
}

/// The frontend makes what it asks us with before it has its own name, and keeps it.
#[test]
fn a_frontend_that_takes_its_name_late_reads_and_hears_the_settings() {
    let home = tempfile::tempdir().unwrap();
    write(home.path(), "[appearance]\nstyle = \"dark\"\n");
    let desk = Desk::without_frontend(home.path());
    desk.waits_for_portal();
    let portal = desk.portal();
    assert_eq!(block_on(portal.get_property::<u32>("version")).unwrap(), 1);
    let mut heard = block_on(portal.receive_signal("SettingChanged")).unwrap();

    block_on(desk.app.request_name(FRONTEND)).unwrap();
    let all: Namespaces = block_on(portal.call("ReadAll", &(&[LOOK][..],))).unwrap();
    assert_eq!(u32::try_from(&all[LOOK]["color-scheme"]).unwrap(), 1);

    write(home.path(), "[appearance]\nstyle = \"light\"\n");
    let message = block_on(heard.next()).unwrap();
    let (namespace, key, value): (String, String, OwnedValue) = message.body().deserialize().unwrap();
    assert_eq!((&*namespace, &*key, u32::try_from(&value).unwrap()), (LOOK, "color-scheme", 0));
}

/// A `dconf` that keeps the proxy in a file, and says of each run what it was.
fn dconf(home: &Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let (folder, kept) = (home.join("bin"), home.join("proxy"));
    fs::create_dir_all(&folder).unwrap();
    let program = folder.join("dconf");
    let kept = kept.display();
    let text = format!(
        "#!/bin/sh\ncase \"$1 $2\" in\n'dump /system/proxy/') cat '{kept}' 2>/dev/null || :;;\n\
         'load /system/proxy/') cat > '{kept}.new' && mv '{kept}.new' '{kept}';;\n*) exit 1;;\nesac\n"
    );
    fs::write(&program, text).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    program
}

#[test]
fn an_app_reads_the_proxy_and_hears_of_another_one() {
    use dwerg_settings::{Proxy, ProxyMode, ProxyServer, ProxyStore};
    const PROXY: &str = "org.gnome.system.proxy";
    let home = tempfile::tempdir().unwrap();
    let store = ProxyStore::with(dconf(home.path()));
    let desk = Desk::start(home.path());
    let text = |namespace: &str, key: &str| String::try_from(desk.read(namespace, key).unwrap()).unwrap();
    assert_eq!(text(PROXY, "mode"), "none");
    assert!(desk.read(PROXY, "no-such-key").is_err());

    let rule = "type='signal',sender='org.freedesktop.impl.portal.desktop.dwerg',member='SettingChanged'";
    let mut heard = block_on(MessageStream::for_match_rule(rule, &desk.app, None)).unwrap();
    let mut proxy = Proxy {
        mode: ProxyMode::Manual,
        http: ProxyServer { host: "proxy.example.org".into(), port: 3128 },
        socks: ProxyServer { host: "10.0.0.1".into(), port: 1080 },
        ignored: vec!["localhost".into(), "*.example.org".into()],
        ..Proxy::default()
    };
    // dconf's service says it to everybody, whoever has written.
    let write = |proxy: &Proxy, start: &str, ends: &[&str]| {
        store.write(proxy).unwrap();
        let body = (start, ends, "tag");
        let (path, name) = ("/ca/desrt/dconf/Writer/user", "ca.desrt.dconf.Writer");
        block_on(desk.gtk.emit_signal(None::<&str>, path, name, "Notify", &body)).unwrap();
    };
    write(&proxy, "/org/gnome/desktop/interface/", &["font-name"]);
    write(&proxy, "/system/proxy/", &["mode", "http/host"]);
    let mut changed = Vec::new();
    for _ in 0..7 {
        let message = block_on(heard.next()).unwrap().unwrap();
        let (namespace, key, _): (String, String, OwnedValue) = message.body().deserialize().unwrap();
        changed.push(format!("{} {key}", namespace.strip_prefix(PROXY).unwrap()));
    }
    changed.sort();
    let all = [" ignore-hosts", " mode", ".http enabled", ".http host", ".http port", ".socks host", ".socks port"];
    assert_eq!(changed, all);

    assert_eq!(
        (text(PROXY, "mode"), text("org.gnome.system.proxy.http", "host")),
        ("manual".into(), "proxy.example.org".into())
    );
    let ports = i32::try_from(desk.read("org.gnome.system.proxy.socks", "port").unwrap());
    assert_eq!(ports.unwrap(), 1080);
    let all = desk.all(&["org.gnome.system.*"]);
    let ignored = all[PROXY]["ignore-hosts"].try_clone().unwrap();
    assert_eq!(Vec::<String>::try_from(ignored).unwrap(), proxy.ignored);
    assert_eq!(all["org.gnome.system.proxy.https"].len(), 2);
    assert!(!desk.all(&[LOOK]).contains_key(PROXY));
    assert_eq!(store.read().unwrap(), proxy);

    proxy.mode = ProxyMode::Off;
    write(&proxy, "/system/proxy/mode", &[""]);
    let message = block_on(heard.next()).unwrap().unwrap();
    let (namespace, key, value): (String, String, OwnedValue) = message.body().deserialize().unwrap();
    assert_eq!((&*namespace, &*key, <&str>::try_from(&value).unwrap()), (PROXY, "mode", "none"));
}

#[test]
fn qts_apps_hear_of_other_colours_once_they_are_in_their_file() {
    let home = tempfile::tempdir().unwrap();
    let desk = Desk::start(home.path());
    let rule = "type='signal',sender='org.freedesktop.impl.portal.desktop.dwerg',member='SettingChanged'";
    let mut heard = block_on(MessageStream::for_match_rule(rule, &desk.app, None)).unwrap();
    let path = home.path().to_owned();
    let writer = dwerg_theme::qt::Writer::start(|name| match name {
        "XDG_CURRENT_DESKTOP" => Some("Dwerg".into()),
        "HOME" | "XDG_RUNTIME_DIR" => Some(path.clone().into()),
        _ => None,
    });
    let writer = writer.unwrap().unwrap();
    let colours = |dark| dwerg_theme::qt::Colours::new(dwerg_theme::qt::gnome([0x35, 0x84, 0xe4], dark), dark);
    let font = dwerg_theme::qt::Font { family: "Inter".into(), style: String::new(), points: 11. };
    for dark in [false, true] {
        let look = dwerg_theme::qt::Look {
            dark,
            light_colours: colours(false),
            dark_colours: colours(true),
            interface: font.clone(),
            monospace: font.clone(),
            icons: None,
        };
        writer.tell(&look, dwerg_theme::qt::Installed::default()).unwrap();
        let message = block_on(heard.next()).unwrap().unwrap();
        let (namespace, key, _): (String, String, OwnedValue) = message.body().deserialize().unwrap();
        assert_eq!((&*namespace, &*key), ("org.kde.kdeglobals.General", "ColorScheme"));
        let now = fs::read_to_string(home.path().join(".config/kdeglobals")).unwrap();
        assert!(now.contains(if dark { "ColorScheme=DwergDark" } else { "ColorScheme=DwergLight" }));
    }
}

/// The frontend makes one right then, and answers no app before it has its own answer.
#[test]
fn the_first_call_behind_the_name_is_answered() {
    let home = tempfile::tempdir().unwrap();
    for _ in 0..40 {
        let desk = Desk::begin(home.path());
        let asks = async {
            let properties = "org.freedesktop.DBus.Properties";
            loop {
                match desk.app.call_method(Some(NAME), PATH, Some(properties), "GetAll", &INTERFACE).await {
                    Err(zbus::Error::MethodError(name, ..)) if name == "org.freedesktop.DBus.Error.ServiceUnknown" => {}
                    answer => return answer.is_ok(),
                }
            }
        };
        let late = async {
            async_io::Timer::after(Duration::from_secs(10)).await;
            false
        };
        assert!(block_on(futures_lite::future::or(asks, late)));
    }
}

#[test]
fn many_changes_of_gtk_hold_up_no_answer() {
    let home = tempfile::tempdir().unwrap();
    write(home.path(), "[appearance]\nstyle = \"dark\"\n");
    let desk = Desk::start(home.path());
    assert!(desk.read(LOOK, "color-scheme").is_ok());
    let to = SignalEmitter::new(&desk.gtk, PATH).unwrap();
    block_on(async {
        for size in 0..512_u32 {
            Gtk::setting_changed(&to, GNOME, "font-name", size.into()).await.unwrap();
        }
        zbus::fdo::DBusProxy::new(&desk.gtk).await.unwrap().get_id().await.unwrap();
        let answer = async {
            let body = (LOOK, "color-scheme");
            desk.app.call_method(Some(NAME), PATH, Some(INTERFACE), "Read", &body).await.unwrap();
        };
        let late = async {
            async_io::Timer::after(Duration::from_secs(5)).await;
            panic!("the portal does not answer");
        };
        futures_lite::future::or(answer, late).await;
    });
}
