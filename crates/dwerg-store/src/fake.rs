//! A store with made-up sources, for tests and for looking at the app without a machine to change. Its transactions take a
//! moment and change nothing but what it says is installed.

use std::{
    sync::{Arc, Mutex, PoisonError},
    thread,
    time::Duration,
};

use crate::{
    App, AppId, AurFacts, Block, BuildScript, Engine, Error, Icon, Image, Installed, Job, Kind, Link, Listing, Offer,
    OfferId, OnMachine, Phase, Progress, Question, Reach, Release, Screenshot, Source, SourceId, SourceInfo, Store,
};

/// How a made-up store behaves.
#[derive(Clone, Copy, Debug)]
pub struct Behaviour {
    /// How long each of the steps of a transaction takes. There are twenty.
    pub step: Duration,
    /// Whether transactions fail half way, as if there were no network.
    pub fails: bool,
}

impl Default for Behaviour {
    fn default() -> Self {
        Self { step: Duration::from_millis(80), fails: false }
    }
}

type Machine = Arc<Mutex<Vec<OnMachine>>>;

struct FakeSource(Machine);
struct FakeEngine(Machine, Behaviour);

/// Makes the store.
pub fn store(behaviour: Behaviour) -> Store {
    let flathub = || SourceId::Flatpak("flathub".into());
    let machine = vec![
        on_machine(SourceId::Distro, "firefox", "151.0-1", Reach::Machine, true),
        on_machine(SourceId::Distro, "linux", "7.0.1.arch1-1", Reach::Machine, true),
        on_machine(flathub(), "org.gnome.Boxes", "49.0", Reach::User, false),
    ];
    let machine = Arc::new(Mutex::new(machine));
    Store::with(vec![Box::new(FakeSource(machine.clone()))], None, Box::new(FakeEngine(machine, behaviour)))
}

fn on_machine(source: SourceId, reference: &str, version: &str, reach: Reach, update: bool) -> OnMachine {
    OnMachine {
        id: OfferId { source, reference: reference.into() },
        installed: Installed { version: Some(version.into()), reach, update, ..Installed::default() },
        newer: None,
        name: reference.into(),
        summary: String::new(),
        kind: Kind::Package,
    }
}

fn offer(source: SourceId, reference: &str, version: &str) -> Offer {
    let (source_name, repository) = match &source {
        SourceId::Distro => ("Arch Linux", Some("extra".into())),
        SourceId::Flatpak(_) => ("Flathub", None),
        SourceId::Aur => ("AUR", None),
    };
    let aur =
        AurFacts { votes: 812, maintainer: Some("someone".into()), out_of_date: None, modified: Some(1_797_000_000) };
    Offer {
        aur: (source == SourceId::Aur).then_some(aur),
        id: OfferId { source, reference: reference.into() },
        source_name: source_name.into(),
        installation: None,
        repository,
        version: Some(version.into()),
        download_size: Some(78_400_000),
        installed_size: Some(264_000_000),
        installed: None,
        verified: reference == "org.mozilla.firefox",
    }
}

fn app(id: &str, name: &str, summary: &str, category: &str, offers: Vec<Offer>) -> Listing {
    let text = |text: &str| Block::Paragraph(text.into());
    let shot = |number: u32| Screenshot {
        caption: Some(format!("{name}, picture {number}")),
        images: [(752, 423), (1504, 846)]
            .map(|(width, height)| Image {
                url: format!("https://example.org/{id}/{number}-{width}.png"),
                width,
                height,
            })
            .into(),
    };
    let app = App {
        id: AppId(id.into()),
        kind: Kind::Desktop,
        name: name.into(),
        summary: summary.into(),
        description: vec![
            text(&format!("{name} is made up for this store, and so is all that is written here.")),
            Block::List { ordered: false, items: vec!["It opens quickly".into(), "It works without a network".into()] },
        ],
        icon: Some(Icon::Named(id.into())),
        screenshots: (1..=3).map(shot).collect(),
        categories: vec![category.into()],
        keywords: Vec::new(),
        developer: Some(format!("The {name} Project")),
        license: Some("GPL-3.0-or-later".into()),
        links: vec![Link { kind: "homepage".into(), url: format!("https://example.org/{id}") }],
        releases: vec![Release {
            version: offers.first().and_then(|offer| offer.version.clone()).unwrap_or_default(),
            date: Some(1_797_000_000),
            notes: vec![text("Fixes and new translations.")],
        }],
        age: None,
        offers,
    };
    Listing { app, aliases: Vec::new() }
}

