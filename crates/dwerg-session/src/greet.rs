//! What greetd starts as its greeter: the compositor as the login screen, and again when it dies. greetd takes the end of this
//! process for the end of the login screen, and starts the session after it.

use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::Path,
    process::{Child, Command},
    time::{Duration, Instant},
};

use async_io::{Async, Timer, block_on};
use dwerg_curtain::NO_GREETER;
use dwerg_setup::Sessions;
use futures_lite::future::or;
use rustix::process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal};
use zbus::{Connection, connection::Builder};

use crate::Failure;

/// One that lived for so long was there, and may have died of something that does not come again.
const LIVED: Duration = Duration::from_secs(30);
/// So many in a row that did not are the last. The unit counts the ends of greetd, and starts GDM in its place.
const TRIES: u32 = 3;
const USELESS: &str = "the login screen does not work on this machine";
const WAIT: Duration = Duration::from_millis(500);

/// How long logind may take for an answer.
const ANSWERS: Duration = Duration::from_secs(5);
/// How long after no answer it is asked again.
const AGAIN: Duration = Duration::from_secs(1);

async fn system_bus() -> zbus::Result<Connection> {
    Builder::system()?.method_timeout(ANSWERS).build().await
}

pub fn greet() -> Result<(), Failure> {
    let bus = block_on(system_bus()).inspect_err(|error| tracing::warn!("nobody says who is logged in: {error}")).ok();
    let sessions = bus.as_ref().map(Sessions::new);
    let is_beside = dwerg_curtain::is_beside();
    if let (true, Some(sessions)) = (is_beside, &sessions) {
        let socket = std::env::var_os("GREETD_SOCK");
        let terminal = std::env::var("XDG_VTNR").ok().and_then(|vt| vt.parse::<u32>().ok());
        let again = socket.zip(terminal).is_some_and(|(socket, vt)| {
            let marker = Path::new("/run/dwerg-switch").join(vt.to_string());
            after_logout(&marker, Path::new(&socket)).unwrap_or_else(|error| {
                tracing::warn!("cannot tell whether a session ended: {error}");
                false
            })
        });
        if gives_back(sessions, again) {
            return Ok(());
        }
    }
    let (mut switch, first) = if is_beside { (bus, None) } else { (None, sessions) };
    if let Some(sessions) = &switch.as_ref().map(Sessions::new)
        && (gives_way(sessions) || block_on(sessions.user_is_seen()).unwrap_or(false))
    {
        return Ok(());
    }
    let ended = keep(LIVED, WAIT, switch.as_mut(), || {
        if let Some(sessions) = &first {
            waits(sessions);
        }
        let mut compositor = Command::new("dwerg");
        compositor.arg("--greeter");
        // The greeter account has / as its home. Its runtime directory lives until its last login screen ends.
        if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
            let cache = Path::new(&runtime).join("dwerg-greeter-cache");
            match fs::create_dir_all(&cache) {
                Ok(()) => {
                    compositor.env("XDG_CACHE_HOME", cache);
                }
                Err(error) => tracing::warn!("the login screen has no shader cache: {error}"),
            }
        }
        compositor
    });
    if let (Err(_), Some(bus)) = (&ended, &switch) {
        // GDM comes in place of the first login screen only, and nothing else would be seen on this terminal.
        goes_back(&Sessions::new(bus));
    }
    ended
}

// greetd uses one listener for its lifetime. Each greeter after the first follows a logout.
// A new daemon can reuse the same PID and socket name.
fn after_logout(file: &Path, socket: &Path) -> io::Result<bool> {
    let listener = fs::metadata(socket)?;
    let id = format!("{}:{}:{}", listener.ino(), listener.ctime(), listener.ctime_nsec());
    if fs::read_to_string(file).is_ok_and(|before| before == id) {
        return Ok(true);
    }
    fs::write(file, id)?;
    Ok(false)
}

fn gives_back(sessions: &Sessions, again: bool) -> bool {
    let result = if again { block_on(sessions.after_logout()) } else { block_on(sessions.give_back()) };
    result.unwrap_or_else(|error| {
        tracing::warn!("the desktop that was seen before does not come back: {error}");
        false
    })
}

/// After the session of a second user the login screen that the machine started with can be there, and one is enough.
fn gives_way(sessions: &Sessions) -> bool {
    let own = std::env::var("XDG_SESSION_ID").unwrap_or_else(|_| "auto".into());
    block_on(sessions.go_to_another_login_screen(&own)).unwrap_or_else(|error| {
        tracing::warn!("this login screen comes also when there is another one: {error}");
        false
    })
}

/// A session can end while the one of somebody else is seen, and the login screen after it takes the displays from nobody.
fn waits(sessions: &Sessions) {
    if let Err(error) = block_on(sessions.wait_until_none_is_seen()) {
        tracing::warn!("the login screen comes whoever is seen: {error}");
    }
}

fn goes_back(sessions: &Sessions) {
    match block_on(sessions.after_greeter_failure()) {
        Ok(true) => {}
        Ok(false) => tracing::error!("no session comes in place of the login screen"),
        Err(error) => tracing::error!("no session comes in place of the login screen: {error}"),
    }
}

