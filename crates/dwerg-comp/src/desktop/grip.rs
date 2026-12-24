//! One hand at a time.

use std::collections::BTreeSet;

/// What moves something on the desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Hand {
    /// Fingers that move together on a touchpad.
    Touchpad,
    /// The pointer, while this button of it is down.
    Button(u32),
    /// A finger on a screen.
    Finger(u32),
}

/// What the first hand has. Others get nothing until all of them have let go, and there is no way to put something in the
/// place of what a hand still holds.
#[derive(Debug)]
pub(super) struct Grip<T> {
    /// Without the thing while [`Grip::take`] has it out.
    holds: Option<(Hand, Option<T>)>,
    others: BTreeSet<Hand>,
}

impl<T> Default for Grip<T> {
    fn default() -> Self {
        Self { holds: None, others: BTreeSet::new() }
    }
}

impl<T> Grip<T> {
    /// A hand comes, for this if it is the first one.
    pub fn begin(&mut self, hand: Hand, what: T) {
        if self.holds.is_none() && self.others.is_empty() {
            self.holds = Some((hand, Some(what)));
        } else if self.hand() != Some(hand) {
            self.others.insert(hand);
        }
    }

    /// The one that has it.
    pub fn hand(&self) -> Option<Hand> {
        self.holds.as_ref().map(|(hand, _)| *hand)
    }

    /// Whether a hand has come and not let go yet, also when it got nothing.
    pub fn is_down(&self, hand: Hand) -> bool {
        self.hand() == Some(hand) || self.others.contains(&hand)
    }

    pub fn what(&self) -> Option<&T> {
        self.holds.as_ref()?.1.as_ref()
    }

    /// Takes out what a hand has, to [put](Grip::put) it back as it is after a movement.
    pub fn take(&mut self, hand: Hand) -> Option<T> {
        self.holds.as_mut().filter(|(holds, _)| *holds == hand)?.1.take()
    }

    pub fn put(&mut self, what: T) {
        if let Some((_, place @ None)) = &mut self.holds {
            *place = Some(what);
        }
    }

    /// A hand lets go. Gives what it had.
    pub fn end(&mut self, hand: Hand) -> Option<T> {
        self.others.remove(&hand);
        self.holds.take_if(|(holds, _)| *holds == hand)?.1
    }

    /// Those that a hand would leave behind that nobody hears of any more.
    pub fn forget_others(&mut self, forget: impl Fn(Hand) -> bool) {
        self.others.retain(|hand| !forget(*hand));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_hand_has_it_until_all_have_let_go() {
        let (button, finger) = (Hand::Button(1), Hand::Finger(1));
        let mut grip = Grip::default();
        grip.begin(button, 'a');
        grip.begin(Hand::Touchpad, 'b');
        assert_eq!((grip.take(Hand::Touchpad), grip.take(button)), (None, Some('a')));
        // Nor while it is out.
        grip.begin(finger, 'c');
        grip.put('d');
        grip.put('e');
        assert_eq!((grip.end(finger), grip.end(button)), (None, Some('d')));
        // One of them is still there, so a new one is not the first.
        grip.begin(finger, 'f');
        assert_eq!((grip.end(Hand::Touchpad), grip.end(finger), grip.hand()), (None, None, None));
        grip.begin(finger, 'g');
        assert_eq!(grip.end(finger), Some('g'));
    }
}
