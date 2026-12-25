//! A user's GNOME: a home with themes, and a `dconf`. That is a script, or with `DWERG_DCONF=real` the real one on a bus of
//! its own, as `just gnome` runs these tests.

use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    io::{BufRead, BufReader},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

use tempfile::TempDir;

const FOLDER: &str = "/org/gnome/desktop/";

pub struct Gnome {
    dir: TempDir,
    bus: Option<Child>,
}

fn program(path: PathBuf, text: &str) {
    fs::write(&path, text).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// The lines of a dump, each with its folder.
fn listed(dump: &str) -> Vec<String> {
    let mut folder = "";
    let mut keys = Vec::new();
    for line in dump.lines().filter(|line| !line.is_empty()) {
        match line.strip_prefix('[') {
            Some(head) => folder = head.trim_end_matches(']'),
            None => keys.push(format!("{folder}/{line}")),
        }
    }
    keys.sort();
    keys
}

/// Makes what the system has into a file of `dconf`'s.
fn compile(dir: &Path, locks: &[&str]) {
    let locks: String = locks.iter().map(|key| format!("{FOLDER}{key}\n")).collect();
    fs::write(dir.join("site.d/locks/all"), locks).unwrap();
    assert!(
        Command::new("dconf").arg("compile").args([dir.join("site"), dir.join("site.d")]).status().unwrap().success()
    );
}

impl Gnome {
    /// `site` is what the system has set for everybody, and `locks` what of it nobody may change.
    pub fn new(site: &[(&str, &str)], locks: &[&str]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        for theme in ["themes/adw-gtk3", "themes/adw-gtk3-dark", "themes/Colloid-Dark", "icons/Papirus", "icons/Bibata"]
        {
            fs::create_dir_all(path("share").join(theme)).unwrap();
        }
        fs::create_dir_all(path("share/sounds/Yaru")).unwrap();
        for name in ["run", "config", "home/.icons/Mine"] {
            fs::create_dir_all(path(name)).unwrap();
        }
        if std::env::var_os("DWERG_DCONF").is_none() {
            program(path("dconf"), include_str!("dconf.sh"));
            for (key, value) in site {
                let file = path("site").join(format!("{}{key}", &FOLDER[1..]));
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, value).unwrap();
            }
            let locks: String = locks.iter().map(|key| format!("{FOLDER}{key}\n")).collect();
            fs::write(path("locks"), locks).unwrap();
            return Self { dir, bus: None };
        }
        fs::create_dir_all(path("site.d/locks")).unwrap();
        let line = |(key, value): &(&str, &str)| {
            let (folder, key) = key.rsplit_once('/').unwrap();
            format!("[org/gnome/desktop/{folder}]\n{key}={value}\n")
        };
        fs::write(path("site.d/all"), site.iter().map(line).collect::<String>()).unwrap();
        compile(dir.path(), locks);
        fs::write(path("profile"), format!("user-db:user\nfile-db:{}\n", path("site").display())).unwrap();
        let environment = |to: &mut Command| {
            to.env("HOME", path("home")).env("XDG_CONFIG_HOME", path("config")).env("XDG_RUNTIME_DIR", path("run"));
            to.env("DCONF_PROFILE", path("profile"));
        };
        let mut bus = Command::new("dbus-daemon");
        environment(&mut bus);
        let mut bus = bus.args(["--session", "--nofork", "--print-address"]).stdout(Stdio::piped()).spawn().unwrap();
        let mut address = String::new();
        BufReader::new(bus.stdout.take().unwrap()).read_line(&mut address).unwrap();
        let here = dir.path().display();
        program(
            path("dconf"),
            &format!(
                "#!/bin/sh\necho \"$*\" >>{here}/log\n\
                 export HOME={here}/home XDG_CONFIG_HOME={here}/config XDG_RUNTIME_DIR={here}/run\n\
                 export DCONF_PROFILE=${{DCONF_PROFILE:-{here}/profile}}\n\
                 export DBUS_SESSION_BUS_ADDRESS='{}'\nexec /usr/bin/dconf \"$@\"\n",
                address.trim()
            ),
        );
        Self { dir, bus: Some(bus) }
    }

    /// From now on nobody may change these.
    pub fn lock(&self, keys: &[&str]) {
        if self.bus.is_some() {
            return compile(self.dir.path(), keys);
        }
        let locks: String = keys.iter().map(|key| format!("{FOLDER}{key}\n")).collect();
        fs::write(self.dir.path().join("locks"), locks).unwrap();
    }

    /// Holds up the service that writes for `dconf`, or lets it go on. Only the real one has it.
    pub fn hold(&self, on: bool) {
        let home = format!("HOME={}\0", self.dir.path().join("home").display());
        let service = fs::read_dir("/proc").unwrap().flatten().map(|process| process.path()).find(|process| {
            let has = |file: &str, text: &str| {
                fs::read(process.join(file)).is_ok_and(|all| String::from_utf8_lossy(&all).contains(text))
            };
            has("cmdline", "dconf-service") && has("environ", &home)
        });
        let service = service.unwrap().file_name().unwrap().to_owned();
        let signal = if on { "STOP" } else { "CONT" };
        let done = Command::new("sh").args(["-c", "kill -$0 $1", signal]).arg(service).status();
        assert!(done.unwrap().success());
    }

    /// The environment of a session of a desktop.
    pub fn session(&self, desktop: &str) -> impl Fn(&str) -> Option<OsString> + use<> {
        let path = |name: &str| self.dir.path().join(name).into_os_string();
        let variables = BTreeMap::from([
            ("PATH", path("")),
            ("HOME", path("home")),
            ("XDG_DATA_DIRS", path("share")),
            ("XDG_STATE_HOME", path("state")),
            ("XDG_RUNTIME_DIR", path("run")),
            ("XDG_CURRENT_DESKTOP", desktop.into()),
            ("DBUS_SESSION_BUS_ADDRESS", "there".into()),
        ]);
        move |name| variables.get(name).cloned()
    }

    fn dconf(&self, arguments: &[&str]) -> String {
        let ran = Command::new(self.dir.path().join("dconf")).args(arguments).output().unwrap();
        assert!(ran.status.success(), "{ran:?}");
        String::from_utf8(ran.stdout).unwrap()
    }

    /// Somebody writes a key.
    pub fn set(&self, key: &str, value: &str) {
        let (folder, name) = key.rsplit_once('/').unwrap();
        let file = self.dir.path().join("set");
        fs::write(&file, format!("[{folder}]\n{name}={value}\n")).unwrap();
        let run = Command::new(self.dir.path().join("dconf"))
            .args(["load", FOLDER])
            .stdin(fs::File::open(file).unwrap())
            .status();
        assert!(run.unwrap().success());
    }

    /// All keys that have a value, each as `folder/key=value`.
    pub fn keys(&self) -> Vec<String> {
        listed(&self.dconf(&["dump", FOLDER]))
    }

    /// Those that the user has set.
    pub fn own(&self) -> Vec<String> {
        let profile = self.dir.path().join("own");
        fs::write(&profile, "user-db:user\n").unwrap();
        let dconf = self.dir.path().join("dconf");
        let ran = Command::new(dconf).args(["dump", FOLDER]).env("DCONF_PROFILE", profile).output().unwrap();
        listed(&String::from_utf8(ran.stdout).unwrap())
    }

    /// Waits until the service has done all that anybody has told it so far.
    pub fn settle(&self) {
        self.set("interface/toolkit-accessibility", "true");
        self.dconf(&["reset", &format!("{FOLDER}interface/toolkit-accessibility")]);
    }

    /// The runs of `dconf` since the last time that this was asked.
    pub fn runs(&self) -> Vec<String> {
        let log = self.dir.path().join("log");
        let runs = fs::read_to_string(&log).unwrap_or_default();
        fs::write(log, "").unwrap();
        runs.lines().map(Into::into).collect()
    }

    /// What is written down of what GNOME had.
    pub fn ledger(&self) -> Option<String> {
        fs::read_to_string(self.dir.path().join("state/dwerg/gnome-before.toml")).ok()
    }

    /// Puts another text in the place of one in that.
    pub fn spoil(&self, old: &str, new: &str) {
        let text = self.ledger().unwrap();
        assert!(text.contains(old), "{text}");
        fs::write(self.dir.path().join("state/dwerg/gnome-before.toml"), text.replace(old, new)).unwrap();
    }

    /// From now on `dconf` does this for each write.
    fn writes(&self, what: &str) {
        let dconf = self.dir.path().join("dconf");
        fs::rename(&dconf, self.dir.path().join("dconf-whole")).unwrap();
        let text = format!(
            "#!/bin/sh\nhere=$(dirname \"$0\")\n[ \"$1\" != load ] || {{ {what}; }}\nexec \"$here/dconf-whole\" \"$@\"\n"
        );
        program(dconf, &text);
    }

    /// From now on it never ends when it writes.
    pub fn hang(&self) {
        self.writes("exec sleep 600");
    }

    /// From now on writing ends in a crash, before anything is written or right after it.
    pub fn crash(&self, after: bool) {
        self.writes(if after { "\"$here/dconf-whole\" \"$@\"; exit 1" } else { "exit 1" });
    }

    pub fn repair(&self) {
        fs::rename(self.dir.path().join("dconf-whole"), self.dir.path().join("dconf")).unwrap();
    }
}

impl Drop for Gnome {
    fn drop(&mut self) {
        if let Some(bus) = &mut self.bus {
            bus.kill().ok();
            bus.wait().ok();
        }
    }
}