/// Asks logind until it answers. Each further try has a connection of its own, for the one before can have ended with the bus.
async fn answer<T>(bus: &mut Connection, ask: impl AsyncFn(&Sessions) -> Result<T, dwerg_setup::Error>) -> T {
    loop {
        let sessions = Sessions::new(bus);
        let said = async {
            ask(&sessions).await.inspect_err(|error| tracing::warn!("nobody says who has the seat: {error}")).ok()
        };
        // zbus reads a property in a task of the connection's, and runs none once that has ended.
        let ended = async {
            bus.closed().await;
            tracing::warn!("nobody says who has the seat: the system bus has ended");
            None
        };
        if let Some(said) = or(said, ended).await {
            return said;
        }
        Timer::after(AGAIN).await;
        match system_bus().await {
            Ok(again) => *bus = again,
            Err(error) => tracing::warn!("the system bus is not there: {error}"),
        }
    }
}

/// A terminal switch outside the greeter has no unlock request from its shell.
async fn switched(child: &Child, bus: &mut Connection) -> Result<bool, Failure> {
    let process = Async::new(pidfd_open(Pid::from_child(child), PidfdFlags::empty())?)?;
    let ended = async {
        process.readable().await?;
        Ok(false)
    };
    let back = async {
        answer(bus, Sessions::wait_until_user_is_seen).await;
        pidfd_send_signal(process.get_ref(), Signal::TERM)?;
        Ok(true)
    };
    or(ended, back).await
}

/// Runs it until it has let somebody in.
fn keep(
    lived: Duration,
    wait: Duration,
    mut switch: Option<&mut Connection>,
    mut program: impl FnMut() -> Command,
) -> Result<(), Failure> {
    let mut short = 0;
    loop {
        let mut program = program();
        let begin = Instant::now();
        let mut back = false;
        let ended = program.spawn().and_then(|mut child| {
            if let Some(bus) = switch.as_deref_mut() {
                match block_on(switched(&child, bus)) {
                    Ok(returned) => back = returned,
                    Err(error) => tracing::warn!("cannot follow the seat of the login screen: {error}"),
                }
            }
            child.wait()
        });
        // It takes a while to end, and somebody may have come back to it meanwhile. Their terminal would stay empty.
        if let (true, Ok(_), Some(bus)) = (back, &ended, switch.as_deref_mut()) {
            if block_on(answer(bus, Sessions::user_is_seen)) {
                return Ok(());
            }
            continue;
        }
        match &ended {
            Ok(status) if status.success() => return Ok(()),
            Ok(status) if status.code() == Some(NO_GREETER.into()) => return Err(USELESS.into()),
            Ok(status) => tracing::error!("the login screen ended with {status}"),
            Err(error) => tracing::error!("the login screen does not start: {error}"),
        }
        short = if begin.elapsed() < lived { short + 1 } else { 0 };
        if short == TRIES {
            return Err(USELESS.into());
        }
        // The first is most likely by chance, and nobody should wait for the next.
        if short > 1 {
            std::thread::sleep(wait);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_later_greeters_from_the_same_greetd_follow_a_logout() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let marker = dir.path().join("2");
        let socket = dir.path().join("greeter.sock");
        let _first = std::os::unix::net::UnixListener::bind(&socket)?;
        assert!(!after_logout(&marker, &socket)?);
        assert!(after_logout(&marker, &socket)?);
        assert!(after_logout(&marker, &socket)?);
        fs::remove_file(&socket)?;
        let _next = std::os::unix::net::UnixListener::bind(&socket)?;
        assert!(!after_logout(&marker, &socket)?);
        Ok(())
    }

    fn run(lived: Duration, codes: &[u8]) -> (bool, usize) {
        let mut runs = 0;
        let ended = keep(lived, Duration::ZERO, None, || {
            let mut command = Command::new("sh");
            command.args(["-c", &format!("exit {}", codes[runs])]);
            runs += 1;
            command
        });
        (ended.is_ok(), runs)
    }

    #[test]
    fn a_login_screen_that_dies_is_started_until_it_lets_somebody_in() {
        assert_eq!(run(LIVED, &[1, 1, 0]), (true, 3));
    }

    #[test]
    fn one_that_never_works_is_given_up() {
        assert_eq!(run(LIVED, &[1; 9]), (false, 3));
    }

    /// Its own tries can take longer than what counts as a while.
    #[test]
    fn one_that_says_that_it_is_of_no_use_is_given_up_at_once() {
        assert_eq!(run(Duration::ZERO, &[1, NO_GREETER, 0]), (false, 2));
    }

    #[test]
    fn one_that_was_there_for_a_while_is_always_started_again() {
        assert_eq!(run(Duration::ZERO, &[1, 1, 1, 1, 1, 1, 1, 0]), (true, 8));
    }

    #[test]
    fn a_program_that_is_not_there_is_given_up() {
        assert!(keep(LIVED, Duration::ZERO, None, || Command::new("/nowhere/dwerg")).is_err());
    }
}
