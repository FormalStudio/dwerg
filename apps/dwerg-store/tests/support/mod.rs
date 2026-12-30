//! Stores and packages that are made up for the tests of the view.
//!
//! A picture in a catalog is always an address on the web: the library drops all else, and the view takes what is there for
//! one. A test that shows a file of its own serves it with [`Pictures`](../support/pictures.rs) and puts the address that it
//! gets into the catalog, for a screenshot and for an icon alike.
use dwerg_store::{Catalog, Error, Installed, Kind, Listing, OnMachine, Reach, Source, SourceInfo, Store};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct Recorded {
    pub calls: Mutex<Vec<String>>,
    pub questions: Mutex<Vec<dwerg_store::Question>>,
    catalog: Arc<Catalog>,
    installed: Arc<Mutex<Vec<OnMachine>>>,
    formal: bool,
    pub created: Mutex<Vec<String>>,
    pub outside_spec: Mutex<Option<String>>,
    pub update_checks: Mutex<Vec<Vec<dwerg_store::OfferId>>>,
    pub install_error: Mutex<Option<Error>>,
    pub entry: Mutex<Option<dwerg_store::SpecEntry>>,
    pub place_error: Mutex<Option<Error>>,
    pub init_error: Mutex<Option<Error>>,
    pub removal_result: Mutex<Option<Result<dwerg_store::Removal, Error>>>,
    pub outcome: Mutex<dwerg_store::Outcome>,
    pub update_error: Arc<Mutex<Option<Error>>>,
    pub interrupt_update: Mutex<Option<Error>>,
}

pub fn recorded(catalog: Arc<Catalog>) -> (Store, Arc<Recorded>) {
    with_spec(catalog, true)
}

pub fn with_spec(catalog: Arc<Catalog>, configured: bool) -> (Store, Arc<Recorded>) {
    let mut machine = vec![];
    let mut entries = vec![];
    for entry in catalog.apps() {
        let mut app = (**entry).clone();
        for offer in &mut app.offers {
            if matches!(offer.id.source, dwerg_store::SourceId::Flatpak(_)) {
                offer.id.reference = format!("app/{}/x86_64/stable", offer.id.name());
                if !configured && app.name == "Inkscape" {
                    offer.id.source =
                        dwerg_store::SourceId::Flatpak(dwerg_store::RemoteId::new("flathub", Reach::Machine));
                    offer.source_name = "Flathub".into();
                } else if matches!(app.name.as_str(), "Inkscape" | "Backgrounds") {
                    offer.id.source = dwerg_store::SourceId::Flatpak("testing".into());
                    offer.source_name = "Testing".into();
                }
            }
        }
        entries.push(Listing { app, aliases: vec![] });
    }
    for app in entries.iter().map(|listing| &listing.app) {
        for offer in &app.offers {
            if let Some(installed) = &offer.installed {
                machine.push(OnMachine {
                    id: offer.id.clone(),
                    installed: installed.clone(),
                    newer: offer.version.clone(),
                    name: app.name.clone(),
                    summary: app.summary.clone(),
                    kind: app.kind,
                });
            }
        }
    }
    let mut sources = catalog.sources.clone();
    if !configured {
        sources.push(SourceInfo {
            id: dwerg_store::SourceId::Flatpak(dwerg_store::RemoteId::new("flathub", Reach::Machine)),
            name: "Flathub".into(),
        });
    }
    let catalog = Arc::new(Catalog::new(sources, entries, &machine));
    let spec =
        Arc::new(Recorded { formal: true, catalog, installed: Arc::new(Mutex::new(machine)), ..Default::default() });
    let direct =
        Recorded { installed: spec.installed.clone(), update_error: spec.update_error.clone(), ..Default::default() };
    let store = Store::with(
        vec![Box::new(spec.clone())],
        configured.then(|| spec.clone() as Arc<dyn dwerg_store::Engine>),
        Box::new(direct),
    );
    (store, spec)
}

impl Source for Recorded {
    fn info(&self) -> Vec<SourceInfo> {
        self.catalog.sources.clone()
    }
    fn list(&self) -> Result<Vec<Listing>, Error> {
        Ok(self.catalog.apps().iter().map(|app| Listing { app: (**app).clone(), aliases: vec![] }).collect())
    }
    fn refresh(&self) -> Result<(), Error> {
        self.calls.lock().unwrap().push("refresh".into());
        Ok(())
    }
    fn installed(&self) -> Result<Vec<OnMachine>, Error> {
        Ok(self.installed.lock().unwrap().clone())
    }
}

