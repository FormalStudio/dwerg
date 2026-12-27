//! What greetd starts as its greeter: the compositor as the login screen, and again when it dies. greetd takes the end of this
//! process for the end of the login screen, and starts the session after it.

use std::{
    process::Command,
    time::{Duration, Instant},
};

use dwerg_curtain::NO_GREETER;

use crate::Failure;

/// One that lived for so long was there, and may have died of something that does not come again.
const LIVED: Duration = Duration::from_secs(30);
/// So many in a row that did not are the last. The unit counts the ends of greetd, and starts GDM in its place.
const TRIES: u32 = 3;
const USELESS: &str = "the login screen does not work on this machine";
const WAIT: Duration = Duration::from_millis(500);

pub fn greet() -> Result<(), Failure> {
    keep(LIVED, WAIT, || {
        let mut compositor = Command::new("dwerg");
        compositor.arg("--greeter");
        compositor
    })
}

/// Runs it until it has let somebody in.
fn keep(lived: Duration, wait: Duration, mut program: impl FnMut() -> Command) -> Result<(), Failure> {
    let mut short = 0;
    loop {
        let begin = Instant::now();
        let ended = program().status();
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
