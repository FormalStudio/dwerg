//! What the store has changed, with how everything was before and after. An undo restores exactly that or is refused.

use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::SystemTime,
};

use serde::{Deserialize, Serialize};

use crate::{EngineKind, Error, Installed, OfferId, OnMachine, SourceId, environment};

/// How many are kept.
const KEPT: usize = 200;

/// Something that a transaction changed: what was asked for, or what came or went with it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    /// What.
    pub id: OfferId,
    /// How it was, if it was there.
    pub before: Option<Installed>,
    /// How it is since, if it is there.
    pub after: Option<Installed>,
}

/// A transaction that changed something.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// What it was asked to change.
    pub offers: Vec<OfferId>,
    /// Which engine did it.
    pub engine: EngineKind,
    /// The file and the list of the spec, for FormalSpec.
    pub list: Option<String>,
    /// The commit in the spec that it became, for FormalSpec.
    pub commit: Option<String>,
    /// When it began, in seconds since 1970.
    pub began: u64,
    /// Everything that it changed.
    pub changes: Vec<Change>,
    /// Whether it went to its end.
    pub is_whole: bool,
    /// Whether it was taken back.
    pub is_undone: bool,
    /// How the machine was, while it is not known that the transaction has ended.
    before: Option<Vec<(OfferId, Installed)>>,
}

impl Record {
    /// The packages and Flatpaks that were not there before.
    pub fn came(&self) -> impl Iterator<Item = &OfferId> {
        self.changes.iter().filter(|it| it.before.is_none()).map(|it| &it.id)
    }

    /// Those that are there no more, as they were.
    pub fn went(&self) -> impl Iterator<Item = (&OfferId, &Installed)> {
        self.changes.iter().filter(|it| it.after.is_none()).filter_map(|it| Some((&it.id, it.before.as_ref()?)))
    }
}

/// All records, in a file that every store of the user shares. The made-up store has them in its memory.
#[derive(Default)]
pub struct History {
    file: Option<PathBuf>,
    records: Mutex<Vec<Record>>,
}

type Machine = BTreeMap<OfferId, Installed>;

/// The machine, without that a package of the AUR is one of the distribution's package manager as well.
fn machine(on: &[OnMachine]) -> Machine {
    let mut machine: Machine = on.iter().map(|on| (on.id.clone(), state(&on.installed))).collect();
    for on in on.iter().filter(|on| on.id.source == SourceId::Aur) {
        machine.remove(&OfferId { source: SourceId::Distro, ..on.id.clone() });
    }
    machine
}

/// That there is something newer is nothing that a transaction changed.
fn state(installed: &Installed) -> Installed {
    Installed { update: false, ..installed.clone() }
}

fn changes(before: &Machine, after: &Machine) -> Vec<Change> {
    let ids = before.keys().chain(after.keys().filter(|id| !before.contains_key(id)));
    let all = ids.map(|id| Change { id: id.clone(), before: before.get(id).cloned(), after: after.get(id).cloned() });
    all.filter(|change| change.before != change.after).collect()
}

impl History {
    /// The one in a file.
    pub fn new(file: Option<PathBuf>) -> Arc<Self> {
        Arc::new(Self { file, records: Mutex::default() })
    }

