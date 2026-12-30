//! The notices that are kept, by the app that sent them.

use std::{collections::HashSet, rc::Rc, sync::Arc};

use dwerg_services::notices::{Id, Notice};
use dwerg_ui::gpui::{RenderImage, SharedString};

/// How many of an app are kept.
const MOST: usize = 10;
/// Of how many apps. An app can call itself anything.
const APPS: usize = 50;

/// A notice with what the shell needs beside it. One that takes the place of another has its number.
#[derive(Clone)]
pub struct Kept {
    /// Counts up, for what has to be known by a short name.
    pub number: u64,
    /// What it says.
    pub notice: Rc<Notice>,
    /// Its picture, once that is read.
    pub picture: Option<Arc<RenderImage>>,
}

impl PartialEq for Kept {
    fn eq(&self, other: &Self) -> bool {
        let is_same = |a: &Arc<RenderImage>, b: &Arc<RenderImage>| Arc::ptr_eq(a, b);
        self.number == other.number
            && Rc::ptr_eq(&self.notice, &other.notice)
            && match (&self.picture, &other.picture) {
                (Some(ours), Some(theirs)) => is_same(ours, theirs),
                (ours, theirs) => ours.is_none() && theirs.is_none(),
            }
    }
}

impl Kept {
    /// What it is grouped by: the app's desktop file, or what the app calls itself.
    pub fn group(&self) -> SharedString {
        self.notice.app.as_ref().filter(|app| !app.is_empty()).unwrap_or(&self.notice.app_name).clone().into()
    }
}

/// Those of an app, the newest first.
#[derive(Clone, PartialEq)]
pub struct Group {
    /// What [`Kept::group`] says of each.
    pub name: SharedString,
    /// Never none.
    pub all: Vec<Kept>,
}

/// All of them, the app that sent the newest first.
#[derive(Default)]
pub struct Store {
    groups: Vec<Group>,
    unread: HashSet<u64>,
}

impl Store {
    /// The groups in their order.
    pub fn groups(&self) -> &[Group] {
        &self.groups
    }

    fn all(&self) -> impl Iterator<Item = &Kept> {
        self.groups.iter().flat_map(|group| &group.all)
    }

    /// The one of this number.
    pub fn get(&self, number: u64) -> Option<&Kept> {
        self.all().find(|kept| kept.number == number)
    }

    /// The number of the one that is called this.
    pub fn number_of(&self, id: &Id) -> Option<u64> {
        self.all().find(|kept| kept.notice.id == *id).map(|kept| kept.number)
    }

    /// Keeps one as the newest, in place of the one with its number. Returns those that there are too many of then.
    pub fn put(&mut self, kept: Kept) -> Vec<Kept> {
        self.take(kept.number);
        self.unread.insert(kept.number);
        let name = kept.group();
        let at = self.groups.iter().position(|group| group.name == name);
        let mut group = at.map_or_else(|| Group { name, all: Vec::new() }, |at| self.groups.remove(at));
        group.all.insert(0, kept);
        let mut over = group.all.split_off(group.all.len().min(MOST));
        self.groups.insert(0, group);
        over.extend(self.groups.drain(APPS.min(self.groups.len())..).flat_map(|group| group.all));
        for gone in &over {
            self.unread.remove(&gone.number);
        }
        over
    }

    /// Has another one in the place of the one with its number, if that is there, and is no news.
    pub fn change(&mut self, kept: &Kept) {
        let mut all = self.groups.iter_mut().flat_map(|group| &mut group.all);
        if let Some(own) = all.find(|own| own.number == kept.number) {
            own.clone_from(kept);
        }
    }

    /// Takes one out.
    pub fn take(&mut self, number: u64) -> Option<Kept> {
        let (group, at) = self
            .groups
            .iter()
            .enumerate()
            .find_map(|(group, of)| Some((group, of.all.iter().position(|kept| kept.number == number)?)))?;
        let kept = self.groups[group].all.remove(at);
        if self.groups[group].all.is_empty() {
            self.groups.remove(group);
        }
        self.unread.remove(&number);
        Some(kept)
    }

