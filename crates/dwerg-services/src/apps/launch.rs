use std::{
    collections::HashMap,
    ffi::OsString,
    hash::{BuildHasher, RandomState},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use rustix::{
    fs::{Access, access},
    thread::disable_transparent_huge_pages,
};
use zbus::{
    Connection,
    names::WellKnownName,
    zvariant::{ObjectPath, Value},
};

use super::entry::{App, NEW_WINDOW};
use crate::bus;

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
    /// It was asked on the bus and may still come.
    #[error("{0} has not answered in time")]
    Silent(&'static str),
    /// The system did not start it.
    #[error("{0}")]
    System(#[from] std::io::Error),
}

/// Starts an app, or asks one that runs. `token` is what lets its window take the focus (`xdg-activation-v1`).
///
/// An app that is on the bus is asked there, so one that runs already stays the only one. Any other is started as a
/// service of systemd, and without systemd as a process that outlives the shell.
pub async fn start(app: &App, what: &Start, token: Option<&str>) -> Result<(), Failed> {
    start_on(bus::session().await, app, what, token).await
}

/// What every desktop's session is to systemd.
const SESSION: &str = "graphical-session.target";

/// How long an app may take to end at a logout.
const TO_END: Duration = Duration::from_secs(10);

/// Whether nobody has said no: the call may still have its effect, so to do the same in another way could do it twice.
fn is_silence(error: &zbus::Error) -> bool {
    match error {
        zbus::Error::InputOutput(error) => error.kind() == std::io::ErrorKind::TimedOut,
        zbus::Error::MethodError(name, ..) => {
            ["org.freedesktop.DBus.Error.Timeout", "org.freedesktop.DBus.Error.TimedOut"].contains(&name.as_str())
        }
        _ => false,
    }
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
            Err(error) if is_silence(&error) => return Err(Failed::Silent("the app")),
            Err(error) => said = error.to_string(),
        }
        tracing::warn!("{} can not be asked on the bus and is started by its command: {said}", app.id);
    }
    let command = action.map_or(&app.exec, |action| &action.exec);
    let terminal = app.terminal.then(|| "xdg-terminal-exec".to_owned());
    let mut arguments = terminal.into_iter().chain(command.iter().cloned());
    let Some(name) = arguments.next().filter(|_| !command.is_empty()) else { return Err(Failed::NoCommand(said)) };
    let program = find(&name).ok_or(Failed::NoProgram(name))?;
    let run = Run { app, program, arguments: arguments.collect(), folder: folder(app), token };
    match bus {
        Ok(bus) => match run.as_service(&bus).await {
            Ok(()) => return Ok(()),
            Err(error) if is_silence(&error) => return Err(Failed::Silent("systemd")),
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

/// The folder that an app wants to run in, or the user's own when it can not be there.
fn folder(app: &App) -> Option<PathBuf> {
    let wanted = app.folder.as_ref()?;
    if wanted.is_dir() && access(wanted, Access::EXEC_OK).is_ok() {
        return Some(wanted.clone());
    }
    tracing::warn!("{} wants to run in {}, which is no folder it can use", app.id, wanted.display());
    std::env::home_dir()
}

struct Run<'a> {
    app: &'a App,
    program: PathBuf,
    arguments: Vec<String>,
    folder: Option<PathBuf>,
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
            // At a logout it is asked to end while its windows are still there, and the next desktop finds none of it.
            ("PartOf", Value::from(vec![SESSION])),
            ("After", Value::from(vec![SESSION])),
            ("TimeoutStopUSec", Value::from(TO_END.as_micros() as u64)),
            ("Environment", Value::from(environment)),
            // Otherwise systemd puts variables of its own in the place of every $ in them.
            ("ExecStartEx", Value::from(vec![(&*program, command, vec!["no-env-expand"])])),
        ];
        if let Some(folder) = &self.folder {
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
        give_x11(&mut command, std::env::var_os(X11_DISPLAY));
        if let Some(folder) = &self.folder {
            command.current_dir(folder);
        }
        // The shell goes without huge pages, which a program inherits.
        // SAFETY: this is one system call, and nothing else runs between the fork and the program.
        unsafe { command.pre_exec(|| Ok(disable_transparent_huge_pages(false)?)) };
        let ended = command.status()?;
        if ended.success() { Ok(()) } else { Err(std::io::Error::other(format!("setsid: {ended}"))) }
    }
}

/// Where the compositor leaves the display for X11 apps. The shell has none in `DISPLAY`, since Mesa connects to that when
/// Vulkan starts.
pub(crate) const X11_DISPLAY: &str = "DWERG_X11_DISPLAY";

fn give_x11(command: &mut Command, display: Option<OsString>) {
    if let Some(display) = display {
        command.env("DISPLAY", display).env_remove(X11_DISPLAY);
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
            let all =
                ["ExitType", "Environment", "ExecStartEx", "WorkingDirectory", "PartOf"].map(|key| of(key).unwrap());
            self.0.send(format!("{name} {}", all.join(" "))).unwrap();
            ObjectPath::from_static_str_unchecked("/job/1")
        }
    }

    #[test]
    fn an_app_finds_the_x11_display_that_the_shell_has_none_of() {
        let given = |display: Option<&str>| {
            let mut command = Command::new("env");
            give_x11(&mut command, display.map(Into::into));
            command.get_envs().map(|(name, value)| (name.to_owned(), value.map(ToOwned::to_owned))).collect::<Vec<_>>()
        };
        assert_eq!(given(Some(":3")), [("DISPLAY".into(), Some(":3".into())), (X11_DISPLAY.into(), None)]);
        assert_eq!(given(None), []);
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

    fn mark(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("dwerg-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn heard(from: &Receiver<String>) -> String {
        from.recv_timeout(Duration::from_secs(10)).unwrap()
    }

    #[test]
    fn an_app_that_runs_and_owns_its_name_is_asked_and_not_started_again() {
        let (bus, mark) = (Bus::start(), mark("asked"));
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
        let (bus, mark) = (Bus::start(), mark("service"));
        let (sender, receiver) = channel();
        async_io::block_on(async {
            let systemd = bus.connect().name("org.freedesktop.systemd1").unwrap();
            let _systemd =
                systemd.serve_at("/org/freedesktop/systemd1", Systemd(sender)).unwrap().build().await.unwrap();
            let app = App { folder: Some("/there/is/no/such/folder".into()), ..app(false, &mark) };
            start_on(bus.connect().build().await, &app, &Start::NewWindow, Some("token-2")).await.unwrap();
        });
        let asked = heard(&receiver);
        assert!(asked.starts_with("app-dwerg-org.example.Note\\x2dPad@"), "{asked}");
        let home = std::env::home_dir().unwrap().display().to_string();
        for part in ["cgroup", "XDG_ACTIVATION_TOKEN=token-2", "/touch", "/new", "no-env-expand", SESSION, &home] {
            assert!(asked.contains(part), "{part} is not in {asked}");
        }
        std::fs::remove_dir_all(&mark).unwrap();
    }

    #[test]
    fn an_app_that_hangs_is_given_up_and_not_started_twice() {
        struct Hangs;
        #[interface(name = "org.freedesktop.Application")]
        impl Hangs {
            async fn activate(&self, _platform: Platform) {
                std::future::pending().await
            }
        }
        let (bus, mark) = (Bus::start(), mark("hangs"));
        let failed = async_io::block_on(async {
            let running = bus.connect().name("org.example.Note-Pad").unwrap();
            let _running = running.serve_at("/org/example/Note_Pad", Hangs).unwrap().build().await.unwrap();
            let shell = bus.connect().method_timeout(Duration::from_millis(200)).build().await;
            start_on(shell, &app(true, &mark), &Start::Open, None).await
        });
        assert!(matches!(failed, Err(Failed::Silent("the app"))), "{failed:?}");
        assert_eq!(std::fs::read_dir(&mark).unwrap().count(), 0, "its command ran");
        std::fs::remove_dir_all(&mark).unwrap();
    }

    #[test]
    fn without_systemd_or_an_answer_the_command_runs_by_itself() {
        let (bus, mark) = (Bus::start(), mark("alone"));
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

    #[test]
    fn an_app_has_huge_pages_when_the_shell_has_none() {
        let mark = mark("pages");
        let status = mark.join("status");
        disable_transparent_huge_pages(true).unwrap();
        let exec = ["cp", "/proc/self/status", &status.display().to_string()].map(str::to_owned).to_vec();
        let app = App { exec, ..app(false, &mark) };
        async_io::block_on(start_on(Err(zbus::Error::InvalidReply), &app, &Start::Open, None)).unwrap();
        let begin = std::time::Instant::now();
        let pages = loop {
            let text = std::fs::read_to_string(&status).unwrap_or_default();
            if let Some(line) = text.lines().find(|line| line.starts_with("THP_enabled:")) {
                break line.to_owned();
            }
            assert!(begin.elapsed() < Duration::from_secs(10), "the app did not start");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(pages, "THP_enabled:\t1");
        std::fs::remove_dir_all(&mark).unwrap();
    }
}
