use std::{
    collections::HashMap,
    hash::{BuildHasher, RandomState},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use zbus::{
    Connection,
    names::WellKnownName,
    zvariant::{ObjectPath, Value},
};

use super::entry::{App, NEW_WINDOW};

/// What an app is asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Start {
    /// To start, or to come to the front.
    Open,
    /// Another window.
    NewWindow,
    /// One of its actions, by the name in its desktop file.
    Action(String),
}

/// Why an app was not started.
#[derive(Debug, thiserror::Error)]
pub enum Failed {
    /// Its desktop file names a program that is not there.
    #[error("there is no program {0}")]
    NoProgram(String),
    /// It has no command, and it could not be asked on the bus.
    #[error("it has no command, and the bus says: {0}")]
    NoCommand(String),
    /// The system did not start it.
    #[error("{0}")]
    System(#[from] std::io::Error),
}

/// Starts an app, or asks one that runs. `token` is what lets its window take the focus (`xdg-activation-v1`).
///
/// An app that is on the bus is asked there, so one that runs already stays the only one. Any other is started as a
/// service of systemd, and without systemd as a process that outlives the shell.
pub async fn start(app: &App, what: &Start, token: Option<&str>) -> Result<(), Failed> {
    start_on(Connection::session().await, app, what, token).await
}

async fn start_on(bus: zbus::Result<Connection>, app: &App, what: &Start, token: Option<&str>) -> Result<(), Failed> {
    let action = match what {
        Start::Open => None,
        Start::NewWindow => app.action(NEW_WINDOW),
        Start::Action(id) => app.action(id),
    };
    let mut said = String::new();
    if app.on_bus {
        let asked = match &bus {
            Ok(bus) => ask(bus, &app.id, action.map(|action| &*action.id), token).await,
            Err(error) => Err(error.clone()),
        };
        match asked {
            Ok(()) => return Ok(()),
            Err(error) => said = error.to_string(),
        }
        tracing::warn!("{} did not answer on the bus and is started by its command: {said}", app.id);
    }
    let command = action.map_or(&app.exec, |action| &action.exec);
    let terminal = app.terminal.then(|| "xdg-terminal-exec".to_owned());
    let mut arguments = terminal.into_iter().chain(command.iter().cloned());
    let Some(name) = arguments.next().filter(|_| !command.is_empty()) else { return Err(Failed::NoCommand(said)) };
    let program = find(&name).ok_or(Failed::NoProgram(name))?;
    let run = Run { app, program, arguments: arguments.collect(), token };
    match bus {
        Ok(bus) => match run.as_service(&bus).await {
            Ok(()) => return Ok(()),
            Err(error) => tracing::info!("{} is started without systemd: {error}", app.id),
        },
        Err(error) => tracing::info!("{} is started without a bus: {error}", app.id),
    }
    Ok(run.alone()?)
}

/// Asks an app by `org.freedesktop.Application`, for which the bus starts it when it does not run.
async fn ask(bus: &Connection, id: &str, action: Option<&str>, token: Option<&str>) -> zbus::Result<()> {
    let name = WellKnownName::try_from(id)?;
    let path = ObjectPath::try_from(format!("/{}", id.replace('.', "/").replace('-', "_")))?;
    // GTK reads the second one.
    let names = ["activation-token", "desktop-startup-id"];
    let platform: HashMap<&str, Value<'_>> =
        token.into_iter().flat_map(|token| names.map(|name| (name, Value::from(token)))).collect();
    let interface = Some("org.freedesktop.Application");
    match action {
        Some(action) => {
            let body = (action, Vec::<Value<'_>>::new(), platform);
            bus.call_method(Some(name), path, interface, "ActivateAction", &body).await?;
        }
        None => drop(bus.call_method(Some(name), path, interface, "Activate", &(platform,)).await?),
    }
    Ok(())
}

/// The file of a program.
fn find(name: &str) -> Option<PathBuf> {
    let path = Path::new(name);
    if path.is_absolute() {
        return path.is_file().then(|| path.to_owned());
    }
    std::env::split_paths(&std::env::var_os("PATH")?).map(|dir| dir.join(name)).find(|file| file.is_file())
}

struct Run<'a> {
    app: &'a App,
    program: PathBuf,
    arguments: Vec<String>,
    token: Option<&'a str>,
}

impl Run<'_> {
    fn environment(&self) -> impl Iterator<Item = (&'static str, &str)> {
        self.token.into_iter().flat_map(|token| [("XDG_ACTIVATION_TOKEN", token), ("DESKTOP_STARTUP_ID", token)])
    }

