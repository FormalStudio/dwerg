//! Exercise the real CLI and read its results as the shell does, in a private data home.

use std::{
    env, fs, io,
    os::unix::fs::symlink,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

use dwerg_plugin_api::{
    Account, forget_values, install, is_address, list, read, remove, set_enabled, set_value, values,
};

const ID: &str = "dev.example.clock";
const MANIFEST: &str = r#"
id = "dev.example.clock"
name = "Clock"
version = "1.0"
"#;
const SCRIPT: &str = "throw new Error('an installer must not run this file')";

struct Example {
    home: PathBuf,
    source: PathBuf,
    root: PathBuf,
}

impl Example {
    fn new() -> io::Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let home = env::temp_dir().join(format!("dwerg-local-{}-{serial}", std::process::id()));
        fs::create_dir(&home)?;
        let source = home.join("source");
        let root = home.join("dwerg/plugins");
        let example = Self { home, source, root };
        fs::create_dir(&example.source)?;
        fs::write(example.source.join("manifest.toml"), MANIFEST)?;
        fs::write(example.source.join("main.js"), SCRIPT)?;
        Ok(example)
    }

    fn cli(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_dwerg-plugin"));
        command.env("XDG_DATA_HOME", &self.home);
        command
    }
}

impl Drop for Example {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.home);
    }
}

#[test]
fn the_shell_sees_each_change_and_consent_is_local() -> io::Result<()> {
    let example = Example::new()?;
    let root = &example.root;
    fs::write(example.source.join("enabled"), "")?;
    assert!(list(root)?.is_empty());
    assert!(example.cli().arg("install").arg(&example.source).output()?.status.success());
    assert_eq!(list(root)?, [ID]);
    let plugin = read(root, ID)?;
    assert!(!plugin.enabled);
    assert_eq!(plugin.manifest.name, "Clock");
    assert!(!plugin.manifest.layout);
    assert_eq!(plugin.script, SCRIPT);
    for action in ["enable", "enable", "disable", "disable"] {
        assert!(example.cli().args([action, ID]).output()?.status.success());
        assert_eq!(read(root, ID)?.enabled, action == "enable");
    }
    let listing = example.cli().arg("list").output()?;
    assert_eq!(listing.stdout, b"dev.example.clock\tdisabled\t1.0\tClock\n");
    assert!(example.cli().args(["remove", ID]).output()?.status.success());
    assert!(list(root)?.is_empty());
    assert!(example.source.join("main.js").exists());
    Ok(())
}

#[test]
fn concurrent_installs_publish_one_complete_copy_and_never_replace_it() -> io::Result<()> {
    let example = Example::new()?;
    let run = || install(&example.root, &example.source);
    let results = std::thread::scope(|scope| {
        let other = scope.spawn(run);
        (run(), other.join())
    });
    let other = results.1.map_err(|_| io::Error::other("installer panicked"))?;
    assert_ne!(results.0.is_ok(), other.is_ok());
    set_enabled(&example.root, ID, true)?;
    fs::write(example.source.join("main.js"), "replacement")?;
    assert!(run().is_err());
    let plugin = read(&example.root, ID)?;
    assert!(plugin.enabled);
    assert_eq!(plugin.script, SCRIPT);
    assert_eq!(fs::read_dir(&example.root)?.count(), 1);
    Ok(())
}

#[test]
fn bad_packages_never_become_visible() -> io::Result<()> {
    let Example { source, root, .. } = &Example::new()?;
    let manifest = source.join("manifest.toml");
    let run = || install(root, source);
    for bad in ["..", "../outside", "/tmp/bad", "one/two", ".hidden", "", "a\\b"] {
        fs::write(&manifest, MANIFEST.replace(ID, bad))?;
        assert!(run().is_err());
        assert!(set_enabled(root, bad, true).is_err());
        assert!(remove(root, bad).is_err());
    }
    for extra in [
        "[permissions]\nshell = true",
        "[permissions]\nnetwork = ['*.example.org']",
        "main = '../other'",
        &" ".repeat(16384),
    ] {
        fs::write(&manifest, format!("{MANIFEST}{extra}"))?;
        assert!(run().is_err());
    }
    fs::write(&manifest, MANIFEST)?;
    for bytes in [vec![b'a'; 64 * 1024 + 1], vec![255], vec![0], Vec::new()] {
        fs::write(source.join("main.js"), bytes)?;
        assert!(run().is_err());
    }
    assert!(list(root)?.is_empty());
    Ok(())
}

