//! What the store knows of an app: what it is, and where it can be had.

use std::{fmt, path::PathBuf};

use serde::{Deserialize, Serialize};

/// What an app is called everywhere: its AppStream id without `.desktop`, or `package:` and a name for one that has none.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AppId(pub String);

impl fmt::Display for AppId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A Flatpak remote: the machine and the user can each have one of a name, with other addresses behind them.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RemoteId {
    /// What Flatpak calls it.
    pub name: String,
    /// The installation that has it.
    pub reach: Reach,
}

impl RemoteId {
    /// One of an installation.
    pub fn new(name: impl Into<String>, reach: Reach) -> Self {
        Self { name: name.into(), reach }
    }
}

/// One of the user's own installation.
impl From<&str> for RemoteId {
    fn from(name: &str) -> Self {
        Self::new(name, Reach::User)
    }
}

/// Where software comes from.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum SourceId {
    /// The repositories of the distribution, all of them together: its package manager has one package of a name.
    Distro,
    /// A Flatpak remote.
    Flatpak(RemoteId),
    /// The Arch User Repository.
    Aur,
}

impl SourceId {
    /// Whose installation it belongs to: that of a Flatpak remote, or the machine.
    pub fn reach(&self) -> Reach {
        match self {
            Self::Flatpak(remote) => remote.reach,
            Self::Distro | Self::Aur => Reach::Machine,
        }
    }
}

impl fmt::Display for SourceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Distro => f.write_str("distro"),
            Self::Flatpak(RemoteId { name, reach: Reach::User }) => write!(f, "flatpak/{name}"),
            Self::Flatpak(RemoteId { name, reach: Reach::Machine }) => write!(f, "flatpak-system/{name}"),
            Self::Aur => f.write_str("aur"),
        }
    }
}

/// One app in one source, which is what is installed and removed.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct OfferId {
    /// Where.
    pub source: SourceId,
    /// What the source calls it: a package, or the whole reference of a Flatpak, `app/org.gnome.Boxes/x86_64/stable`.
    pub reference: String,
}

impl OfferId {
    /// The part of it that says what it is: a package, or the id of a Flatpak app.
    pub fn name(&self) -> &str {
        match self.source {
            SourceId::Flatpak(_) => self.reference.split('/').nth(1).unwrap_or(&self.reference),
            SourceId::Distro | SourceId::Aur => &self.reference,
        }
    }

    /// Whether both are the same software, for whomever it is installed.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        let is_source = match (&self.source, &other.source) {
            (SourceId::Flatpak(one), SourceId::Flatpak(other)) => one.name == other.name,
            (one, other) => one == other,
        };
        is_source && self.reference == other.reference
    }
}

impl fmt::Display for OfferId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.source, self.reference)
    }
}

/// A source as the user sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceInfo {
    /// Which.
    pub id: SourceId,
    /// Its name: `Arch Linux`, `Flathub`, `AUR`. A Flatpak remote that the user and the machine both have is there twice
    /// under one name, and [`SourceId::reach`] tells them apart.
    pub name: String,
}

/// An app as one source has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    /// What to install.
    pub id: OfferId,
    /// The name of its source.
    pub source_name: String,
    /// Which of the two Flatpak installations its source belongs to, where both have one of that name and the name alone
    /// does not say which is meant. What an installation does is said by [`crate::Store::scope`].
    pub installation: Option<Reach>,
    /// The repository in that source, for a distribution that has several: `extra`.
    pub repository: Option<String>,
    /// The version that would be installed.
    pub version: Option<String>,
    /// How much is downloaded, in bytes, without what it needs besides.
    pub download_size: Option<u64>,
    /// How much room it takes, in bytes.
    pub installed_size: Option<u64>,
    /// What is on the machine from this source.
    pub installed: Option<Installed>,
    /// What only the AUR tells of a package.
    pub aur: Option<AurFacts>,
    /// Whether the source knows that those who made the app publish it there. Flathub tells.
    pub verified: bool,
}

