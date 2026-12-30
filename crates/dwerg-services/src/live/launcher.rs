//! Launcher updates are deltas. A progress-only update must keep the previous visibility.
use super::{Activity, Change, Progress, Source, hints::Fields};
use crate::notices::get;
use std::{collections::HashMap, sync::Once};

/// The apps that one connection shows progress for at once, and those of which it says a value without showing it. Any program
/// can name any app, and no other is refused for it.
const PER_SENDER: usize = 8;

/// A connection and the app that it speaks for.
pub(crate) type Key = (String, String);

#[derive(Default)]
struct Launcher {
    shown: bool,
    last: Option<f64>,
    /// Whoever looks at it has a row for it.
    is_told: bool,
    /// That row was hidden since the last look, and what comes after that is a new one.
    closed: bool,
    set: bool,
}

/// What launchers say now, by connection and app, whether anybody has looked at it or not.
///
/// An app that is hidden before anybody has seen it leaves nothing. So the rows that still have to be taken away are at most
/// those that their connection could show at once, as long as whoever looks does so in the order of [`Look::Due`].
#[derive(Default)]
pub(crate) struct Launchers(HashMap<String, HashMap<String, Launcher>>);

/// What an update means for whoever is to look.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Look {
    /// There is something to take, which is said once until it is taken.
    Due(Key),
    /// There is nothing to take any more.
    Over(Key),
}

impl Launchers {
    /// Leaves only what somebody has to be told of a connection that has gone, and says whether there is any.
    pub fn leaves(&mut self, owner: &str) -> bool {
        let Some(apps) = self.0.get_mut(owner) else { return false };
        apps.retain(|_, launcher| launcher.is_told || launcher.set);
        let is_any = !apps.is_empty();
        if !is_any {
            self.0.remove(owner);
        }
        is_any
    }

    pub fn left(&mut self, owner: &str) {
        self.0.remove(owner);
    }

    /// Whether nobody has a row for anything of a connection.
    pub fn is_unseen(&self, owner: &str) -> bool {
        self.0.get(owner).is_none_or(|apps| apps.values().all(|launcher| !launcher.is_told))
    }

    /// An app that the sender is not.
    pub fn refuse(&mut self, (owner, id): &Key) {
        if let Some(apps) = self.0.get_mut(owner) {
            apps.remove(id);
            if apps.is_empty() {
                self.0.remove(owner);
            }
        }
    }

    /// Adds an update to what is there.
    pub fn hear(&mut self, owner: &str, uri: &str, properties: &Fields) -> Option<Look> {
        let id = uri.strip_prefix("application://")?.strip_suffix(".desktop")?;
        if id.is_empty() || id.len() > 255 || id.contains('/') {
            return None;
        }
        let key = (owner.to_owned(), id.to_owned());
        let visible = get::<bool>(properties, "progress-visible");
        let value = get::<f64>(properties, "progress").filter(|p| p.is_finite());
        if visible == Some(false) {
            let launcher = self.0.get_mut(owner)?.get_mut(id)?;
            let waits = launcher.closed || launcher.set;
            if launcher.is_told {
                *launcher = Launcher { is_told: true, closed: true, ..Launcher::default() };
                return (!waits).then_some(Look::Due(key));
            }
            self.refuse(&key);
            return waits.then_some(Look::Over(key));
        }
        if visible.is_none() && value.is_none() {
            return None;
        }
        let apps = self.0.entry(owner.to_owned()).or_default();
        let was_shown = apps.get(id).is_some_and(|launcher| launcher.shown);
        let shown = visible.unwrap_or(was_shown);
        // One whose row still has to be taken away takes up no room until it has a value.
        let takes_room = |launcher: &Launcher| launcher.shown == shown && (shown || launcher.last.is_some());
        let is_new = apps.get(id).is_none_or(|launcher| !takes_room(launcher));
        if is_new && apps.values().filter(|other| takes_room(other)).count() >= PER_SENDER {
            REFUSED.call_once(|| tracing::warn!("a program shows progress for more apps than there is room for"));
            return None;
        }
        let launcher = apps.entry(id.to_owned()).or_default();
        let waits = launcher.closed || launcher.set;
        launcher.shown = shown;
        launcher.last = value.or(launcher.last);
        launcher.set |= shown;
        (launcher.set && !waits).then_some(Look::Due(key))
    }

    /// What has become of one since the last look: its end, and then what it is now.
    pub fn take(&mut self, key: &Key) -> [Option<Change>; 2] {
        let launcher = self.0.get_mut(&key.0).and_then(|apps| apps.get_mut(&key.1));
        let Some(launcher) = launcher else { return [None, None] };
        let source = Source::Launcher(key.0.clone(), key.1.clone());
        let (closed, set) = (std::mem::take(&mut launcher.closed), std::mem::take(&mut launcher.set));
        launcher.is_told = launcher.shown;
        let last = launcher.last;
        if !launcher.shown && last.is_none() {
            self.refuse(key);
        }
        let set = set.then(|| {
            let (owner, id) = key.clone();
            let name = id.rsplit('.').next().unwrap_or(&id).to_owned();
            let mut item = Activity::new(source.clone(), owner, id, name);
            item.progress = last.map_or(Progress::Unknown, |n| Progress::Fraction(n.clamp(0., 1.)));
            Change::Set(Box::new(item))
        });
        [closed.then_some(Change::Close(source)), set]
    }
}

