//! What installs and removes. There are two: FormalSpec, which writes it into the spec of the machine first, and the package
//! managers themselves.

mod build;
pub(crate) mod direct;
pub(crate) mod formalspec;

use serde::{Deserialize, Serialize};

use crate::{Error, Job, Listing, Offer, OfferId, Reach, Record, StoreList};

/// Which engine does something.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EngineKind {
    /// It becomes a commit in the spec, which is applied and published.
    FormalSpec,
    /// The package manager or Flatpak does it, and nothing else knows.
    Direct,
}

/// What a removal does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Removal {
    /// The package manager or Flatpak removes it, as no spec is in use.
    Direct,
    /// FormalSpec takes it out of the list that the store writes.
    FormalSpec,
    /// Nothing: this file of the spec declares it, and it has to go from there.
    Declared(String),
    /// Nothing: a spec is in use and does not have it, as it was installed by hand.
    Unmanaged,
}

/// Where a spec has the entries of the store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    /// Whose list it is.
    pub reach: Reach,
    /// Whether the file is there.
    pub exists: bool,
}

/// What an installation does: for whom the app is there afterwards, and what is written down.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    /// For whom it is installed. With FormalSpec that is everybody, whatever installation the offer is from and whosever
    /// list it is written to.
    pub reach: Reach,
    /// Where FormalSpec writes it. Nothing is written without a spec.
    pub entry: Option<SpecEntry>,
}

/// A place in the spec for an app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpecEntry {
    /// The file, from the folder of the spec on: `apps.star`.
    pub file: String,
    /// Whose list in it: [`StoreList::Machine`] or [`StoreList::User`], never [`StoreList::Automatic`].
    pub list: StoreList,
    /// What the file calls that list: `desk`, `desk/ana`.
    pub key: String,
}

/// The engine of a machine whose spec can not be used. It says so, and never leaves the work to another.
pub(crate) struct Unavailable(pub Error);

impl Engine for Unavailable {
    fn kind(&self) -> EngineKind {
        EngineKind::FormalSpec
    }

    fn refusal(&self, _: &OfferId) -> Option<Error> {
        Some(self.0.clone())
    }

    fn removal(&self, _: &Offer) -> Result<Removal, Error> {
        Err(self.0.clone())
    }

    fn place(&self, _: Option<&str>) -> Result<Place, Error> {
        Err(self.0.clone())
    }

    fn init(&self, _: &str) -> Result<(), Error> {
        Err(self.0.clone())
    }

    fn install(&self, _: &Job, _: &Offer) -> Result<(), Error> {
        Err(self.0.clone())
    }

    fn remove(&self, _: &Job, _: &Offer) -> Result<(), Error> {
        Err(self.0.clone())
    }

    fn undo(&self, _: &Job, _: &Offer, _: &Record) -> Result<(), Error> {
        Err(self.0.clone())
    }

    fn update(&self, _: &Job, _: &[Offer]) -> Result<(), Error> {
        Err(self.0.clone())
    }
}

/// Something that installs and removes. All of it is called on a thread that may wait.
pub trait Engine: Send + Sync {
    /// Which one it is.
    fn kind(&self) -> EngineKind {
        EngineKind::Direct
    }

    /// Where it writes down what it installs.
    fn list(&self) -> Option<String> {
        None
    }

    /// Whether it tells its job of each change that it makes, or that it begins one at all. What was asked of one that does
    /// not counts as made by it.
    fn tells_what_it_changes(&self) -> bool {
        false
    }

    /// Whether something that it began earlier still changes the machine, though nobody follows it any more.
    fn is_at_work(&self) -> bool {
        false
    }

    /// Whether it can be used at all. It is asked with each new catalog, so one that has to look keeps what it found.
    fn ready(&self) -> Result<(), Error> {
        Ok(())
    }

    /// Why it can not install or update this, if it can not.
    fn refusal(&self, _offer: &OfferId) -> Option<Error> {
        None
    }

    /// What an installation of this does, or why there can be none.
    fn scope(&self, offer: &OfferId) -> Result<Scope, Error> {
        self.refusal(offer).map_or(Ok(Scope { reach: offer.source.reach(), entry: None }), Err)
    }

    /// Which of these installed apps it can not update, and why.
    fn update_refusals(&self, offers: &[OfferId]) -> Vec<(OfferId, Error)> {
        offers.iter().filter_map(|offer| Some((offer.clone(), self.refusal(offer)?))).collect()
    }

    /// What a removal does.
    fn removal(&self, _offer: &Offer) -> Result<Removal, Error> {
        Ok(Removal::Direct)
    }

    /// Where an entry goes that is written into a file of the spec, or into the one that is chosen.
    fn place(&self, _file: Option<&str>) -> Result<Place, Error> {
        Err(Error::Unsupported("no spec is in use".into()))
    }

    /// Makes a file of the spec for the entries, and the module that reads it.
    fn init(&self, _file: &str) -> Result<(), Error> {
        Err(Error::Unsupported("no spec is in use".into()))
    }

    /// Asks it what it can install for some words, the best first. One with no search of its own has nothing to add.
    fn find(&self, _query: &str) -> Result<Vec<Listing>, Error> {
        Ok(Vec::new())
    }

    /// Installs an app.
    fn install(&self, job: &Job, offer: &Offer) -> Result<(), Error>;

    /// Removes an app.
    fn remove(&self, job: &Job, offer: &Offer) -> Result<(), Error>;

    /// Restores what was there before a transaction. Everything that it changed is still as it left it.
    fn undo(&self, job: &Job, offer: &Offer, _record: &Record) -> Result<(), Error> {
        if offer.installed.is_some() { self.remove(job, offer) } else { self.install(job, offer) }
    }

    /// Updates these. Of the packages of a distribution all are updated if one is.
    fn update(&self, job: &Job, offers: &[Offer]) -> Result<(), Error>;
}
