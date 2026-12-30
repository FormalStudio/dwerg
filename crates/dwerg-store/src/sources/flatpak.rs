//! The remotes that Flatpak has, for the whole machine and for the user. It reads their AppStream catalogs from the disk and
//! asks `flatpak` for the rest.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use crate::{
    App, Environment, Error, Installed, Inventory, Kind, Listing, Offer, OfferId, OnMachine, Reach, RemoteId, Source,
    SourceId, SourceInfo,
    appstream::{self, Component, Icons},
};

/// Before that a catalog that was fetched is not fetched again.
const FRESH: Duration = Duration::from_secs(12 * 60 * 60);

/// A remote in one of the two installations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remote {
    /// What Flatpak calls it.
    pub name: String,
    /// What it calls itself.
    pub title: String,
    /// Where it is.
    pub url: String,
    /// Which installation has it.
    pub reach: Reach,
}

/// When a catalog was fetched, and what was read of it.
type Read = (std::time::SystemTime, Arc<Vec<Component>>);

/// What Flatpak itself knows of an app in a remote.
#[derive(Default)]
struct Facts {
    version: Option<String>,
    download_size: Option<u64>,
    installed_size: Option<u64>,
}

impl Remote {
    fn id(&self) -> RemoteId {
        RemoteId::new(&*self.name, self.reach)
    }

    /// Whether it is Flathub itself, whose word on who makes an app counts. Any remote can have its name.
    fn is_flathub(&self) -> bool {
        let url = url::Url::parse(&self.url);
        url.is_ok_and(|url| url.scheme() == "https" && url.host_str() == Some("dl.flathub.org") && url.port().is_none())
    }
}

/// Flatpak.
pub struct Flatpak {
    environment: Arc<Environment>,
    /// What was read of each catalog, as long as its file is the same.
    read: Mutex<HashMap<PathBuf, Read>>,
    troubles: Mutex<Vec<Error>>,
}

/// The option that says which installation is meant.
pub fn option(reach: Reach) -> &'static str {
    match reach {
        Reach::Machine => "--system",
        Reach::User => "--user",
    }
}

/// The remotes of both installations.
pub fn remotes(environment: &Environment) -> Result<Vec<Remote>, Error> {
    let said = match environment.ask("flatpak", &["remotes", "--columns=name,title,url,options"]) {
        Err(Error::Missing(_)) => return Ok(Vec::new()),
        said => said?,
    };
    let remotes = said.lines().filter_map(|line| {
        let mut cells = line.split('\t').map(str::trim);
        let (name, title, url, options) = (cells.next()?, cells.next()?, cells.next()?, cells.next()?);
        let options: Vec<_> = options.split(',').collect();
        let reach = if options.contains(&"user") { Reach::User } else { Reach::Machine };
        let title = if title.is_empty() || title == "-" { name } else { title };
        let is_shown = !options.contains(&"no-enumerate") && !options.contains(&"disabled") && is_word(name);
        is_shown.then(|| Remote { name: name.into(), title: title.into(), url: url.into(), reach })
    });
    Ok(remotes.collect())
}

/// Whether this can be a name in a path, and an argument that is no option.
pub fn is_word(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['-', '.'])
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

/// Whether this is a whole reference, `app/org.gnome.Boxes/x86_64/stable`.
pub fn is_whole(reference: &str) -> bool {
    let is_kind = reference.starts_with("app/") || reference.starts_with("runtime/");
    is_kind && reference.split('/').count() == 4 && reference.split('/').all(is_word)
}

impl Flatpak {
    /// That of a machine.
    pub fn new(environment: Arc<Environment>) -> Self {
        Self { environment, read: Mutex::default(), troubles: Mutex::default() }
    }

    /// The remotes of both installations, Flathub first and the user's before the machine's.
    fn sources(&self) -> Result<Vec<Remote>, Error> {
        let mut remotes = remotes(&self.environment)?;
        remotes.sort_by_key(|remote| (remote.name != "flathub", remote.name.clone(), remote.reach));
        Ok(remotes)
    }

    /// The folder with the catalog that this remote has in its own installation.
    fn catalog(&self, remote: &Remote) -> Option<PathBuf> {
        let folder = match remote.reach {
            Reach::User => self.environment.data.join("flatpak"),
            Reach::Machine => self.environment.system("var/lib/flatpak"),
        };
        let folder = folder.join("appstream").join(&remote.name).join(&self.environment.arch).join("active");
        folder.is_dir().then_some(folder)
    }