    /// What is written there now.
    fn read(&self) -> Result<MutexGuard<'_, Vec<Record>>, Error> {
        let mut records = self.records.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(file) = &self.file {
            *records = match std::fs::read(file) {
                // Nothing is undone without a record, and nothing else needs one.
                Ok(text) => serde_json::from_slice(&text).unwrap_or_else(|error| {
                    tracing::warn!("{}: {error}", file.display());
                    let _ = std::fs::rename(file, file.with_extension("broken"));
                    Vec::new()
                }),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
                Err(error) => return Err(Error::failed("dwerg-store", error)),
            };
        }
        Ok(records)
    }

    fn write(&self, records: &mut Vec<Record>) -> Result<(), Error> {
        let old = records.len().saturating_sub(KEPT);
        records.drain(..old);
        let Some(file) = &self.file else { return Ok(()) };
        let text = serde_json::to_vec(&records).map_err(|error| Error::failed("dwerg-store", error))?;
        environment::write(file, &text).map_err(|error| Error::failed("dwerg-store", error))
    }

    /// Settles what a process left behind that died in the middle, from how the machine is now. Only for who has the turn.
    pub(crate) fn recover(&self, on: &[OnMachine]) -> Result<(), Error> {
        let now = machine(on);
        let mut records = self.read()?;
        if records.iter().all(|record| record.before.is_none()) {
            return Ok(());
        }
        for record in records.iter_mut() {
            if let Some(before) = record.before.take() {
                record.changes = changes(&before.into_iter().collect(), &now);
            }
        }
        records.retain(|record| !record.changes.is_empty());
        self.write(&mut records)
    }

    /// Writes down that a transaction begins, and how the machine is.
    pub(crate) fn begin(
        &self,
        offers: Vec<OfferId>,
        engine: EngineKind,
        list: Option<String>,
        on: &[OnMachine],
    ) -> Result<(), Error> {
        let began = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |since| since.as_secs());
        let before = Some(machine(on).into_iter().collect());
        let record = Record {
            offers,
            engine,
            list,
            commit: None,
            began,
            changes: Vec::new(),
            is_whole: false,
            is_undone: false,
            before,
        };
        let mut records = self.read()?;
        records.push(record);
        self.write(&mut records)
    }

    /// Writes down what the one that began last has changed until now, and returns it. `is_ours` says of what is different
    /// whether that transaction did it. `ended` says, once it has ended, whether it went to its end, whether it wrote to
    /// the spec, and with which commit.
    pub(crate) fn settle(
        &self,
        on: &[OnMachine],
        is_ours: &dyn Fn(&Change) -> bool,
        ended: Option<(bool, bool, Option<String>)>,
    ) -> Result<Vec<Change>, Error> {
        let now = machine(on);
        let mut records = self.read()?;
        let Some(record) = records.last_mut().filter(|record| record.before.is_some()) else { return Ok(Vec::new()) };
        let before = record.before.clone().unwrap_or_default().into_iter().collect();
        record.changes = changes(&before, &now);
        record.changes.retain(is_ours);
        let made = record.changes.clone();
        if let Some((is_whole, is_written, commit)) = ended {
            record.commit = commit;
            record.before = None;
            record.is_whole = is_whole;
            // One that FormalSpec only wrote down has changed nothing here yet, and can be taken back.
            if made.is_empty() && !(is_whole && is_written) {
                records.pop();
            }
        }
        self.write(&mut records)?;
        Ok(made)
    }

    /// The last transaction that was about this, if what it did can be taken back: everything that it changed is still as it
    /// left it, and the same engine writes to the same list.
    pub(crate) fn last(
        &self,
        offer: &OfferId,
        engine: EngineKind,
        list: Option<&str>,
        on: &[OnMachine],
    ) -> Result<Record, Error> {
        let refuse = |why: &str| Err(Error::Unsupported(format!("{} can not be undone: {why}", offer.name())));
        let records = self.read()?;
        let is_about =
            |record: &&Record| record.offers.contains(offer) || record.changes.iter().any(|change| change.id == *offer);
        let Some(record) = records.iter().rev().filter(|it| !it.is_undone).find(is_about) else {
            return refuse("nothing is written down of a change to it");
        };
        if !record.is_whole {
            return refuse("the last change to it stopped half way, or a part of it can be somebody else's work");
        }
        if record.engine != engine {
            return refuse("something else installs apps now than when it was changed");
        }
        if record.list.as_deref() != list {
            return refuse("apps go in another list of the spec now");
        }
        if record.changes.iter().any(|it| it.before.is_some() && it.after.is_some()) {
            return refuse("it replaced versions that are not there any more");
        }
        let now = machine(on);
        if let Some(change) = record.changes.iter().find(|change| now.get(&change.id) != change.after.as_ref()) {
            return refuse(&format!("{} was changed since", change.id.name()));
        }
        Ok(record.clone())
    }

    /// Writes down that one was taken back.
    pub(crate) fn undone(&self, undone: &Record) -> Result<(), Error> {
        let mut records = self.read()?;
        let same = |record: &&mut Record| record.began == undone.began && record.offers == undone.offers;
        if let Some(record) = records.iter_mut().find(same) {
            record.is_undone = true;
        }
        self.write(&mut records)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

    use super::*;
    use crate::Kind;

    fn id(name: &str) -> OfferId {
        OfferId { source: SourceId::Distro, reference: name.into() }
    }

    fn on(all: &[(&str, &str)]) -> Vec<OnMachine> {
        let one = |(name, version): &(&str, &str)| OnMachine {
            id: id(name),
            installed: Installed { version: Some((*version).into()), ..Installed::default() },
            newer: None,
            name: (*name).into(),
            summary: String::new(),
            kind: Kind::Package,
        };
        all.iter().map(one).collect()
    }

    const DIRECT: EngineKind = EngineKind::Direct;

    fn after(
        before: &[(&str, &str)],
        after: &[(&str, &str)],
        ended: Option<bool>,
    ) -> (tempfile::TempDir, Arc<History>) {
        let dir = tempfile::tempdir().unwrap();
        let history = History::new(Some(dir.path().join("history.json")));
        history.begin(vec![id("app")], DIRECT, None, &on(before)).unwrap();
        history.settle(&on(after), &|_| true, ended.map(|is_whole| (is_whole, false, None))).unwrap();
        (dir, history)
    }

    #[test]
    fn a_change_is_known_with_all_that_came_with_it() {
        let there = [("app", "1"), ("lib", "2"), ("old", "1")];
        let (_dir, history) = after(&[("old", "1")], &there, Some(true));
        let record = history.last(&id("app"), DIRECT, None, &on(&there)).unwrap();
        assert_eq!(record.came().map(|id| id.name()).collect::<Vec<_>>(), ["app", "lib"]);
        history.undone(&record).unwrap();
        assert!(history.last(&id("app"), DIRECT, None, &on(&there)).is_err(), "once is enough");
    }

    #[test]
    fn what_can_not_be_restored_is_refused() {
        let there = [("app", "1"), ("lib", "2")];
        let (_dir, history) = after(&[], &there, Some(true));
        let refused = |engine, list, now: &[(&str, &str)]| history.last(&id("app"), engine, list, &on(now)).is_err();
        assert!(!refused(DIRECT, None, &there));
        assert!(refused(EngineKind::FormalSpec, None, &there));
        assert!(refused(DIRECT, Some("apps.star machine"), &there));
        assert!(refused(DIRECT, None, &[("app", "1.1"), ("lib", "2")]), "it was updated since");
        assert!(refused(DIRECT, None, &[("app", "1")]), "the other one was removed since");
        assert!(history.last(&id("other"), DIRECT, None, &on(&there)).is_err());
        let (_dir, updated) = after(&[("app", "1")], &[("app", "2")], Some(true));
        assert!(updated.last(&id("app"), DIRECT, None, &on(&[("app", "2")])).is_err());
        let (_dir, half) = after(&[], &there, Some(false));
        assert!(half.last(&id("app"), DIRECT, None, &on(&there)).is_err());
    }

    #[test]
    fn what_a_dead_process_did_is_found_out() {
        let (dir, history) = after(&[], &[], None);
        drop(history);
        let next = History::new(Some(dir.path().join("history.json")));
        next.recover(&on(&[("lib", "1")])).unwrap();
        let records = next.read().unwrap();
        assert_eq!((records.len(), records[0].is_whole, records[0].changes.len()), (1, false, 1));
    }
}
