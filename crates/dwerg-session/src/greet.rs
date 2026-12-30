//! What greetd starts as its greeter: the compositor as the login screen, and again when it dies. greetd takes the end of this
//! process for the end of the login screen, and starts the session after it.

use std::{
    process::Command,
    time::{Duration, Instant},
};

use async_io::block_on;
use dwerg_curtain::NO_GREETER;
use dwerg_setup::Sessions;
use zbus::connection::Builder;

use crate::Failure;

/// One that lived for so long was there, and may have died of something that does not come again.
const LIVED: Duration = Duration::from_secs(30);
/// So many in a row that did not are the last. The unit counts the ends of greetd, and starts GDM in its place.
const TRIES: u32 = 3;
const USELESS: &str = "the login screen does not work on this machine";
const WAIT: Duration = Duration::from_millis(500);

/// How long logind may take for an answer.
const ANSWERS: Duration = Duration::from_secs(5);

pub fn greet() -> Result<(), Failure> {
    let logind = block_on(async { Builder::system()?.method_timeout(ANSWERS).build().await });
    let sessions = logind.map(|bus| Sessions::new(&bus));
    let sessions = sessions.inspect_err(|error| tracing::warn!("nobody says who is logged in: {error}")).ok();
    let is_beside = dwerg_curtain::is_beside();
    if let (true, Some(sessions)) = (is_beside, &sessions) {
        gives_back(sessions);
    }
    if is_beside && sessions.as_ref().is_some_and(gives_way) {
        return Ok(());
    }
    let ended = keep(LIVED, WAIT, || {
        if let Some(sessions) = &sessions {
            waits(sessions);
        }
        let mut compositor = Command::new("dwerg");
        compositor.arg("--greeter");
        compositor
    });
    if let (Err(_), true, Some(sessions)) = (&ended, is_beside, &sessions) {
        // GDM comes in place of the first login screen only, and nothing else would be seen on this terminal.
        goes_back(sessions);
    }
    ended
}

/// greetd without `packaging/greetd/unseen-session.patch` has its terminal be seen for each login screen, also after a session
/// that ended while somebody else was at work.
fn gives_back(sessions: &Sessions) {
    if let Err(error) = block_on(sessions.give_back()) {
        tracing::warn!("the desktop that was seen before does not come back: {error}");
    }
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
    let goes = async {
        match sessions.open().await?.first() {
            Some(session) => sessions.return_to(session).await,
            None => Ok(()),
        }
    };
    if let Err(error) = block_on(goes) {
        tracing::error!("no session comes in place of the login screen: {error}");
    }
}

/// Runs it until it has let somebody in.
fn keep(lived: Duration, wait: Duration, mut program: impl FnMut() -> Command) -> Result<(), Failure> {
    let mut short = 0;
    loop {
        let mut program = program();
        let begin = Instant::now();
        let ended = program.status();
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

    fn run(lived: Duration, codes: &[u8]) -> (bool, usize) {
        let mut runs = 0;
        let ended = keep(lived, Duration::ZERO, || {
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
        assert!(keep(LIVED, Duration::ZERO, || Command::new("/nowhere/dwerg")).is_err());
    }
}
