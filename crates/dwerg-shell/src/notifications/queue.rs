//! Which notice has a banner, and when. Those that have none are only in the list.

use dwerg_services::notices::{Id, Urgency};
use dwerg_settings::AppNotices;

use super::store::Kept;

/// How many wait for a banner at most, with the one that has it.
const MOST: usize = 3;
/// The same when one more is critical.
const MOST_CRITICAL: usize = 10;

/// What the user is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Around {
    /// They do not want to be disturbed.
    pub quiet: bool,
    /// They play.
    pub plays: bool,
    /// A window is all over the main display.
    pub covered: bool,
    /// They look at the list.
    pub listed: bool,
    /// The session is locked, and what is shown is behind that.
    pub locked: bool,
}

/// What becomes of a notice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// It is nowhere.
    Nowhere,
    /// It is only in the list.
    List,
    /// It has a banner.
    Banner,
    /// It has a banner when nothing covers the display any more.
    Waits,
    /// It is told of when the user has stopped playing or is back.
    Held,
}

impl Around {
    /// What becomes of a notice of an app that the user has said this of.
    pub fn verdict(self, kept: &Kept, rule: AppNotices) -> Verdict {
        let notice = &kept.notice;
        let (always, critical) = (rule == AppNotices::Always, notice.urgency == Urgency::Critical);
        match rule {
            AppNotices::Off => Verdict::Nowhere,
            AppNotices::List => Verdict::List,
            _ if self.listed => Verdict::List,
            _ if (always || critical) && self.locked => Verdict::Waits,
            _ if always || critical => Verdict::Banner,
            _ if self.quiet || notice.urgency == Urgency::Low => Verdict::List,
            _ if self.locked || self.plays && !notice.is_call => Verdict::Held,
            _ if self.covered && !self.plays => Verdict::Waits,
            _ => Verdict::Banner,
        }
    }
}

/// The notices that wait for a banner, and the one that has it.
#[derive(Default)]
pub struct Queue {
    /// The one that has it.
    pub now: Option<Kept>,
    waiting: Vec<(Kept, AppNotices)>,
}

impl Queue {
    /// The one of this number.
    pub fn get(&self, number: u64) -> Option<&Kept> {
        self.now.iter().chain(self.waiting.iter().map(|(kept, _)| kept)).find(|kept| kept.number == number)
    }

    /// The number of the one that is called this.
    pub fn number_of(&self, id: &Id) -> Option<u64> {
        let all = self.now.iter().chain(self.waiting.iter().map(|(kept, _)| kept));
        all.into_iter().find(|kept| kept.notice.id == *id).map(|kept| kept.number)
    }

    /// Whether there is none.
    pub fn is_empty(&self) -> bool {
        self.now.is_none() && self.waiting.is_empty()
    }

    /// Puts one in, or in place of the one with its number. Returns whether there was room.
    pub fn push(&mut self, kept: Kept, rule: AppNotices) -> bool {
        if let Some(now) = self.now.as_mut().filter(|now| now.number == kept.number) {
            *now = kept;
            return true;
        }
        if let Some(waits) = self.waiting.iter_mut().find(|(waits, _)| waits.number == kept.number) {
            *waits = (kept, rule);
            return true;
        }
        let count = self.waiting.len() + usize::from(self.now.is_some());
        let most = if kept.notice.urgency == Urgency::Critical { MOST_CRITICAL } else { MOST };
        let has_room = count < most;
        if has_room {
            self.waiting.push((kept, rule));
        }
        has_room
    }

    /// Has another one in the place of the one with its number, if that is there.
    pub fn change(&mut self, kept: &Kept) {
        let mut all = self.now.iter_mut().chain(self.waiting.iter_mut().map(|(waits, _)| waits));
        if let Some(own) = all.find(|own| own.number == kept.number) {
            own.clone_from(kept);
        }
    }

    /// Gives the banner to the next one, if it has none. What cannot have it any more is returned with why.
    pub fn next(&mut self, around: Around) -> Vec<(Kept, Verdict)> {
        let mut over = Vec::new();
        self.waiting.retain(|(kept, rule)| {
            let verdict = around.verdict(kept, *rule);
            let waits = matches!(verdict, Verdict::Banner | Verdict::Waits);
            if !waits {
                over.push((kept.clone(), verdict));
            }
            waits
        });
        if self.now.is_none() {
            let can = |(_, (kept, rule)): &(usize, &(Kept, AppNotices))| around.verdict(kept, *rule) == Verdict::Banner;
            let all = self.waiting.iter().enumerate().filter(can);
            // The first of those that matter the most.
            let first = all.rev().max_by_key(|(_, (kept, _))| kept.notice.urgency).map(|(at, _)| at);
            self.now = first.map(|at| self.waiting.remove(at).0);
        }
        over
    }

