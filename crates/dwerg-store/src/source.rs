//! What a source of software has to be able to do. The distribution's is one for each package manager.

use crate::{App, Error, Installed, Kind, OfferId, SourceId, SourceInfo};

/// An app as one source tells of it, before it is one entry with those of the others.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing {
    /// It, with exactly one offer.
    pub app: App,
    /// Other ids that it goes by.
    pub aliases: Vec<String>,
}

/// Something that is on the machine, listed by a source or not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OnMachine {
    /// Which.
    pub id: OfferId,
    /// The rest, among it whether there is a newer one.
    pub installed: Installed,
    /// The version that an update brings, where that is not the one that the source listed.
    pub newer: Option<String>,
    /// What to call it if no source lists it.
    pub name: String,
    /// What to say of it then.
    pub summary: String,
    /// What it is then.
    pub kind: Kind,
}

/// What a source found on the machine.
#[derive(Clone, Debug, Default)]
pub struct Inventory {
    /// All of it.
    pub on: Vec<OnMachine>,
    /// What went wrong beside it: whether there is something newer, or what the apps run in. What is installed is right all
    /// the same.
    pub doubts: Vec<Error>,
    /// What could not be read and is not in it, though the rest could. Of that everything stays as it was known last.
    pub keeps: Option<fn(&OnMachine) -> bool>,
}

/// A source of software. All of it is called on a thread that may wait.
pub trait Source: Send + Sync {
    /// What it is to the user. A Flatpak installation has a source for each remote.
    fn info(&self) -> Vec<SourceInfo>;

    /// Everything that it lists, from what is on the disk.
    fn list(&self) -> Result<Vec<Listing>, Error>;

    /// What went wrong with a part of what was listed last, while the rest of it is there.
    fn troubles(&self) -> Vec<Error> {
        Vec::new()
    }

    /// Whether something from there belongs to this source, also when what it is made of can not be read.
    fn has(&self, id: &SourceId) -> bool {
        self.info().iter().any(|info| info.id == *id)
    }

    /// What is on the machine from it. An error is only that this is not known.
    fn installed(&self) -> Result<Vec<OnMachine>, Error>;

    /// The same, with what went wrong beside it.
    fn inventory(&self) -> Result<Inventory, Error> {
        self.installed().map(|on| Inventory { on, ..Inventory::default() })
    }

    /// Fetches what it lists anew, and what is newer than the machine.
    fn refresh(&self) -> Result<(), Error> {
        Ok(())
    }

    /// Asks a source that has too much to list. The others are searched in what they listed.
    fn find(&self, _query: &str) -> Result<Vec<Listing>, Error> {
        Ok(Vec::new())
    }
}

impl<T: Source + ?Sized> Source for std::sync::Arc<T> {
    fn info(&self) -> Vec<SourceInfo> {
        (**self).info()
    }

    fn list(&self) -> Result<Vec<Listing>, Error> {
        (**self).list()
    }

    fn troubles(&self) -> Vec<Error> {
        (**self).troubles()
    }

    fn has(&self, id: &SourceId) -> bool {
        (**self).has(id)
    }

    fn installed(&self) -> Result<Vec<OnMachine>, Error> {
        (**self).installed()
    }

    fn inventory(&self) -> Result<Inventory, Error> {
        (**self).inventory()
    }

    fn refresh(&self) -> Result<(), Error> {
        (**self).refresh()
    }

    fn find(&self, query: &str) -> Result<Vec<Listing>, Error> {
        (**self).find(query)
    }
}