    fn components(&self, folder: &std::path::Path) -> Result<Arc<Vec<Component>>, Error> {
        // Reading what is not packed is faster, where Flatpak has left it.
        let file = Some(folder.join("appstream.xml")).filter(|file| file.is_file());
        let file = file.unwrap_or_else(|| folder.join("appstream.xml.gz"));
        // Each catalog that is fetched is in a folder of its own, to which `active` points.
        let place = folder.canonicalize().unwrap_or_else(|_| folder.to_owned());
        let stamp = changed(folder).unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        let mut read = self.read.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, components)) = read.get(&place).filter(|(before, _)| *before == stamp) {
            return Ok(components.clone());
        }
        let icons = Icons::Sizes(folder.join("icons"));
        let components = Arc::new(appstream::read(&file, &icons, &self.environment.languages)?);
        read.insert(place, (stamp, components.clone()));
        Ok(components)
    }

    /// Versions and sizes, from what Flatpak fetched last.
    fn facts(&self, remote: &Remote) -> HashMap<String, Facts> {
        let columns = "--columns=ref,version,download-size,installed-size";
        let arguments = ["remote-ls", option(remote.reach), "--app", "--cached", columns, &remote.name];
        let said = self.environment.ask("flatpak", &arguments).unwrap_or_default();
        let facts = said.lines().filter_map(|line| {
            let mut cells = line.split('\t');
            let id = whole(cells.next()?, true)?;
            let version = cells.next().filter(|version| !version.is_empty()).map(str::to_owned);
            let (download_size, installed_size) = (cells.next().and_then(size), cells.next().and_then(size));
            Some((id, Facts { version, download_size, installed_size }))
        });
        facts.collect()
    }
}

impl Flatpak {
    /// The apps of both installations, or what they run in.
    fn on_machine(&self, is_app: bool) -> Result<Vec<OnMachine>, Error> {
        let columns = "--columns=ref,origin,installation,version,active,name,description";
        let said = match self.environment.ask("flatpak", &["list", if is_app { "--app" } else { "--runtime" }, columns])
        {
            Err(Error::Missing(_)) => return Ok(Vec::new()),
            said => said?,
        };
        let on = said.lines().filter_map(|line| {
            let cells: Vec<_> = line.split('\t').map(str::trim).collect();
            let [reference, origin, installation, version, commit, name, description] = cells[..] else { return None };
            let reach = match installation {
                "user" => Reach::User,
                "system" => Reach::Machine,
                // Another installation of the machine, which the store does not change.
                _ => return None,
            };
            let some = |text: &str| Some(text.to_owned()).filter(|text| !text.is_empty() && text != "-");
            Some(OnMachine {
                id: OfferId {
                    source: SourceId::Flatpak(RemoteId::new(origin, reach)),
                    reference: whole(reference, is_app)?,
                },
                installed: Installed {
                    version: some(version),
                    commit: some(commit),
                    needed: !is_app,
                    reach,
                    update: false,
                },
                newer: None,
                name: name.into(),
                summary: description.into(),
                kind: if is_app { Kind::Desktop } else { Kind::Other },
            })
        });
        Ok(on.collect())
    }
}

/// Whether it is something that apps run in.
fn is_runtime(on: &OnMachine) -> bool {
    on.id.reference.starts_with("runtime/")
}

/// When the catalog in a folder was fetched. Its files say 1970.
fn changed(folder: &std::path::Path) -> Option<std::time::SystemTime> {
    let folder = folder.canonicalize().ok()?;
    folder.metadata().ok()?.modified().ok()
}

/// Bytes, of `1.5 GB` with a space that does not break.
fn size(text: &str) -> Option<u64> {
    let (number, unit) = text.trim().split_once([' ', '\u{a0}'])?;
    let factor = match unit {
        "bytes" => 1.,
        "kB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        _ => return None,
    };
    Some((number.parse::<f64>().ok()? * factor) as u64)
}

/// The whole reference: its kind, its id, its architecture and its branch. Some lists of Flatpak leave out the kind.
fn whole(reference: &str, is_app: bool) -> Option<String> {
    let whole = match reference.split('/').count() {
        3 => format!("{}/{reference}", if is_app { "app" } else { "runtime" }),
        _ => reference.to_owned(),
    };
    is_whole(&whole).then_some(whole)
}

impl Source for Flatpak {
    fn info(&self) -> Vec<SourceInfo> {
        let remotes = self.sources().unwrap_or_default().into_iter();
        remotes.map(|it| SourceInfo { id: SourceId::Flatpak(it.id()), name: it.title }).collect()
    }

    fn list(&self) -> Result<Vec<Listing>, Error> {
        let mut listings = Vec::new();
        let mut troubles = Vec::new();
        for remote in self.sources()? {
            let Some(folder) = self.catalog(&remote) else { continue };
            let components = match self.components(&folder) {
                Ok(components) => components,
                Err(error) => {
                    troubles.push(error);
                    continue;
                }
            };
            let mut facts = self.facts(&remote);
            for component in components.iter() {
                let Some(reference) = component.bundle.as_deref().filter(|bundle| is_whole(bundle)) else { continue };
                let Facts { version, download_size, installed_size } = facts.remove(reference).unwrap_or_default();
                let newest = || component.app.releases.first().map(|release| release.version.clone());
                let offer = Offer {
                    id: OfferId { source: SourceId::Flatpak(remote.id()), reference: reference.into() },
                    source_name: remote.title.clone(),
                    installation: None,
                    repository: None,
                    version: version.or_else(newest),
                    download_size,
                    installed_size,
                    installed: None,
                    aur: None,
                    verified: component.verified && remote.is_flathub(),
                };
                let app = App { offers: vec![offer], ..component.app.clone() };
                listings.push(Listing { app, aliases: component.aliases.clone() });
            }
        }
        *self.troubles.lock().unwrap_or_else(PoisonError::into_inner) = troubles;
        Ok(listings)
    }

