//! The child inherits the terminal and the foreground process group, including Ctrl+C.
use std::{
    collections::HashMap,
    ffi::OsString,
    os::unix::process::ExitStatusExt,
    process::{Command, ExitCode},
    time::SystemTime,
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

fn terminal_signals(handler: Option<extern "C" fn(libc::c_int)>) -> std::io::Result<()> {
    let handler = handler.map_or(libc::SIG_DFL, |f| f as *const () as libc::sighandler_t);
    for signal in [libc::SIGINT, libc::SIGQUIT] {
        // SAFETY: the only handlers are SIG_DFL and a static C function that touches no state.
        if unsafe { libc::signal(signal, handler) } == libc::SIG_ERR {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

pub fn run(args: Vec<OsString>) -> ExitCode {
    let title = args.iter().map(|arg| arg.to_string_lossy()).collect::<Vec<_>>().join(" ");
    let started = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_millis() as i64;
    let live = async_io::block_on(async {
        let bus = Connection::session().await.ok()?;
        let id = send(&bus, 0, &title, "running", started).await.ok()?;
        Some((bus, id))
    });
    // Both bus calls must stay interruptible. During the command, exec resets caught signals
    // in the child, whereas SIG_IGN would survive exec and silence Ctrl+C there too.
    extern "C" fn wait_for_child(_: libc::c_int) {}
    if let Err(error) = terminal_signals(Some(wait_for_child)) {
        tracing::error!("cannot catch a terminal signal: {error}");
        return ExitCode::FAILURE;
    }
    let outcome = Command::new(&args[0]).args(&args[1..]).status();
    if let Err(error) = terminal_signals(None) {
        tracing::error!("cannot restore terminal signals: {error}");
        return ExitCode::FAILURE;
    }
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
        let _ = async_io::block_on(send(&bus, id, &title, state, started));
    }
    ExitCode::from(code as u8)
}
