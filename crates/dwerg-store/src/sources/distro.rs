//! The repositories of a distribution with pacman.

use std::{collections::HashSet, path::PathBuf, sync::Arc};

use crate::{
    App, AppId, Environment, Error, Installed, Inventory, Kind, Link, Listing, Offer, OfferId, OnMachine, Reach,
    Source, SourceId, SourceInfo,
    appstream::{self, Icons},
    sources::alpm::{Alpm, Package, compare},
};

/// All repositories that pacman has.
pub struct Distro {
    environment: Arc<Environment>,
    alpm: Arc<Alpm>,
}

impl Distro {
    /// Those of a machine.
    pub fn new(environment: Arc<Environment>, alpm: Arc<Alpm>) -> Self {
        Self { environment, alpm }
    }

    fn name(&self) -> String {
        self.environment.os("NAME").unwrap_or_else(|| "Packages".into())
    }

    /// The files in which the distribution describes its apps.
    fn catalogs(&self) -> Vec<PathBuf> {
        let folders = ["usr/share/swcatalog/xml", "var/lib/swcatalog/xml"].map(|it| self.environment.system(it));
        let files = folders.iter().filter_map(|folder| folder.read_dir().ok()).flatten().flatten();
        let mut files: Vec<_> = files.map(|file| file.path()).filter(|file| is_catalog(file)).collect();
        files.sort();
        files
    }
}

fn is_catalog(file: &std::path::Path) -> bool {
    file.file_name().and_then(|name| name.to_str()).is_some_and(|it| it.ends_with(".xml") || it.ends_with(".xml.gz"))
}

/// A package without a word from AppStream.
pub(crate) fn plain(package: &Package, offer: Offer) -> Listing {
    let link = Link { kind: "homepage".into(), url: package.url.clone() };
    let app = App {
        id: AppId(format!("package:{}", package.name)),
        kind: Kind::Package,
        name: package.name.clone(),
        summary: package.description.clone(),
        license: license(package),
        links: Some(link).filter(|link| link.url.starts_with("http")).into_iter().collect(),
        offers: vec![offer],
        ..App::default()
    };
    Listing { app, aliases: Vec::new() }
}

fn license(package: &Package) -> Option<String> {
    (!package.licenses.is_empty()).then(|| package.licenses.join(" AND "))
}

impl Source for Distro {
    fn info(&self) -> Vec<SourceInfo> {
        vec![SourceInfo { id: SourceId::Distro, name: self.name() }]
    }

    fn list(&self) -> Result<Vec<Listing>, Error> {
        let repositories = self.alpm.repositories()?;
        let source_name = self.name();
        let offer = |package: &Package| Offer {
            id: OfferId { source: SourceId::Distro, reference: package.name.clone() },
            source_name: source_name.clone(),
            installation: None,
            repository: package.repository.clone(),
            version: Some(package.version.clone()),
            download_size: package.download_size,
            installed_size: package.installed_size,
            installed: None,
            aur: None,
            verified: false,
        };
        let icons = Icons::Origins(self.environment.system("usr/share/swcatalog/icons"));
        let mut described = HashSet::new();
        let mut listings = Vec::new();
        for file in self.catalogs() {
            let components = match appstream::read(&file, &icons, &self.environment.languages) {
                Ok(components) => components,
                // The packages are there without it.
                Err(error) => {
                    tracing::warn!("{error}");
                    continue;
                }
            };
            for component in components {
                let found = component.packages.iter().find_map(|name| repositories.get(name));
                let Some(package) = found else { continue };
                described.insert(package.name.clone());
                let license = component.app.license.clone().or_else(|| license(package));
                let app = App { offers: vec![offer(package)], license, ..component.app };
                listings.push(Listing { app, aliases: component.aliases });
            }
        }
        let packages = repositories.packages().iter().filter(|package| !described.contains(&package.name));
        listings.extend(packages.map(|package| plain(package, offer(package))));
        Ok(listings)
    }

    fn has(&self, id: &SourceId) -> bool {
        *id == SourceId::Distro
    }

    fn installed(&self) -> Result<Vec<OnMachine>, Error> {
        self.inventory().map(|inventory| inventory.on)
    }

    fn inventory(&self) -> Result<Inventory, Error> {
        let local = self.alpm.local()?;
        let (repositories, doubts) = match self.alpm.repositories() {
            Ok(repositories) => (repositories, Vec::new()),
            Err(error) => (Arc::default(), vec![error]),
        };
        let held = self.alpm.held();
        let packages = local.into_iter().map(|package| {
            let newer = repositories.get(&package.name).map(|it| &it.version);
            let update = newer.is_some_and(|newer| compare(newer, &package.version).is_gt());
            OnMachine {
                installed: Installed {
                    update: update && !held.contains(&package.name),
                    version: Some(package.version),
                    commit: None,
                    needed: package.needed,
                    reach: Reach::Machine,
                },
                newer: None,
                kind: Kind::Package,
                summary: package.description,
                id: OfferId { source: SourceId::Distro, reference: package.name.clone() },
                name: package.name,
            }
        });
        Ok(Inventory { on: packages.collect(), doubts, keeps: None })
    }

    fn refresh(&self) -> Result<(), Error> {
        self.alpm.refresh()
    }
}