    fn troubles(&self) -> Vec<Error> {
        self.troubles.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn has(&self, id: &SourceId) -> bool {
        matches!(id, SourceId::Flatpak(_))
    }

    fn installed(&self) -> Result<Vec<OnMachine>, Error> {
        self.inventory().map(|inventory| inventory.on)
    }

    fn inventory(&self) -> Result<Inventory, Error> {
        let mut machine = self.on_machine(true)?;
        let (mut doubts, mut keeps) = (Vec::new(), None);
        match self.on_machine(false) {
            Ok(runtimes) => machine.extend(runtimes),
            Err(error) => {
                doubts.push(error);
                keeps = Some(is_runtime as fn(&OnMachine) -> bool);
            }
        }
        let remotes = self.sources().unwrap_or_else(|error| {
            doubts.push(error);
            Vec::new()
        });
        // Each remote by itself: one whose list was never fetched ends the answer for all.
        for remote in remotes {
            let id = SourceId::Flatpak(remote.id());
            if !machine.iter().any(|on| on.id.source == id) {
                continue;
            }
            let columns = "--columns=ref,version";
            let arguments = ["remote-ls", option(remote.reach), "--updates", "--cached", columns, &remote.name];
            // Without a list of it there is nothing newer in it.
            let said = self.environment.ask("flatpak", &arguments).unwrap_or_default();
            for line in said.lines() {
                let mut cells = line.split('\t').map(str::trim);
                let Some(reference) = cells.next() else { continue };
                let version = cells.next().filter(|version| !version.is_empty());
                let same = |on: &&mut OnMachine| on.id.source == id && on.id.reference == reference;
                if let Some(on) = machine.iter_mut().find(same) {
                    on.installed.update = true;
                    on.newer = version.map(str::to_owned);
                }
            }
        }
        Ok(Inventory { on: machine, doubts, keeps })
    }

    fn refresh(&self) -> Result<(), Error> {
        let mut failure = None;
        for remote in self.sources()? {
            let age = self.catalog(&remote).and_then(|folder| changed(&folder)?.elapsed().ok());
            if age.is_none_or(|age| age > FRESH) {
                let arguments = ["update", "--appstream", option(remote.reach), &remote.name];
                failure = self.environment.fetch("flatpak", &arguments).err().or(failure);
            }
            // Without `--cached` it asks the remote, and keeps the answer for those that ask with it.
            let arguments = ["remote-ls", option(remote.reach), "--app", "--columns=application", &remote.name];
            failure = self.environment.fetch("flatpak", &arguments).err().or(failure);
        }
        failure.map_or(Ok(()), Err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_read_as_flatpak_writes_them() {
        assert_eq!(size("685.2\u{a0}MB"), Some(685_200_000));
        assert_eq!(
            (size("1.1 GB"), size("83.6 kB"), size("12 bytes"), size("?")),
            (Some(1_100_000_000), Some(83_600), Some(12), None)
        );
    }

    #[test]
    fn flathub_is_told_by_its_address() {
        let is_flathub = |name: &str, url: &str| {
            Remote { name: name.into(), title: "Flathub".into(), url: url.into(), reach: Reach::User }.is_flathub()
        };
        assert!(
            is_flathub("flathub", "https://dl.flathub.org/repo/")
                && is_flathub("hub", "https://dl.flathub.org/beta-repo/")
        );
        for other in [
            "http://dl.flathub.org/repo/",
            "https://flathub.org/repo/",
            "https://dl.flathub.org.example.org/repo/",
            "https://dl.flathub.org@example.org/repo/",
            "https://dl.flathub.org:8443/repo/",
            "https://example.org/dl.flathub.org/",
            "file:///dl.flathub.org",
            "",
        ] {
            assert!(!is_flathub("flathub", other), "{other}");
        }
    }

    #[test]
    fn a_reference_is_whole_and_never_an_option_or_a_path() {
        assert!(is_whole("app/org.gnome.Boxes/x86_64/stable") && is_whole("runtime/org.gnome.Platform/x86_64/51"));
        for wrong in ["", "--system", "app/a//b", "app/../x/y", "app/a b/c/d", "/etc", "org.a.B", "org.a.B/x86_64/1"] {
            assert!(!is_whole(wrong), "{wrong}");
        }
        assert_eq!(whole("org.a.B/x86_64/stable", true).as_deref(), Some("app/org.a.B/x86_64/stable"));
        assert_eq!(whole("org.a.C/x86_64/1", false).as_deref(), Some("runtime/org.a.C/x86_64/1"));
        assert_eq!(whole("app/org.a.B/x86_64/beta", true).as_deref(), Some("app/org.a.B/x86_64/beta"));
        assert_eq!(whole("org.a.B", true), None);
    }
}
