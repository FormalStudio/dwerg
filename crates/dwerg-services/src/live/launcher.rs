//! Launcher updates are deltas. A progress-only update must keep the previous visibility.
use super::{Activity, Change, Progress, Source, hints::Fields};
use crate::notices::get;
use std::collections::HashMap;

const MAX: usize = 64;
/// Any program can name any app, so none may take the places of all others.
const PER_SENDER: usize = 8;

/// A connection and the app that it speaks for.
pub(crate) type Key = (String, String);

#[derive(Default)]
struct Launcher {
    shown: bool,
    last: Option<f64>,
    /// It was hidden since the last look, and what comes after that is a new one.
    closed: bool,
    set: bool,
}

/// What launchers say now, whether anybody has looked at it or not.
#[derive(Default)]
pub(crate) struct Launchers(HashMap<Key, Launcher>);

impl Launchers {
    pub fn left(&mut self, owner: &str) {
        self.0.retain(|(sender, _), _| sender != owner);
    }

    pub fn owners(&self) -> impl Iterator<Item = &String> {
        self.0.keys().map(|(owner, _)| owner)
    }

    /// An app that the sender is not.
    pub fn refuse(&mut self, key: &Key) {
        self.0.remove(key);
    }

    /// Adds an update to what is there. The key is for whoever is to look at it, once until they do.
    pub fn hear(&mut self, owner: &str, uri: &str, properties: &Fields) -> Option<Key> {
        let id = uri.strip_prefix("application://")?.strip_suffix(".desktop")?;
        if id.is_empty() || id.len() > 255 || id.contains('/') {
            return None;
        }
        let key = (owner.to_owned(), id.to_owned());
        let visible = get::<bool>(properties, "progress-visible");
        let value = get::<f64>(properties, "progress").filter(|p| p.is_finite());
        if visible == Some(false) {
            let launcher = self.0.get_mut(&key)?;
            let waits = launcher.closed || launcher.set;
            *launcher = Launcher { closed: true, ..Launcher::default() };
            return (!waits).then_some(key);
        }
        if visible.is_none() && value.is_none() {
            return None;
        }
        if !self.0.contains_key(&key)
            && (self.0.len() >= MAX || self.owners().filter(|who| *who == owner).count() >= PER_SENDER)
        {
            return None;
        }
        let launcher = self.0.entry(key.clone()).or_default();
        let waits = launcher.closed || launcher.set;
        launcher.shown = visible.unwrap_or(launcher.shown);
        launcher.last = value.or(launcher.last);
        launcher.set |= launcher.shown;
        (launcher.set && !waits).then_some(key)
    }

    /// What has become of one since the last look: its end, and then what it is now.
    pub fn take(&mut self, key: &Key) -> [Option<Change>; 2] {
        let Some(launcher) = self.0.get_mut(key) else { return [None, None] };
        let source = Source::Launcher(key.0.clone(), key.1.clone());
        let (closed, set) = (std::mem::take(&mut launcher.closed), std::mem::take(&mut launcher.set));
        let last = launcher.last;
        if !launcher.shown && last.is_none() {
            self.0.remove(key);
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

    #[test]
    fn updates_that_nobody_looks_at_are_one_and_an_end_between_them_stays() {
        let mut all = Launchers::default();
        let uri = "application://files.desktop";
        let key = all.hear(":1.1", uri, &fields(Some(true), Some(0.1))).unwrap();
        assert!(all.hear(":1.1", uri, &fields(None, Some(0.5))).is_none(), "it waits already");
        let [None, Some(Change::Set(item))] = all.take(&key) else { panic!("it was not hidden") };
        assert_eq!(item.progress, Progress::Fraction(0.5));
        assert!(all.hear(":1.1", uri, &fields(Some(false), None)).is_some());
        assert!(all.hear(":1.1", uri, &fields(Some(true), None)).is_none());
        let [Some(Change::Close(_)), Some(Change::Set(item))] = all.take(&key) else { panic!("it ended between") };
        assert_eq!(item.progress, Progress::Unknown);
        assert!(all.hear(":1.1", uri, &fields(Some(false), None)).is_some());
        assert!(matches!(all.take(&key), [Some(Change::Close(_)), None]));
        assert!(all.0.is_empty());
    }

    #[test]
    fn one_sender_leaves_room_for_others() {
        let mut all = Launchers::default();
        let hear = |all: &mut Launchers, owner: &str, n: usize| {
            all.hear(owner, &format!("application://app{n}.desktop"), &fields(Some(true), None)).is_some()
        };
        assert_eq!((0..1000).filter(|n| hear(&mut all, ":1.1", *n)).count(), PER_SENDER);
        assert!(hear(&mut all, ":1.2", 0));
        let more = (3..1000).filter(|n| hear(&mut all, &format!(":1.{n}"), 0)).count();
        assert_eq!((more, all.0.len()), (MAX - PER_SENDER - 1, MAX));
    }
}
