//! The child inherits the terminal and the foreground process group, including Ctrl+C.
use std::{
    collections::HashMap,
    ffi::OsString,
    os::unix::process::ExitStatusExt,
    path::Path,
    process::{Command, ExitCode},
    time::{Duration, SystemTime},
};
use zbus::{Connection, zvariant::Value};

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

async fn send(bus: &Connection, id: u32, title: &str, state: &str, started: i64) -> zbus::Result<u32> {
    let hints = HashMap::from([
        ("x-dwerg-live", Value::from("task")),
        ("x-dwerg-live-state", Value::from(state)),
        ("x-dwerg-live-since", Value::from(started)),
        ("resident", true.into()),
        ("desktop-entry", "org.dwerg.Session".into()),
    ]);
    let body = ("Terminal", id, "utilities-terminal-symbolic", title, "", Vec::<String>::new(), hints, 0_i32);
    bus.call_method(Some(NAME), PATH, Some(NAME), "Notify", &body).await?.body().deserialize()
}

fn bounded<T>(request: impl Future<Output = Option<T>>) -> Option<T> {
    let limit = async {
        async_io::Timer::after(Duration::from_millis(500)).await;
        None
    };
    async_io::block_on(crate::leader::first(request, limit))
}

pub fn run(args: Vec<OsString>, title: Option<String>) -> ExitCode {
    let title = title.unwrap_or_else(|| {
        Path::new(&args[0]).file_name().map_or_else(|| "Command".into(), |name| name.to_string_lossy().into_owned())
    });
    let started = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_millis() as i64;
    let live = bounded(async {
        let bus = Connection::session().await.ok()?;
        let id = send(&bus, 0, &title, "running", started).await.ok()?;
        Some((bus, id))
    });
    // The first bus call stays interruptible. From here through exit, only the child's status counts.
    // exec resets caught signals in the child, whereas SIG_IGN would silence Ctrl+C there too.
    extern "C" fn wait_for_child(_: libc::c_int) {}
    for signal in [libc::SIGINT, libc::SIGQUIT] {
        // SAFETY: the handler has the C signal ABI, touches no state and lives until process exit.
        if unsafe { libc::signal(signal, wait_for_child as *const () as libc::sighandler_t) } == libc::SIG_ERR {
            tracing::error!("cannot catch a terminal signal: {}", std::io::Error::last_os_error());
            return ExitCode::FAILURE;
        }
    }
    let outcome = Command::new(&args[0]).args(&args[1..]).status();
    let (state, code) = match outcome {
        Ok(status) if status.success() => ("done", 0),
        Ok(status) if matches!(status.signal(), Some(libc::SIGINT | libc::SIGQUIT)) => {
            ("cancelled", 128 + status.signal().unwrap_or_default())
        }
        Ok(status) => ("failed", status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or_default())),
        Err(error) => {
            tracing::error!("cannot start the command: {error}");
            ("failed", if error.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 })
        }
    };
    if let Some((bus, id)) = live {
        let title = match state {
            "failed" => format!("{title} failed"),
            "done" => format!("{title} finished"),
            _ => title,
        };
        bounded(async { send(&bus, id, &title, state, started).await.ok() });
    }
    ExitCode::from(code as u8)
}
