//! What the reader does, as told by its PAM conversation. PAM has two kinds of message and no more, so whether a warning is
//! about a finger or about the reader is known only from what comes after it.

use dwerg_ui::gpui::SharedString;

use super::wire::Said;
use crate::words;

/// What to show of the reader.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum Reader {
    /// Nobody waits for a finger, and there is nothing to say about that.
    #[default]
    Rests,
    /// It waits for a finger, and may have said how to put it there.
    Reads(Option<SharedString>),
    /// A finger was not the user's. The reader can wait for another one all the same.
    Wrong(SharedString),
    /// It was the user's.
    Right,
    /// It takes no finger before a password was right, and this is why.
    WantsPassword(SharedString),
}

impl Reader {
    /// What it has to say.
    pub(super) fn note(&self) -> Option<SharedString> {
        match self {
            Self::Rests | Self::Right => None,
            Self::Reads(says) => says.clone(),
            Self::Wrong(why) | Self::WantsPassword(why) => Some(why.clone()),
        }
    }
}

/// One conversation with the reader.
#[derive(Debug, Default)]
pub(super) struct Reading {
    pub(super) reader: Reader,
    /// The last warning, while it is not known what it was about.
    warned: Option<SharedString>,
    /// It has asked for a finger, so a warning can be about one.
    asked: bool,
    /// A finger was wrong.
    missed: bool,
}

impl Reading {
    /// It has begun.
    pub(super) fn begins() -> Self {
        Self { reader: Reader::Reads(None), ..Self::default() }
    }

    /// `pam_fprintd` warns of a finger that was wrong and asks for the next one after it. It also warns before it gives up,
    /// with the reason. Where it had asked for a finger, that is its answer to the one that was too many, and one
    /// that wants the password after a long time sounds the same.
    pub(super) fn hears(&mut self, said: &Said) {
        match said {
            Said::Tells(text) => {
                self.asked = true;
                if let Some(why) = self.warned.take() {
                    self.missed = true;
                    self.reader = Reader::Wrong(why);
                } else if !matches!(self.reader, Reader::Wrong(_)) {
                    self.reader = Reader::Reads(Some(text.clone().into()));
                }
            }
            Said::Warns(text) => {
                let why = SharedString::from(text.clone());
                self.missed |= self.warned.replace(why.clone()).is_some();
                self.reader = Reader::Reads(Some(why));
            }
            Said::Waits(_) => {}
            Said::Right => self.reader = Reader::Right,
            // A reader has no questions.
            Said::Asks { .. } | Said::Wrong => {
                (self.warned, self.missed) = (None, true);
                self.reader = Reader::Wrong(words::FINGER_WRONG.into());
            }
            Said::Unavailable(_) => {
                self.missed |= self.asked && self.warned.is_some();
                self.reader = self.warned.take().map_or(Reader::Rests, Reader::WantsPassword);
            }
        }
    }

    /// The conversation is over without an end of its own.
    pub(super) fn breaks_off(&mut self) {
        self.missed |= self.warned.take().is_some();
        self.reader = Reader::Rests;
    }

    /// Whether a finger was wrong in it. Said once, and all of them are one try.
    pub(super) fn take_missed(&mut self) -> bool {
        std::mem::take(&mut self.missed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLACE: &str = "Place your finger on the fingerprint reader";
    const FAILED: &str = "Failed to match fingerprint";
    const AGAIN: &str = "Place your finger on the reader again";
    const LOCKED_OUT: &str = "Too many failed fingerprint attempts. Use your password.";

    fn tells(text: &str) -> Said {
        Said::Tells(text.into())
    }

    fn warns(text: &str) -> Said {
        Said::Warns(text.into())
    }

    fn away() -> Said {
        Said::Unavailable("Authentication service cannot retrieve authentication info".into())
    }

    /// What there is to show after all of it, and whether it was a try.
    fn after(said: &[Said]) -> (Reader, bool) {
        let mut reading = Reading::begins();
        said.iter().for_each(|said| reading.hears(said));
        (reading.reader.clone(), reading.take_missed())
    }

    #[test]
    fn a_reason_for_the_password_stays_and_is_no_try() {
        for why in
            ["Your password is required to enable Touch ID.", "Your password is required to use Touch ID.", LOCKED_OUT]
        {
            assert_eq!(after(&[warns(why), away()]), (Reader::WantsPassword(why.into()), false));
        }
    }

    #[test]
    fn a_wrong_finger_is_a_try_also_when_the_reader_has_enough_of_them() {
        let wrong = [tells(PLACE), warns(FAILED), tells(PLACE)];
        assert_eq!(after(&wrong), (Reader::Wrong(FAILED.into()), true));
        let last = [&wrong[..2], &[Said::Wrong]].concat();
        assert_eq!(after(&last), (Reader::Wrong(words::FINGER_WRONG.into()), true));
        let locked_out = [&wrong[..2], &[warns(LOCKED_OUT), away()]].concat();
        assert_eq!(after(&locked_out), (Reader::WantsPassword(LOCKED_OUT.into()), true));
        // The ones before it were in other conversations.
        let first = [tells(PLACE), warns(LOCKED_OUT), away()];
        assert_eq!(after(&first), (Reader::WantsPassword(LOCKED_OUT.into()), true));
    }

    #[test]
    fn a_finger_that_was_not_read_is_no_try() {
        assert_eq!(after(&[tells(PLACE), warns(AGAIN)]), (Reader::Reads(Some(AGAIN.into())), false));
        assert_eq!(after(&[tells(PLACE), warns(AGAIN), Said::Right]), (Reader::Right, false));
    }

    #[test]
    fn a_reader_that_is_not_there_says_nothing() {
        assert_eq!(after(&[away()]), (Reader::Rests, false));
        assert_eq!(after(&[tells(PLACE), away()]), (Reader::Rests, false));
    }

    /// The next conversation begins with nothing of it, so what may have been a wrong finger counts.
    #[test]
    fn one_that_breaks_off_after_a_warning_was_a_try() {
        let mut reading = Reading::begins();
        [tells(PLACE), warns(FAILED)].iter().for_each(|said| reading.hears(said));
        reading.breaks_off();
        assert_eq!(
            (reading.reader.clone(), reading.take_missed(), reading.take_missed()),
            (Reader::Rests, true, false)
        );
    }
}