impl dwerg_store::Engine for Recorded {
    fn kind(&self) -> dwerg_store::EngineKind {
        if self.formal { dwerg_store::EngineKind::FormalSpec } else { dwerg_store::EngineKind::Direct }
    }
    fn place(&self, file: Option<&str>) -> Result<dwerg_store::Place, Error> {
        if let Some(error) = self.place_error.lock().unwrap().clone() {
            return Err(error);
        }
        let exists = file.is_none_or(|f| f == "apps.star" || self.created.lock().unwrap().iter().any(|name| name == f));
        Ok(dwerg_store::Place { reach: Reach::Machine, exists })
    }
    fn init(&self, file: &str) -> Result<(), Error> {
        if let Some(error) = self.init_error.lock().unwrap().clone() {
            return Err(error);
        }
        self.created.lock().unwrap().push(file.to_owned());
        Ok(())
    }
    fn refusal(&self, id: &dwerg_store::OfferId) -> Option<Error> {
        if self.formal && matches!(&id.source, dwerg_store::SourceId::Flatpak(remote) if remote.name == "testing") {
            return Some(Error::Unsupported(
                "Only this user has the Testing remote. FormalSpec installs Flatpaks for everyone.".into(),
            ));
        }
        (self.formal && id.name() == "supertuxkart").then(|| Error::Unsupported("This source isn’t supported.".into()))
    }
    fn scope(&self, id: &dwerg_store::OfferId) -> Result<dwerg_store::Scope, Error> {
        if let Some(error) = self.refusal(id) {
            return Err(error);
        }
        let entry = if self.formal {
            self.place(None)?;
            Some(self.entry.lock().unwrap().clone().unwrap_or_else(|| dwerg_store::SpecEntry {
                file: "apps.star".into(),
                list: dwerg_store::StoreList::Machine,
                key: "laptop".into(),
            }))
        } else {
            None
        };
        Ok(dwerg_store::Scope { reach: if self.formal { Reach::Machine } else { id.source.reach() }, entry })
    }
    fn update_refusals(&self, offers: &[dwerg_store::OfferId]) -> Vec<(dwerg_store::OfferId, Error)> {
        self.update_checks.lock().unwrap().push(offers.to_vec());
        let outside = self.outside_spec.lock().unwrap();
        offers
            .iter()
            .filter(|id| outside.as_deref() == Some(id.name()))
            .map(|id| {
                (
                    id.clone(),
                    Error::Unsupported(format!(
                        "{} was installed outside of the spec, and FormalSpec leaves it alone",
                        id.name()
                    )),
                )
            })
            .collect()
    }
    fn removal(&self, offer: &dwerg_store::Offer) -> Result<dwerg_store::Removal, Error> {
        use dwerg_store::Removal;
        if let Some(route) = self.removal_result.lock().unwrap().clone() {
            return route;
        }
        Ok(if !self.formal {
            Removal::Direct
        } else if offer.id.name() == "firefox" {
            Removal::Declared("hosts/laptop/desktop.star".into())
        } else {
            Removal::FormalSpec
        })
    }
    fn find(&self, query: &str) -> Result<Vec<dwerg_store::Listing>, Error> {
        if !self.formal {
            return Ok(vec![]);
        }
        self.calls.lock().unwrap().push(format!("search {query}"));
        let app = dwerg_store::App {
            id: dwerg_store::AppId("org.example.Lens".into()),
            name: "Lens".into(),
            kind: dwerg_store::Kind::Desktop,
            ..Default::default()
        };
        Ok(vec![dwerg_store::Listing { app, aliases: vec![] }])
    }
    fn install(&self, job: &dwerg_store::Job, offer: &dwerg_store::Offer) -> Result<(), Error> {
        if let Some(error) = self.install_error.lock().unwrap().clone() {
            return Err(error);
        }
        if offer.id.source == dwerg_store::SourceId::Aur {
            let mut questions = std::mem::take(&mut *self.questions.lock().unwrap());
            if questions.is_empty() {
                questions.push(recipe(offer.id.name()));
            }
            for question in questions {
                job.ask(question)?;
            }
        }
        let outcome = *self.outcome.lock().unwrap();
        job.reached(outcome);
        if outcome == dwerg_store::Outcome::Recorded {
            return Ok(());
        }
        let mut id = offer.id.clone();
        let reach = if let dwerg_store::SourceId::Flatpak(remote) = &mut id.source {
            if self.formal {
                remote.reach = Reach::Machine;
            }
            remote.reach
        } else {
            Reach::Machine
        };
        self.installed.lock().unwrap().push(OnMachine {
            id,
            installed: Installed { commit: None, needed: false, version: offer.version.clone(), reach, update: false },
            newer: None,
            name: offer.id.name().into(),
            summary: String::new(),
            kind: Kind::Desktop,
        });
        self.calls.lock().unwrap().push(format!("install {}", offer.id.name()));
        Ok(())
    }
    fn remove(&self, job: &dwerg_store::Job, offer: &dwerg_store::Offer) -> Result<(), Error> {
        if matches!(*self.install_error.lock().unwrap(), Some(Error::Offline(_))) {
            job.reached(dwerg_store::Outcome::NotPushed);
        }
        self.installed.lock().unwrap().retain(|m| m.id != offer.id);
        self.calls.lock().unwrap().push(format!("remove {}", offer.id.name()));
        Ok(())
    }
    fn undo(&self, _: &dwerg_store::Job, offer: &dwerg_store::Offer, _: &dwerg_store::Record) -> Result<(), Error> {
        self.installed.lock().unwrap().retain(|m| m.id != offer.id);
        self.calls.lock().unwrap().push(format!("undo {}", offer.id.name()));
        Ok(())
    }
    fn update(&self, job: &dwerg_store::Job, offers: &[dwerg_store::Offer]) -> Result<(), Error> {
        if let Some(error) = self.update_error.lock().unwrap().clone() {
            return Err(error);
        }
        for offer in offers {
            self.calls.lock().unwrap().push(format!("update {}", offer.id.name()));
            let mut machine = self.installed.lock().unwrap();
            let app = machine.iter_mut().find(|row| row.id == offer.id).unwrap();
            app.installed.update = false;
            app.installed.version = offer.version.clone();
            drop(machine);
            if let Some(error) = self.interrupt_update.lock().unwrap().take() {
                job.changed();
                return Err(error);
            }
        }
        Ok(())
    }
}