    /// Takes one out.
    pub fn take(&mut self, number: u64) {
        self.waiting.retain(|(kept, _)| kept.number != number);
        self.now.take_if(|now| now.number == number);
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use dwerg_services::notices::Notice;

    use super::{super::store::tests::kept, *};

    const ALONE: Around = Around { quiet: false, plays: false, covered: false, listed: false, locked: false };

    fn call() -> Kept {
        let kept = kept(1, "Phone", Urgency::Normal);
        let notice = Notice { is_call: true, ..Notice::clone(&kept.notice) };
        Kept { notice: Rc::new(notice), ..kept }
    }

    #[test]
    fn a_banner_depends_on_what_matters_and_on_what_the_user_does() {
        use Verdict::{Banner, Held, List, Nowhere, Waits};
        let quiet = Around { quiet: true, ..ALONE };
        let covered = Around { covered: true, ..ALONE };
        let plays = Around { plays: true, covered: true, ..ALONE };
        let listed = Around { listed: true, ..ALONE };
        let of = |urgency, rule| {
            let one = kept(1, "Mail", urgency);
            [ALONE, quiet, covered, plays, listed].map(|around| around.verdict(&one, rule))
        };
        assert_eq!(of(Urgency::Normal, AppNotices::Banner), [Banner, List, Waits, Held, List]);
        assert_eq!(of(Urgency::High, AppNotices::Banner), [Banner, List, Waits, Held, List]);
        assert_eq!(of(Urgency::Low, AppNotices::Banner), [List; 5]);
        assert_eq!(of(Urgency::Critical, AppNotices::Banner), [Banner, Banner, Banner, Banner, List]);
        assert_eq!(of(Urgency::Normal, AppNotices::Always), [Banner, Banner, Banner, Banner, List]);
        assert_eq!(of(Urgency::Critical, AppNotices::List), [List; 5]);
        assert_eq!(of(Urgency::Critical, AppNotices::Off), [Nowhere; 5]);
        let locked = Around { locked: true, ..plays };
        let quiet_too = Around { quiet: true, ..locked };
        let of_locked =
            |urgency, rule| [locked, quiet_too].map(|around| around.verdict(&kept(1, "Mail", urgency), rule));
        assert_eq!(of_locked(Urgency::Normal, AppNotices::Banner), [Held, List]);
        assert_eq!(of_locked(Urgency::Critical, AppNotices::Banner), [Waits, Waits]);
        assert_eq!(of_locked(Urgency::Normal, AppNotices::Always), [Waits, Waits]);
        assert_eq!(locked.verdict(&call(), AppNotices::Banner), Held, "nobody can take it");
        let of_a_call = [plays, covered, quiet].map(|around| around.verdict(&call(), AppNotices::Banner));
        assert_eq!(of_a_call, [Banner, Waits, List]);
    }

    fn push(queue: &mut Queue, number: u64, urgency: Urgency) -> bool {
        queue.push(kept(number, "Mail", urgency), AppNotices::Banner)
    }

    fn next(queue: &mut Queue) -> Option<u64> {
        queue.now = None;
        queue.next(ALONE);
        queue.now.as_ref().map(|now| now.number)
    }

    #[test]
    fn three_wait_at_most_and_the_ones_that_matter_go_first() {
        let mut queue = Queue::default();
        assert!(push(&mut queue, 1, Urgency::Normal));
        queue.next(ALONE);
        assert!(push(&mut queue, 2, Urgency::Normal) && push(&mut queue, 3, Urgency::Normal));
        assert!(!push(&mut queue, 4, Urgency::High), "there is no room");
        assert!(push(&mut queue, 5, Urgency::Critical) && push(&mut queue, 3, Urgency::High));
        assert_eq!(std::array::from_fn(|_| next(&mut queue)), [Some(5), Some(3), Some(2), None]);
    }

    #[test]
    fn critical_ones_do_not_wait_without_an_end() {
        let mut queue = Queue::default();
        let had_room = (0..20).filter(|number| push(&mut queue, *number, Urgency::Critical)).count();
        assert_eq!(had_room, MOST_CRITICAL);
        assert!(push(&mut queue, 3, Urgency::Critical), "one that is there can be another");
    }

    #[test]
    fn what_waits_goes_by_what_the_user_does_when_it_is_its_turn() {
        let mut queue = Queue::default();
        push(&mut queue, 1, Urgency::Normal);
        push(&mut queue, 2, Urgency::Critical);
        let covered = Around { covered: true, ..ALONE };
        assert!(queue.next(covered).is_empty());
        assert_eq!(queue.now.take().map(|now| now.number), Some(2));
        assert!(queue.next(covered).is_empty() && queue.now.is_none());
        let over = queue.next(Around { plays: true, ..covered });
        assert_eq!(
            over.iter().map(|(kept, verdict)| (kept.number, *verdict)).collect::<Vec<_>>(),
            [(1, Verdict::Held)]
        );
        assert_eq!(next(&mut queue), None);
    }
}