impl Offer {
    /// Whether the source has something newer than the machine.
    pub fn has_update(&self) -> bool {
        self.installed.as_ref().is_some_and(|installed| installed.update)
    }
}

/// An app that is on the machine.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    /// Which version.
    pub version: Option<String>,
    /// Which commit, of a Flatpak. Two of them can have the same version.
    pub commit: Option<String>,
    /// Whether it is there only for something else that needs it.
    pub needed: bool,
    /// For whom.
    pub reach: Reach,
    /// Whether there is a newer one.
    pub update: bool,
}

/// For whom an app is installed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Reach {
    /// For this user.
    #[default]
    User,
    /// For everybody.
    Machine,
}

/// What tells whether a package of the AUR can be trusted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AurFacts {
    /// How many users voted for it.
    pub votes: u32,
    /// Who looks after it. Nobody does if there is none.
    pub maintainer: Option<String>,
    /// Since when it has been marked as out of date, in seconds since 1970.
    pub out_of_date: Option<i64>,
    /// When it was last changed, in seconds since 1970.
    pub modified: Option<i64>,
}

/// What sort of software an entry is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    /// An app with windows.
    Desktop,
    /// A program for the terminal.
    Console,
    /// Something that belongs to an app.
    Addon,
    /// A font, a theme, a codec or a driver.
    Other,
    /// A package that says nothing about itself besides its description. The store finds it and does not show it off.
    #[default]
    Package,
}

/// An entry of the store.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct App {
    /// Its id.
    pub id: AppId,
    /// What it is.
    pub kind: Kind,
    /// Its name.
    pub name: String,
    /// What it does, in one line.
    pub summary: String,
    /// What it does, at length.
    pub description: Vec<Block>,
    /// Its picture.
    pub icon: Option<Icon>,
    /// Pictures of it, the first one first.
    pub screenshots: Vec<Screenshot>,
    /// The categories of the menu specification: `AudioVideo`, `Game`.
    pub categories: Vec<String>,
    /// Words that find it.
    pub keywords: Vec<String>,
    /// Who made it.
    pub developer: Option<String>,
    /// Its licence, as an SPDX expression where the source has one.
    pub license: Option<String>,
    /// Its places on the web.
    pub links: Vec<Link>,
    /// Its releases, the newest first.
    pub releases: Vec<Release>,
    /// From what age on it is for, where its source says.
    pub age: Option<u8>,
    /// Where it can be had. There is always one: first what is installed, then the distribution, Flatpak and the AUR.
    pub offers: Vec<Offer>,
}

impl App {
    /// The offer that is installed, if one is.
    pub fn installed(&self) -> Option<&Offer> {
        self.offers.iter().find(|offer| offer.installed.is_some())
    }
}

/// A part of a longer text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    /// A paragraph.
    Paragraph(String),
    /// A list.
    List {
        /// Whether its items are numbered.
        ordered: bool,
        /// What is in it.
        items: Vec<String>,
    },
}

/// Where the picture of an app is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Icon {
    /// In a file.
    File(PathBuf),
    /// On the web.
    Web(String),
    /// In the icon theme.
    Named(String),
}

/// One picture of an app, in several sizes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Screenshot {
    /// What is on it.
    pub caption: Option<String>,
    /// The smallest one first.
    pub images: Vec<Image>,
}

impl Screenshot {
    /// The smallest one that is at least this wide, or the largest there is.
    pub fn at_least(&self, width: u32) -> Option<&Image> {
        self.images.iter().find(|image| image.width >= width).or(self.images.last())
    }
}

/// A picture on the web.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    /// Its address.
    pub url: String,
    /// In pixels, or 0 where the source does not say.
    pub width: u32,
    /// In pixels, or 0 where the source does not say.
    pub height: u32,
}

/// A place on the web.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    /// What is there: `homepage`, `bugtracker`, `donation`, as AppStream names them.
    pub kind: String,
    /// Its address.
    pub url: String,
}

/// A version that was published.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Release {
    /// Which.
    pub version: String,
    /// When, in seconds since 1970.
    pub date: Option<i64>,
    /// What is new in it.
    pub notes: Vec<Block>,
}