pub fn packages(count: usize) -> Vec<dwerg_store::OnMachine> {
    use dwerg_store::{OfferId, SourceId};
    (0..count)
        .map(|i| {
            let name = format!("libexample{i:02}");
            OnMachine {
                id: OfferId { source: SourceId::Distro, reference: name.clone() },
                installed: Installed {
                    commit: None,
                    needed: false,
                    version: Some("1.0".into()),
                    reach: Reach::Machine,
                    update: true,
                },
                newer: Some("1.1".into()),
                name,
                summary: "Shared library".into(),
                kind: Kind::Package,
            }
        })
        .collect()
}

pub fn recipe(package: &str) -> dwerg_store::Question {
    dwerg_store::Question::Build(vec![dwerg_store::BuildScript {
        not_text: vec![],
        unreadable: vec![],
        package: package.into(),
        files: vec![("PKGBUILD".into(), format!("pkgname={package}"))],
    }])
}

pub fn with_binary() -> dwerg_store::Question {
    dwerg_store::Question::Build(vec![dwerg_store::BuildScript {
        package: "snapshot-bin".into(),
        files: vec![("PKGBUILD".into(), "pkgname=snapshot-bin\npkgver=2.4\nsource=('snapshot.png')".into())],
        not_text: vec![dwerg_store::NotText {
            name: "snapshot.png".into(),
            size: 20480,
            sha256: "de73165c986af097fa772816016c518e51eda48df134d02fc77bbbe243a069e8".into(),
        }],
        unreadable: vec![],
    }])
}

pub fn built() -> dwerg_store::BuiltPackage {
    use dwerg_store::{BuiltItem, BuiltPackage};
    let unit = "[Unit]\nDescription=Archive snapshots\n\n[Service]\nType=oneshot\nExecStart=/usr/bin/snapshot save\n";
    BuiltPackage {
        package: "snapshot-bin".into(),
        version: "2.4-1".into(),
        file: "snapshot-bin-2.4-1-any.pkg.tar.zst".into(),
        hash: "sha256-1ce96d74ee78a82ec7c667994cea3b493578b82006bac0e1ad5d4fb0cb669eba".into(),
        items: vec![
            BuiltItem {
                files: None,
                shown: false,
                path: "/usr/lib/systemd/system/snapshot.service".into(),
                why: "systemd runs what it says as root once anything here wants a unit of its name, enabled or not"
                    .into(),
                mode: "0644".into(),
                owner: "root:root (0:0)".into(),
                size: unit.len() as u64,
                sha256: "3eb80a323dc08d962612cd63b77c2e0a9744dd020ab9c5eb8cf246c3373f9020".into(),
                link: None,
                text: Some(unit.into()),
            },
            BuiltItem {
                files: None,
                shown: false,
                path: "/usr/bin/snapshot".into(),
                why: "runs with the rights of its owner, whoever starts it".into(),
                mode: "4755".into(),
                owner: "root:root (0:0)".into(),
                size: 40120,
                sha256: "6f3a5b513469312080df8befe8480d2cf92544659c9f155a458e1aa3eb903150".into(),
                link: None,
                text: None,
            },
        ],
    }
}