    async fn as_service(&self, bus: &Connection) -> zbus::Result<()> {
        let program = self.program.to_string_lossy();
        let mut command = vec![&*program];
        command.extend(self.arguments.iter().map(String::as_str));
        let environment: Vec<String> = self.environment().map(|(name, value)| format!("{name}={value}")).collect();
        let mut properties: Vec<(&str, Value<'_>)> = vec![
            ("Description", Value::from(&*self.app.name)),
            ("Slice", Value::from("app.slice")),
            // A program that only starts another and ends does not take that one along.
            ("ExitType", Value::from("cgroup")),
            ("Environment", Value::from(environment)),
            ("ExecStart", Value::from(vec![(&*program, command, false)])),
        ];
        if let Some(folder) = &self.app.folder {
            properties.push(("WorkingDirectory", Value::from(folder.to_string_lossy().into_owned())));
        }
        let more: Vec<(&str, Vec<(&str, Value<'_>)>)> = Vec::new();
        let random = RandomState::new().hash_one(&self.app.id);
        let unit = format!("app-dwerg-{}@{random:016x}.service", escape(&self.app.id));
        let (name, path) = ("org.freedesktop.systemd1", "/org/freedesktop/systemd1");
        let interface = Some("org.freedesktop.systemd1.Manager");
        bus.call_method(Some(name), path, interface, "StartTransientUnit", &(unit, "fail", properties, more)).await?;
        Ok(())
    }

    /// In a session of its own, so it neither ends with the shell nor waits for the shell to look after it.
    fn alone(&self) -> std::io::Result<()> {
        let mut command = Command::new("setsid");
        command.arg("--fork").arg(&self.program).args(&self.arguments).envs(self.environment()).stdin(Stdio::null());
        if let Some(folder) = &self.app.folder {
            command.current_dir(folder);
        }
        let ended = command.status()?;
        if ended.success() { Ok(()) } else { Err(std::io::Error::other(format!("setsid: {ended}"))) }
    }
}

/// A name as a part of a unit's, as `systemd-escape` writes it.
fn escape(name: &str) -> String {
    let mut escaped = String::new();
    for (i, byte) in name.bytes().enumerate() {
        match byte {
            b'.' if i == 0 => escaped.push_str("\\x2e"),
            b':' | b'_' | b'.' => escaped.push(byte.into()),
            _ if byte.is_ascii_alphanumeric() => escaped.push(byte.into()),
            _ => escaped.push_str(&format!("\\x{byte:02x}")),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader},
        process::Child,
        sync::mpsc::{Receiver, Sender, channel},
        time::Duration,
    };

    use zbus::{connection::Builder, interface, zvariant::OwnedValue};

    use super::*;
    use crate::apps::Action;

    /// A bus of this test's own.
    struct Bus(Child, String);

    impl Bus {
        fn start() -> Self {
            let arguments = ["--session", "--nofork", "--print-address"];
            let mut child = Command::new("dbus-daemon").args(arguments).stdout(Stdio::piped()).spawn().unwrap();
            let mut address = String::new();
            BufReader::new(child.stdout.take().unwrap()).read_line(&mut address).unwrap();
            Self(child, address.trim().to_owned())
        }

        fn connect(&self) -> Builder<'_> {
            Builder::address(&*self.1).unwrap()
        }
    }

    impl Drop for Bus {
        fn drop(&mut self) {
            self.0.kill().ok();
            self.0.wait().ok();
        }
    }

    type Platform = HashMap<String, OwnedValue>;

    /// An app that runs, and the manager of systemd. Each says what it was asked.
    struct Running(Sender<String>);

    #[interface(name = "org.freedesktop.Application")]
    impl Running {
        fn activate(&self, platform: Platform) {
            self.0
                .send(format!("activate {}", String::try_from(platform["activation-token"].clone()).unwrap()))
                .unwrap();
        }

        fn activate_action(&self, name: &str, _parameter: Vec<OwnedValue>, _platform: Platform) {
            self.0.send(format!("action {name}")).unwrap();
        }
    }

    struct Systemd(Sender<String>);

    #[interface(name = "org.freedesktop.systemd1.Manager")]
    impl Systemd {
        fn start_transient_unit(
            &self,
            name: &str,
            _mode: &str,
            properties: Vec<(String, OwnedValue)>,
            _more: Vec<(String, Vec<(String, OwnedValue)>)>,
        ) -> ObjectPath<'static> {
            let of = |key: &str| properties.iter().find(|(name, _)| name == key).map(|(_, value)| format!("{value:?}"));
            let all = ["ExitType", "Environment", "ExecStart"].map(|key| of(key).unwrap());
            self.0.send(format!("{name} {}", all.join(" "))).unwrap();
            ObjectPath::from_static_str_unchecked("/job/1")
        }
    }

