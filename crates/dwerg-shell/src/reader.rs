//! What the reader does, as told by its PAM conversation and by fprintd. PAM has two kinds of message and no more, so what a
//! warning is about is known from its words, and from what comes after it.

use dwerg_ui::{
    fingerprint::{Kind, Says, Sign, Why},
    gpui::SharedString,
};

use crate::lock::Said;

/// `pam_fprintd`'s own words, which it says in English: nothing in this program sets a locale for it.
const NO_MATCH: &str = "Failed to match fingerprint";
const REASONS: [(&str, Why); 3] = [
    ("Your password is required to enable Touch ID.", Why::AfterBoot),
    ("Too many failed fingerprint attempts. Use your password.", Why::LockedOut),
    ("Your password is required to use Touch ID.", Why::Late),
];

/// What to show of the reader.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Reader {
    /// There is none, or none of the user's fingers is known to it.
    #[default]
    Rests,
    /// It has this to say.
    Says(Says),
    /// The finger has to be put there in another way.
    Hints(SharedString),
}

/// One conversation with the reader.
#[derive(Debug, Default)]
pub(crate) struct Reading {
    pub(crate) reader: Reader,
    /// It has asked for a finger, so a reason for the password can be the answer to one.
    asked: bool,
    /// It waits for a finger that was not wrong yet.
    waits: bool,
    /// The last warning had words that are not known here.
    unsure: bool,
    /// A finger was wrong.
    missed: bool,
}

impl Reader {
    /// The line below the sign.
    pub(crate) fn words(&self, kind: Kind) -> Option<SharedString> {
        match self {
            Self::Rests => None,
            Self::Says(says) => Some(kind.words(*says).into()),
            Self::Hints(hint) => Some(hint.clone()),
        }
    }

    /// The sign above it.
    pub(crate) fn sign(&self) -> Sign {
        match self {
            Self::Rests | Self::Hints(_) => Sign::Rests,
            Self::Says(says) => (*says).into(),
        }
    }
}

impl Reading {
    /// The next conversation begins. What was said last stays until this one says something.
    pub(crate) fn next(&mut self) {
        (self.asked, self.waits, self.unsure) = (false, false, false);
    }

    /// The machine has slept. Unless the next conversation begins `at_once`, only the reason for a password still holds.
    pub(crate) fn wakes(&mut self, said: Reader, at_once: bool) {
        if at_once {
            self.reader = said;
        } else if !matches!(self.reader, Reader::Says(Says::WantsPassword(_))) {
            self.reader = Reader::Rests;
        }
        self.touched(false);
    }

    /// Takes what the conversation said. `pam_fprintd` warns of a finger that was wrong and asks for the next one after it. It
    /// also warns of a finger that it could not read, which is no try, and before it gives up, with the reason. Where it had
    /// asked for a finger, that is its answer to the one that was too many, and one that wants the password after a long time
    /// sounds the same. True when one more finger was wrong.
    pub(crate) fn hears(&mut self, said: &Said) -> bool {
        match said {
            Said::Tells(_) => {
                let begins = !std::mem::replace(&mut self.asked, true);
                self.missed |= self.unsure;
                self.waits = true;
                if std::mem::take(&mut self.unsure) {
                    self.reader = Reader::Says(Says::Wrong { again: true });
                    return true;
                }
                if begins {
                    self.reader = Reader::Says(Says::Ready);
                }
            }
            Said::Warns(text) => {
                let why = REASONS.iter().find(|(words, _)| words == text).map(|(_, why)| *why);
                let why = why.or_else(|| text.to_lowercase().contains("password").then_some(Why::Unknown));
                self.unsure = why.is_none() && text != NO_MATCH;
                self.missed |= text == NO_MATCH || self.asked && why.is_some();
                self.reader = match why {
                    Some(why) => Reader::Says(Says::WantsPassword(why)),
                    // What else there is to say does not change that.
                    None if matches!(self.reader, Reader::Says(Says::WantsPassword(_))) => return false,
                    None if text == NO_MATCH => Reader::Says(Says::Wrong { again: true }),
                    None => Reader::Hints(text.clone().into()),
                };
                return text == NO_MATCH && std::mem::take(&mut self.waits);
            }
            // What was painted last goes with the lock.
            Said::Waits(_) | Said::Right => {}
            // A reader has no questions.
            Said::Asks { .. } | Said::Wrong => {
                self.missed = true;
                if !matches!(self.reader, Reader::Says(Says::WantsPassword(_))) {
                    self.reader = Reader::Says(Says::Wrong { again: false });
                    return std::mem::take(&mut self.waits);
                }
            }
            Said::Unavailable(_) => {
                self.unsure &= self.asked;
                self.goes();
            }
        }
        false
    }