#[test]
fn links_cannot_redirect_reads_writes_or_removal() -> io::Result<()> {
    let Example { home, source, root } = &Example::new()?;
    let link = home.join("link");
    symlink(source, &link)?;
    assert!(install(root, &link).is_err());
    assert!(install(&link.join("plugins"), source).is_err());
    assert!(!source.join("plugins").exists());
    install(root, source)?;
    let installed = root.join(ID);
    symlink(&installed, root.join("alias"))?;
    assert_eq!(list(root)?, [ID]);
    assert!(set_enabled(root, "alias", true).is_err());
    assert!(remove(root, "alias").is_err());
    symlink(source.join("main.js"), installed.join("enabled"))?;
    assert!(read(root, ID).is_err());
    assert!(remove(root, ID).is_err());
    fs::remove_file(installed.join("enabled"))?;
    fs::write(installed.join("manifest.toml"), MANIFEST.replace(ID, "other"))?;
    assert!(read(root, ID).is_err());
    assert!(set_enabled(root, ID, true).is_err());
    for name in ["main.js", "manifest.toml"] {
        fs::remove_file(source.join(name))?;
        symlink(installed.join(name), source.join(name))?;
        assert!(install(&home.join("second"), source).is_err());
        fs::remove_file(source.join(name))?;
        fs::write(source.join(name), SCRIPT)?;
    }
    Ok(())
}

#[test]
fn layout_is_explicit_and_installation_does_not_enable_it() -> io::Result<()> {
    let example = Example::new()?;
    let manifest = example.source.join("manifest.toml");
    fs::write(&manifest, format!("{MANIFEST}layout = 1"))?;
    assert!(install(&example.root, &example.source).is_err());
    fs::write(&manifest, format!("{MANIFEST}layout = true"))?;
    assert!(install(&example.root, &example.source)?.layout);
    let installed = read(&example.root, ID)?;
    assert!(installed.manifest.layout);
    assert!(!installed.enabled);
    Ok(())
}

#[test]
fn an_update_exchanges_the_pair_and_keeps_only_the_local_switch() -> io::Result<()> {
    let example = Example::new()?;
    install(&example.root, &example.source)?;
    let dir = example.root.join(ID);
    let update = || example.cli().args(["update", ID]).arg(&example.source).output();
    fs::write(example.source.join("enabled"), "")?;
    fs::write(example.source.join("manifest.toml"), MANIFEST.replace("1.0", "2.0"))?;
    fs::write(example.source.join("main.js"), "function panel() { return 'new' }")?;
    assert!(update()?.status.success());
    let off = read(&example.root, ID)?;
    assert!(!off.enabled);
    assert_eq!(off.manifest.version, "2.0");
    assert!(off.script.contains("new"));
    set_enabled(&example.root, ID, true)?;
    fs::write(example.source.join("main.js"), SCRIPT)?;
    assert!(update()?.status.success());
    let on = read(&example.root, ID)?;
    assert!(on.enabled);
    assert_eq!(on.script, SCRIPT);
    for manifest in [MANIFEST.replace(ID, "other"), format!("{MANIFEST}layout = true"), String::new()] {
        fs::write(example.source.join("manifest.toml"), manifest)?;
        assert!(!update()?.status.success());
        assert_eq!(read(&example.root, ID)?, on);
    }
    fs::write(example.source.join("manifest.toml"), MANIFEST)?;
    fs::write(dir.join("notes"), "keep")?;
    assert!(!update()?.status.success());
    assert_eq!(read(&example.root, ID)?, on);
    assert_eq!(fs::read_to_string(dir.join("notes"))?, "keep");
    assert_eq!(fs::read_dir(&example.root)?.count(), 1);
    Ok(())
}

#[test]
fn a_reader_always_sees_one_enabled_installation_during_updates() -> io::Result<()> {
    let example = Example::new()?;
    let write = |version: &str| -> io::Result<()> {
        fs::write(example.source.join("manifest.toml"), MANIFEST.replace("1.0", version))?;
        fs::write(example.source.join("main.js"), version)
    };
    write("first")?;
    install(&example.root, &example.source)?;
    set_enabled(&example.root, ID, true)?;
    let start = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let writer = scope.spawn(|| -> io::Result<()> {
            start.wait();
            for index in 0..32 {
                write(&index.to_string())?;
                dwerg_plugin_api::update(&example.root, ID, &example.source)?;
            }
            Ok(())
        });
        start.wait();
        loop {
            let plugin = read(&example.root, ID)?;
            assert!(plugin.enabled);
            assert_eq!(plugin.manifest.version, plugin.script);
            if writer.is_finished() {
                break;
            }
        }
        writer.join().map_err(|_| io::Error::other("update thread panicked"))?
    })
}

const WEATHER: &str = r#"
id = "dev.example.clock"
name = "Weather"
version = "1.0"
credits = "Somebody"

[permissions]
network = ["api.example.org"]
location = true

[[setting]]
id = "here"
label = "Current Location"
type = "toggle"
grants = "location"

[[setting]]
id = "units"
label = "Units"
type = "choice"
default = "auto"
options = [{ id = "auto", label = "Automatic" }, { id = "metric", label = "Metric" }]

[[setting]]
id = "accounts"
label = "Accounts"
type = "accounts"
"#;