    fn app(on_bus: bool, mark: &Path) -> App {
        let exec = |what: &str| vec!["touch".to_owned(), mark.join(what).display().to_string()];
        App {
            id: "org.example.Note-Pad".into(),
            name: "Notes".into(),
            exec: exec("opened"),
            actions: vec![Action { id: NEW_WINDOW.into(), name: "New Window".into(), exec: exec("new") }],
            on_bus,
            ..App::default()
        }
    }

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("dwerg-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn heard(from: &Receiver<String>) -> String {
        from.recv_timeout(Duration::from_secs(10)).unwrap()
    }

    #[test]
    fn an_app_that_runs_and_owns_its_name_is_asked_and_not_started_again() {
        let (bus, mark) = (Bus::start(), folder("asked"));
        let (sender, receiver) = channel();
        async_io::block_on(async {
            let running = bus.connect().name("org.example.Note-Pad").unwrap();
            let _running = running.serve_at("/org/example/Note_Pad", Running(sender)).unwrap().build().await.unwrap();
            for (what, said) in [
                (Start::Open, "activate token-1"),
                (Start::NewWindow, "action new-window"),
                (Start::Action(NEW_WINDOW.into()), "action new-window"),
            ] {
                start_on(bus.connect().build().await, &app(true, &mark), &what, Some("token-1")).await.unwrap();
                assert_eq!(heard(&receiver), said);
            }
        });
        assert_eq!(std::fs::read_dir(&mark).unwrap().count(), 0, "its command ran");
        std::fs::remove_dir_all(&mark).unwrap();
    }

    #[test]
    fn an_app_without_the_bus_becomes_a_service_with_the_token() {
        let (bus, mark) = (Bus::start(), folder("service"));
        let (sender, receiver) = channel();
        async_io::block_on(async {
            let systemd = bus.connect().name("org.freedesktop.systemd1").unwrap();
            let _systemd =
                systemd.serve_at("/org/freedesktop/systemd1", Systemd(sender)).unwrap().build().await.unwrap();
            let app = app(false, &mark);
            start_on(bus.connect().build().await, &app, &Start::NewWindow, Some("token-2")).await.unwrap();
        });
        let asked = heard(&receiver);
        assert!(asked.starts_with("app-dwerg-org.example.Note\\x2dPad@"), "{asked}");
        for part in ["cgroup", "XDG_ACTIVATION_TOKEN=token-2", "/touch", "/new"] {
            assert!(asked.contains(part), "{part} is not in {asked}");
        }
        std::fs::remove_dir_all(&mark).unwrap();
    }

    #[test]
    fn without_systemd_or_an_answer_the_command_runs_by_itself() {
        let (bus, mark) = (Bus::start(), folder("alone"));
        async_io::block_on(async {
            start_on(bus.connect().build().await, &app(true, &mark), &Start::Open, None).await.unwrap();
        });
        let begin = std::time::Instant::now();
        while !mark.join("opened").exists() {
            assert!(begin.elapsed() < Duration::from_secs(10), "the command did not run");
            std::thread::sleep(Duration::from_millis(5));
        }
        std::fs::remove_dir_all(&mark).unwrap();
        let gone = App { exec: vec!["no-such-program".into()], ..app(false, &mark) };
        let failed = async_io::block_on(start_on(Err(zbus::Error::InvalidReply), &gone, &Start::Open, None));
        assert!(matches!(failed, Err(Failed::NoProgram(name)) if name == "no-such-program"));
    }
}