    /// Whether this is about the reader, in a conversation that has the reader first and asks for a password after it.
    pub(crate) fn concerns(&self, said: &Said) -> bool {
        match said {
            Said::Tells(text) => text.to_lowercase().contains("finger"),
            Said::Warns(text) => self.asked || REASONS.iter().any(|(words, _)| words == text),
            _ => false,
        }
    }

    /// Such a conversation asks for the password now, so the reader takes no more fingers in it. That its time ran out is not
    /// worth a word.
    pub(crate) fn gives_way(&mut self) {
        self.next();
        self.reader = match std::mem::take(&mut self.reader) {
            Reader::Says(Says::Wrong { .. }) => Reader::Says(Says::Wrong { again: false }),
            Reader::Says(Says::WantsPassword(why)) => Reader::Says(Says::WantsPassword(why)),
            _ => Reader::Rests,
        };
    }

    /// The conversation is over, or its process is. Why a password is needed stays there to be read.
    pub(crate) fn goes(&mut self) {
        self.missed |= std::mem::take(&mut self.unsure);
        if !matches!(self.reader, Reader::Rests | Reader::Says(Says::WantsPassword(_))) {
            self.reader = Reader::Says(Says::Gone);
        }
    }

    /// A finger came to the reader, or went. What it said of the last one stays until the next.
    pub(crate) fn touched(&mut self, touched: bool) {
        let is = |says| self.reader == Reader::Says(says);
        let waits = is(Says::Ready) || is(Says::Wrong { again: true }) || matches!(self.reader, Reader::Hints(_));
        if touched && waits {
            self.reader = Reader::Says(Says::Reads);
        } else if !touched && is(Says::Reads) {
            self.reader = Reader::Says(Says::Ready);
        }
    }