    /// Takes out all of them.
    pub fn clear(&mut self) -> Vec<Kept> {
        self.unread.clear();
        std::mem::take(&mut self.groups).into_iter().flat_map(|group| group.all).collect()
    }

    /// The user has seen this one, or all of them.
    pub fn read(&mut self, number: Option<u64>) {
        match number {
            Some(number) => drop(self.unread.remove(&number)),
            None => self.unread.clear(),
        }
    }

    /// Whether there is one that the user has not seen.
    pub fn has_unread(&self) -> bool {
        !self.unread.is_empty()
    }
}

#[cfg(test)]
pub(super) mod tests {
    use dwerg_services::notices::Urgency;

    use super::*;

    /// One of an app, with a number that is its name too.
    pub fn kept(number: u64, app: &str, urgency: Urgency) -> Kept {
        let notice = Notice {
            id: Id::Number(number as u32),
            turn: 0,
            app: None,
            app_name: app.into(),
            app_icon: None,
            title: "".into(),
            body: "".into(),
            picture: None,
            buttons: Vec::new(),
            opens: None,
            urgency,
            is_call: false,
            is_passing: false,
            stays: false,
            progress: None,
            chime: None,
            at: dwerg_services::clock::now(),
        };
        Kept { number, notice: notice.into(), picture: None }
    }

    fn put(store: &mut Store, number: u64, app: &str) -> Vec<u64> {
        store.put(kept(number, app, Urgency::Normal)).iter().map(|kept| kept.number).collect()
    }

    fn shown(store: &Store) -> Vec<(String, Vec<u64>)> {
        let numbers = |group: &Group| group.all.iter().map(|kept| kept.number).collect();
        store.groups().iter().map(|group| (group.name.to_string(), numbers(group))).collect()
    }

    #[test]
    fn the_newest_is_first_and_so_is_its_app() {
        let mut store = Store::default();
        for (number, app) in [(1, "Mail"), (2, "Files"), (3, "Mail")] {
            put(&mut store, number, app);
        }
        assert_eq!(shown(&store), [("Mail".into(), vec![3, 1]), ("Files".into(), vec![2])]);
        // Another one of the same number is news.
        put(&mut store, 1, "Mail");
        put(&mut store, 2, "Files");
        assert_eq!(shown(&store), [("Files".into(), vec![2]), ("Mail".into(), vec![1, 3])]);
        assert_eq!(store.number_of(&Id::Number(3)), Some(3));
        assert!(store.take(2).is_some() && store.take(2).is_none());
        assert_eq!(shown(&store), [("Mail".into(), vec![1, 3])]);
        assert_eq!(store.clear().len(), 2);
        assert!(store.groups().is_empty());
    }

    #[test]
    fn an_app_keeps_its_last_ten() {
        let mut store = Store::default();
        put(&mut store, 100, "Files");
        assert!((0..10).all(|number| put(&mut store, number, "Mail").is_empty()));
        assert_eq!(put(&mut store, 10, "Mail"), [0]);
        assert!(put(&mut store, 10, "Mail").is_empty());
        assert_eq!(shown(&store)[0].1.len(), 10);
        assert_eq!(shown(&store)[1].1, [100]);
    }

    #[test]
    fn a_sender_with_many_names_does_not_fill_the_list_without_an_end() {
        let mut store = Store::default();
        let over: Vec<_> = (0..60).flat_map(|number| put(&mut store, number, &format!("App {number}"))).collect();
        assert_eq!((store.groups().len(), over), (APPS, (0..10).collect()));
    }

    #[test]
    fn there_is_news_until_all_of_it_was_seen_or_is_gone() {
        let mut store = Store::default();
        for number in 0..3 {
            put(&mut store, number, "Mail");
        }
        store.read(Some(0));
        store.take(1);
        assert!(store.has_unread());
        store.read(Some(2));
        assert!(!store.has_unread());
        put(&mut store, 0, "Mail");
        assert!(store.has_unread());
        store.read(None);
        assert!(!store.has_unread());
        // One that was pushed out is no news any more.
        put(&mut store, 5, "Mail");
        (10..20).for_each(|number| drop(put(&mut store, number, "Mail")));
        (10..20).for_each(|number| store.read(Some(number)));
        assert!(!store.has_unread());
    }
}