impl Source for FakeSource {
    fn info(&self) -> Vec<SourceInfo> {
        let info = |id, name: &str| SourceInfo { id, name: name.into() };
        vec![
            info(SourceId::Distro, "Arch Linux"),
            info(SourceId::Flatpak("flathub".into()), "Flathub"),
            info(SourceId::Aur, "AUR"),
        ]
    }

    fn list(&self) -> Result<Vec<Listing>, Error> {
        let flathub = || SourceId::Flatpak("flathub".into());
        let firefox = vec![
            offer(SourceId::Distro, "firefox", "152.0-1"),
            offer(flathub(), "org.mozilla.firefox", "152.0"),
            offer(SourceId::Aur, "firefox-bin", "152.0-1"),
        ];
        let kernel = App {
            id: AppId("package:linux".into()),
            name: "linux".into(),
            summary: "The Linux kernel and modules".into(),
            offers: vec![offer(SourceId::Distro, "linux", "7.0.2.arch1-1")],
            ..App::default()
        };
        Ok(vec![
            app("org.mozilla.firefox", "Firefox", "Browse the web", "Network", firefox),
            app(
                "org.gnome.Boxes",
                "Boxes",
                "Run other systems in a window",
                "System",
                vec![offer(flathub(), "org.gnome.Boxes", "49.0")],
            ),
            app(
                "org.inkscape.Inkscape",
                "Inkscape",
                "Draw with vectors",
                "Graphics",
                vec![offer(SourceId::Distro, "inkscape", "1.5-2"), offer(flathub(), "org.inkscape.Inkscape", "1.5")],
            ),
            app(
                "com.spotify.Client",
                "Spotify",
                "Listen to music",
                "AudioVideo",
                vec![offer(flathub(), "com.spotify.Client", "1.2.80"), offer(SourceId::Aur, "spotify", "1:1.2.80-1")],
            ),
            app(
                "net.supertuxkart.SuperTuxKart",
                "SuperTuxKart",
                "Race karts",
                "Game",
                vec![offer(SourceId::Distro, "supertuxkart", "1.5-1")],
            ),
            Listing { app: kernel, aliases: Vec::new() },
        ])
    }

    fn installed(&self) -> Result<Vec<OnMachine>, Error> {
        Ok(self.0.lock().unwrap_or_else(PoisonError::into_inner).clone())
    }
}

impl FakeEngine {
    fn steps(&self, job: &Job, offer: &Offer, phases: &[(Phase, bool)]) -> Result<(), Error> {
        for (number, (phase, can_cancel)) in phases.iter().enumerate() {
            let steps = 20 / phases.len();
            for step in 0..=steps {
                job.check()?;
                if self.1.fails && number > 0 {
                    return Err(Error::Offline("example.org did not answer".into()));
                }
                job.tell(Progress {
                    offer: Some(offer.id.clone()),
                    phase: *phase,
                    done: (*phase != Phase::Preparing).then_some(step as f64 / steps as f64),
                    item: Some(offer.id.reference.clone()),
                    can_cancel: *can_cancel,
                });
                thread::sleep(self.1.step);
            }
        }
        Ok(())
    }

    fn put(&self, offer: &Offer) {
        let reach = offer.id.source.reach();
        let version = offer.version.as_deref().unwrap_or_default();
        let mut machine = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        machine.retain(|on| on.id != offer.id);
        machine.push(on_machine(offer.id.source.clone(), &offer.id.reference, version, reach, false));
    }
}

impl Engine for FakeEngine {
    fn install(&self, job: &Job, offer: &Offer) -> Result<(), Error> {
        if offer.id.source == SourceId::Aur {
            let package = offer.id.reference.clone();
            let text = format!("pkgname={package}\npkgver=1\npackage() {{\n  true\n}}\n");
            job.ask(Question::Build(vec![BuildScript {
                package,
                files: vec![("PKGBUILD".into(), text)],
                not_text: Vec::new(),
                unreadable: Vec::new(),
            }]))?;
        }
        self.steps(job, offer, &[(Phase::Preparing, true), (Phase::Downloading, true), (Phase::Installing, false)])?;
        self.put(offer);
        Ok(())
    }

    fn remove(&self, job: &Job, offer: &Offer) -> Result<(), Error> {
        self.steps(job, offer, &[(Phase::Removing, false)])?;
        self.0.lock().unwrap_or_else(PoisonError::into_inner).retain(|on| on.id != offer.id);
        Ok(())
    }

    fn update(&self, job: &Job, offers: &[Offer]) -> Result<(), Error> {
        for offer in offers {
            self.steps(job, offer, &[(Phase::Downloading, true), (Phase::Installing, false)])?;
            self.put(offer);
        }
        Ok(())
    }
}