    /// Whether a finger was wrong in it. Said once, and all of them are one try.
    pub(crate) fn take_missed(&mut self) -> bool {
        std::mem::take(&mut self.missed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLACE: &str = "Place your finger on the fingerprint reader";
    const AGAIN: &str = "Place your finger on the reader again";

    fn tells(text: &str) -> Said {
        Said::Tells(text.into())
    }

    fn warns(text: &str) -> Said {
        Said::Warns(text.into())
    }

    fn away() -> Said {
        Said::Unavailable("Authentication service cannot retrieve authentication info".into())
    }

    fn reading(said: &[Said]) -> Reading {
        let mut reading = Reading::default();
        for said in said {
            reading.hears(said);
        }
        reading
    }

    /// What there is to show after all of it, and whether it was a try.
    fn after(said: &[Said]) -> (Reader, bool) {
        let mut reading = reading(said);
        (reading.reader.clone(), reading.take_missed())
    }

    fn wants(why: Why) -> Reader {
        Reader::Says(Says::WantsPassword(why))
    }

    #[test]
    fn a_reason_for_the_password_stays_and_is_no_try_before_a_finger_was_asked_for() {
        let others = [("A password first, please.", Why::Unknown)];
        for (words, why) in REASONS.into_iter().chain(others) {
            assert_eq!(after(&[warns(words), away()]), (wants(why), false));
            assert_eq!(
                after(&[tells(PLACE), warns(words), away()]),
                (wants(why), true),
                "it is the answer to a finger"
            );
        }
    }

    #[test]
    fn a_wrong_finger_is_a_try_also_when_the_reader_has_enough_of_them() {
        let wrong = |again| Reader::Says(Says::Wrong { again });
        let first = [tells(PLACE), warns(NO_MATCH)];
        assert_eq!(after(&[&first[..], &[tells(PLACE)]].concat()), (wrong(true), true));
        assert_eq!(after(&[tells(PLACE), warns("Another word for it"), tells(PLACE)]), (wrong(true), true));
        assert_eq!(after(&[&first[..], &[Said::Wrong]].concat()), (wrong(false), true));
        let locked_out = [&first[..], &[warns(REASONS[1].0), away()]].concat();
        assert_eq!(after(&locked_out), (wants(Why::LockedOut), true));
    }

    /// `pam_fprintd` can end without a warning about the last one, and also end after it.
    #[test]
    fn each_wrong_finger_is_shown_once() {
        let shown = |said: &[Said]| {
            let mut reading = Reading::default();
            said.iter().filter(|said| reading.hears(said)).count()
        };
        assert_eq!(shown(&[tells(PLACE), warns(NO_MATCH), tells(PLACE), Said::Wrong]), 2);
        assert_eq!(shown(&[tells(PLACE), warns(NO_MATCH), tells(PLACE), warns(NO_MATCH), Said::Wrong]), 2);
        assert_eq!(shown(&[tells(PLACE), warns("Another word for it"), tells(PLACE), Said::Wrong]), 2);
        assert_eq!(shown(&[tells(PLACE), warns(AGAIN), warns(REASONS[1].0), away()]), 0);
    }

    /// The service can answer either way after it. It stays a try, which is the strict side.
    #[test]
    fn a_reason_for_the_password_also_stays_when_the_reader_says_wrong_after_it() {
        for (words, why) in REASONS {
            assert_eq!(after(&[tells(PLACE), warns(words), Said::Wrong]), (wants(why), true));
        }
    }

    #[test]
    fn after_a_sleep_with_a_try_that_waits_only_a_reason_for_the_password_is_left() {
        let woken = |said: &[Said], at_once| {
            let mut reading = reading(said);
            let said = reading.reader.clone();
            reading.goes();
            reading.wakes(said, at_once);
            reading.reader
        };
        let wrong = [tells(PLACE), warns(NO_MATCH), tells(PLACE)];
        assert_eq!(woken(&wrong, false), Reader::Rests);
        assert_eq!(woken(&wrong, true), Reader::Says(Says::Wrong { again: true }));
        assert_eq!(woken(&[warns(REASONS[0].0)], false), wants(Why::AfterBoot));
    }

    #[test]
    fn a_finger_that_was_not_read_is_no_try() {
        assert_eq!(after(&[tells(PLACE), warns(AGAIN)]), (Reader::Hints(AGAIN.into()), false));
        assert_eq!(
            after(&[tells(PLACE), warns(AGAIN), warns(AGAIN), Said::Right]),
            (Reader::Hints(AGAIN.into()), false)
        );
    }

    #[test]
    fn only_a_reader_that_was_offered_is_missed() {
        assert_eq!(after(&[away()]), (Reader::Rests, false));
        assert_eq!(after(&[tells(PLACE), away()]), (Reader::Says(Says::Gone), false));
        assert_eq!(
            after(&[tells(PLACE), warns(AGAIN), away()]),
            (Reader::Says(Says::Gone), true),
            "it may have been one"
        );
    }

    /// The next conversation cannot say what was wrong in the one before.
    #[test]
    fn one_that_breaks_off_after_a_warning_was_a_try() {
        let mut reading = reading(&[tells(PLACE), warns(AGAIN)]);
        reading.goes();
        assert_eq!((reading.take_missed(), reading.take_missed()), (true, false));
    }

    #[test]
    fn what_was_said_stays_until_the_next_conversation_says_something() {
        let mut reading = reading(&[warns(REASONS[0].0), away()]);
        reading.next();
        assert_eq!(reading.reader, wants(Why::AfterBoot));
        reading.hears(&tells(PLACE));
        assert_eq!((reading.reader.clone(), reading.take_missed()), (Reader::Says(Says::Ready), false));
    }

    #[test]
    fn where_the_password_comes_after_it_only_what_matters_for_that_stays() {
        let given = |said: &[Said]| {
            let mut reading = reading(said);
            reading.gives_way();
            reading.reader
        };
        assert_eq!(given(&[tells(PLACE)]), Reader::Rests);
        assert_eq!(given(&[tells(PLACE), warns("Verification timed out")]), Reader::Rests);
        assert_eq!(given(&[tells(PLACE), warns(NO_MATCH)]), Reader::Says(Says::Wrong { again: false }));
        assert_eq!(given(&[warns(REASONS[0].0)]), wants(Why::AfterBoot));
        assert_eq!(given(&[tells(PLACE), warns(REASONS[1].0), warns("Account locked")]), wants(Why::LockedOut));
    }

    #[test]
    fn what_is_not_about_the_reader_is_told_apart() {
        let new = Reading::default();
        assert!(new.concerns(&tells(PLACE)) && new.concerns(&warns(REASONS[1].0)));
        assert!(!new.concerns(&tells("Last login: today")) && !new.concerns(&warns("Account locked")));
        assert!(reading(&[tells(PLACE)]).concerns(&warns("Account locked")), "it is the reader's turn");
        let mut after = reading(&[tells(PLACE)]);
        after.gives_way();
        assert!(!after.concerns(&warns("Account locked")));
    }

    #[test]
    fn a_touch_is_read_and_what_was_said_of_the_last_one_stays_until_then() {
        let mut reading = reading(&[tells(PLACE), warns(NO_MATCH), tells(PLACE)]);
        let wrong = reading.reader.clone();
        reading.touched(false);
        assert_eq!(reading.reader, wrong);
        reading.touched(true);
        assert_eq!(reading.reader, Reader::Says(Says::Reads));
        reading.touched(false);
        assert_eq!(reading.reader, Reader::Says(Says::Ready));
        let mut wants = Reading { reader: wants(Why::Late), ..Reading::default() };
        wants.touched(true);
        assert_eq!(wants.reader, Reader::Says(Says::WantsPassword(Why::Late)));
    }
}