#[test]
fn settings_have_defaults_and_take_only_what_they_are_for() -> io::Result<()> {
    let example = Example::new()?;
    fs::write(example.source.join("manifest.toml"), WEATHER)?;
    let manifest = install(&example.root, &example.source)?;
    let root = example.home.join("config/dwerg/plugins");
    let show = || Ok::<_, io::Error>(values(&root, &manifest)?.to_string());
    assert_eq!(show()?, "accounts = []\nhere = false\nunits = \"auto\"\n");
    assert!(!manifest.may_locate(&values(&root, &manifest)?) && !manifest.may_locate(&toml::Table::new()));
    set_value(&root, &manifest, "units", Some("metric".into()))?;
    set_value(&root, &manifest, "here", Some(true.into()))?;
    let account = Account { url: "https://dav.example.org".into(), user: "me".into() };
    set_value(&root, &manifest, "accounts", Some(vec![account.to_value()].into()))?;
    let now = values(&root, &manifest)?;
    assert!(manifest.may_locate(&now));
    assert_eq!((now["here"].as_bool(), now["units"].as_str()), (Some(true), Some("metric")));
    assert_eq!(Account::all(now.get("accounts")), [account]);
    for (key, value) in [("units", "other".into()), ("here", "yes".into()), ("nothing", toml::Value::from(1))] {
        assert!(set_value(&root, &manifest, key, Some(value)).is_err());
    }
    // A password has no place in the file, neither as a key nor in the address.
    let mut table = toml::Table::new();
    for (key, value) in [("url", "https://dav.example.org"), ("user", "me"), ("password", "x")] {
        table.insert(key.into(), value.into());
    }
    assert!(set_value(&root, &manifest, "accounts", Some(vec![toml::Value::Table(table)].into())).is_err());
    for bad in ["https://me:x@dav.example.org", "http://dav.example.org", "https://", "file:///etc", "https://a b"] {
        assert!(!is_address(bad), "{bad}");
    }
    for bad in ["http://[2001:db8::1]:5232/", "http://[::1].example.org/", "http://127.0.0.1.example.org/"] {
        assert!(!is_address(bad), "{bad}");
    }
    // Everything that the calendar takes for this machine, since the page can say to enter it.
    for good in ["http://127.0.0.1:80/", "http://127.0.0.2/", "http://localhost", "http://[::1]:5232", "http://[::1]/"]
    {
        assert!(is_address(good), "{good}");
    }
    assert!(is_address("webcal://example.org/a.ics"));
    fs::write(root.join(format!("{ID}.toml")), "here = 'broken'\nunits = 'metric'\n")?;
    assert_eq!(show()?, "accounts = []\nhere = false\nunits = \"metric\"\n");
    forget_values(&root, ID)?;
    assert_eq!(show()?, "accounts = []\nhere = false\nunits = \"auto\"\n");
    Ok(())
}

#[test]
fn an_update_that_asks_for_more_is_off_until_the_user_agrees() -> io::Result<()> {
    let example = Example::new()?;
    let manifest = example.source.join("manifest.toml");
    fs::write(&manifest, WEATHER)?;
    install(&example.root, &example.source)?;
    set_enabled(&example.root, ID, true)?;
    let update = || dwerg_plugin_api::update(&example.root, ID, &example.source);
    fs::write(&manifest, WEATHER.replace("1.0", "2.0"))?;
    update()?;
    assert!(read(&example.root, ID)?.enabled, "it asks for the same");
    fs::write(&manifest, WEATHER.replace("location = true", "location = true\nevents = true"))?;
    update()?;
    assert!(!read(&example.root, ID)?.enabled);
    // One that is on already for something else would say where the user is.
    let other = "[[setting]]\nid = \"bar\"\nlabel = \"Bar\"\ntype = \"toggle\"\n";
    fs::write(&manifest, format!("{WEATHER}{other}"))?;
    update()?;
    set_enabled(&example.root, ID, true)?;
    let moved = WEATHER.replace("grants = \"location\"\n", "");
    fs::write(&manifest, format!("{moved}{other}grants = \"location\"\n"))?;
    update()?;
    assert!(!read(&example.root, ID)?.enabled);
    fs::write(&manifest, MANIFEST)?;
    assert!(update().is_err(), "a label is another kind");
    Ok(())
}

#[test]
fn a_manifest_with_a_wrong_setting_is_refused() -> io::Result<()> {
    let example = Example::new()?;
    for (from, to) in [
        ("default = \"auto\"", "default = \"other\""),
        ("id = \"units\"", "id = \"here\""),
        ("grants = \"location\"", "grants = \"events\""),
        ("location = true", "location = false"),
        ("grants = \"location\"\n", ""),
        ("grants = \"location\"", "grants = \"location\"\ndefault = true"),
        ("type = \"accounts\"", "type = \"passwords\""),
        ("type = \"accounts\"", "type = \"accounts\"\nsecret = true"),
        ("network = [\"api.example.org\"]", "network = [\"https://api.example.org\"]"),
        ("network = [\"api.example.org\"]", "layout = true"),
    ] {
        assert!(WEATHER.contains(from));
        fs::write(example.source.join("manifest.toml"), WEATHER.replace(from, to))?;
        assert!(install(&example.root, &example.source).is_err(), "{to}");
    }
    for name in ["weather", "calendar"] {
        let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../plugins").join(name).canonicalize()?;
        assert!(install(&example.root, &folder)?.has_view());
    }
    Ok(())
}