static REFUSED: Once = Once::new();

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use super::*;
    use zbus::zvariant::Value;

    fn fields(visible: Option<bool>, progress: Option<f64>) -> Fields {
        let visible = visible.map(|is| ("progress-visible".to_owned(), Value::from(is).try_to_owned().unwrap()));
        let progress = progress.map(|n| ("progress".to_owned(), Value::from(n).try_to_owned().unwrap()));
        visible.into_iter().chain(progress).collect()
    }

    /// Whether an update of an app has to be looked at.
    fn is_due(all: &mut Launchers, owner: &str, n: usize, visible: Option<bool>, progress: Option<f64>) -> bool {
        let look = all.hear(owner, &format!("application://app{n}.desktop"), &fields(visible, progress));
        look == Some(Look::Due((owner.into(), format!("app{n}"))))
    }

    #[test]
    fn updates_that_nobody_looks_at_are_one_and_an_end_between_them_stays() {
        let mut all = Launchers::default();
        let key = (":1.1".to_owned(), "app1".to_owned());
        let hear = |all: &mut Launchers, visible, progress| is_due(all, ":1.1", 1, visible, progress);
        assert!(hear(&mut all, Some(true), Some(0.1)));
        assert!(!hear(&mut all, None, Some(0.5)), "it waits already");
        let [None, Some(Change::Set(item))] = all.take(&key) else { panic!("it was not hidden") };
        assert_eq!(item.progress, Progress::Fraction(0.5));
        assert!(hear(&mut all, Some(false), None));
        assert!(!hear(&mut all, Some(true), None));
        let [Some(Change::Close(_)), Some(Change::Set(item))] = all.take(&key) else { panic!("it ended between") };
        assert_eq!(item.progress, Progress::Unknown);
        assert!(hear(&mut all, Some(false), None));
        assert!(matches!(all.take(&key), [Some(Change::Close(_)), None]));
        assert!(all.0.is_empty());
    }

    #[test]
    fn what_nobody_has_seen_leaves_nothing_when_it_is_hidden() {
        let mut all = Launchers::default();
        assert!(is_due(&mut all, ":1.1", 1, Some(true), None));
        let hides = all.hear(":1.1", "application://app1.desktop", &fields(Some(false), None));
        assert_eq!(hides, Some(Look::Over((":1.1".into(), "app1".into()))));
        assert!(all.0.is_empty());
    }

    #[test]
    fn one_sender_leaves_room_for_others() {
        let mut all = Launchers::default();
        assert_eq!((0..1000).filter(|n| is_due(&mut all, ":1.1", *n, Some(true), None)).count(), PER_SENDER);
        for n in 2..1000 {
            assert!(is_due(&mut all, &format!(":1.{n}"), 0, Some(true), None));
        }
    }

    #[test]
    fn ends_and_quiet_values_take_no_place_of_what_is_seen() {
        let mut all = Launchers::default();
        for n in 0..PER_SENDER {
            assert!(is_due(&mut all, ":1.1", n, Some(true), None));
            all.take(&(":1.1".into(), format!("app{n}")));
            assert!(is_due(&mut all, ":1.1", n, Some(false), None));
        }
        for n in 100..1000 {
            assert!(!is_due(&mut all, ":1.1", n, None, Some(0.5)));
        }
        for n in 1000..1000 + PER_SENDER {
            assert!(is_due(&mut all, ":1.1", n, Some(true), None), "the last {n} is not shown");
        }
        assert!(is_due(&mut all, ":1.2", 1, Some(true), None));
        assert_eq!(all.0[":1.1"].len(), 3 * PER_SENDER);
        for n in 0..PER_SENDER {
            assert!(matches!(all.take(&(":1.1".into(), format!("app{n}"))), [Some(Change::Close(_)), None]));
        }
    }

    #[test]
    fn who_leaves_keeps_only_what_has_to_be_told() {
        let mut all = Launchers::default();
        is_due(&mut all, ":1.1", 1, None, Some(0.5));
        assert!(!all.leaves(":1.1") && all.0.is_empty());
        is_due(&mut all, ":1.1", 1, Some(true), None);
        assert!(all.leaves(":1.1") && all.is_unseen(":1.1"));
        all.take(&(":1.1".into(), "app1".into()));
        assert!(all.leaves(":1.1") && !all.is_unseen(":1.1"));
    }

    #[test]
    fn values_of_apps_that_were_hidden_have_a_limit() {
        let mut all = Launchers::default();
        for n in 0..1000 {
            let key = (":1.1".to_owned(), format!("app{n}"));
            assert!(is_due(&mut all, ":1.1", n, Some(true), Some(0.1)));
            all.take(&key);
            assert!(is_due(&mut all, ":1.1", n, Some(false), None));
            assert!(!is_due(&mut all, ":1.1", n, None, Some(0.2)));
            assert!(matches!(all.take(&key), [Some(Change::Close(_)), None]), "the row goes, whatever else is kept");
        }
        assert_eq!(all.0[":1.1"].len(), PER_SENDER);
        // Another program has room of its own.
        assert!(!is_due(&mut all, ":1.2", 0, None, Some(0.5)));
        assert_eq!(all.0[":1.2"].len(), 1);
    }
}
