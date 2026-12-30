//! The app store without its windows: what software there is, what of it is on the machine, and what installs, removes and
//! updates it. It has no repository of its own and never will. Must never know how any of it is shown.
//!
//! [`Store`] is what an app talks to. It asks every [`Source`] the machine has (the repositories of its distribution, its
//! Flatpak remotes, the AUR) and makes one [`Catalog`] of them, in which an [`App`] that several sources have is there once,
//! with an [`Offer`] for each. A change is a [`Transaction`], which tells [`Event`]s until it has ended. One of two
//! [`Engine`]s does it: FormalSpec where the machine has a spec, and the package managers themselves.
//!
//! [`fake::store`] is one with made-up software that changes nothing. The facts that the sources rely on are in
//! `docs/research/store.md`.
#![warn(missing_docs)]

mod app;
mod appstream;
mod archive;
mod catalog;
mod engine;
mod environment;
mod error;
pub mod fake;
pub mod helper;
mod history;
mod program;
mod source;
mod sources;
mod store;
mod transaction;
mod web;

pub use app::{
    App, AppId, AurFacts, Block, Icon, Image, Installed, Kind, Link, Offer, OfferId, Reach, Release, RemoteId,
    Screenshot, SourceId, SourceInfo,
};
pub use catalog::Catalog;
/// What the user chose for the store: the section `store` of the settings.
pub use dwerg_settings::{Store as Preferences, StoreEngine, StoreList};
pub use engine::{Engine, EngineKind, Place, Removal, Scope, SpecEntry};
pub use environment::{Environment, HELPER};
pub use error::Error;
pub use history::{Change, Record};
pub use source::{Inventory, Listing, OnMachine, Source};
pub use store::{Store, Update, updates};
pub use transaction::{
    BuildScript, BuiltItem, BuiltPackage, Event, Job, NotText, Outcome, Phase, Progress, Question, QuestionId,
    Transaction,
};
