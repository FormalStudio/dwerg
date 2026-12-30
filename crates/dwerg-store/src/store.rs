//! The sources and the engines together, which is what an app talks to.

use std::{
    env,
    fs::{self, File, TryLockError},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use async_channel::{Receiver, Sender};
use blocking::unblock;

use dwerg_settings::{Origin, Value, read_settings, user_file, write};

use crate::{
    App, AppId, Catalog, Change, Engine, EngineKind, Environment, Error, Icon, Installed, Inventory, Job, Listing,
    Offer, OfferId, OnMachine, Outcome, Preferences, Reach, Record, Release, Removal, Scope, Source, SourceId,
    SourceInfo, StoreEngine, StoreList, Transaction,
    engine::{
        Unavailable,
        direct::Direct,
        formalspec::{FormalSpec, NoSpec},
    },
    fake,
    history::History,
    program,
    sources::{alpm::Alpm, aur::Aur, distro::Distro, flatpak::Flatpak},
};

/// Every source that the machine has, and what installs from them. Clones are the same store.
#[derive(Clone)]
pub struct Store(Arc<Inner>);

type MakeSpec = Box<dyn Fn(&Preferences) -> Result<Arc<dyn Engine>, NoSpec> + Send + Sync>;

struct Inner {
    sources: Vec<Box<dyn Source>>,
    /// Makes the engine for the spec of the machine, if it has one, by what the user wants.
    make_spec: MakeSpec,
    /// What the user wants, and the one engine that does everything.
    chosen: Mutex<(Preferences, Arc<dyn Engine>)>,
    direct: Arc<dyn Engine>,
    read: Mutex<Read>,
    history: Arc<History>,
    /// One transaction at a time: package managers have one lock each, and the others can wait here and be cancelled.
    turn: Mutex<()>,
    /// The same for the stores in other processes.
    lock: Option<PathBuf>,
}

/// What was read last, of each source by itself. One that can not be read keeps what it had.
#[derive(Default)]
struct Read {
    listings: Vec<Part<Listing>>,
    machine: Vec<Part<OnMachine>>,
    /// Whose lists could not be fetched anew.
    unfetched: Vec<(String, Error)>,
    catalog: Arc<Catalog>,
    /// When the reading behind the catalog began.
    published: Ticket,
    last: Ticket,
    followers: Vec<Sender<Arc<Catalog>>>,
}

/// When something began to be read. What began later is newer, whichever ends first.
type Ticket = u64;

struct Part<T> {
    ticket: Ticket,
    what: Vec<T>,
    /// Why nobody knows whether that is still so, if it could not be read.
    unread: Option<Error>,
    failed: Vec<(String, Error)>,
}

impl<T> Default for Part<T> {
    fn default() -> Self {
        Self { ticket: 0, what: Vec::new(), unread: None, failed: Vec::new() }
    }
}

impl Read {
    fn ticket(&mut self) -> Ticket {
        self.last += 1;
        self.last
    }
}

/// What a transaction is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Goal {
    There,
    Newer,
    Gone,
    Undo,
}

/// Something that can be newer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    /// The entry that it belongs to.
    pub app: AppId,
    /// What to hand to [`Store::update`].
    pub offer: OfferId,
    /// Its name.
    pub name: String,
    /// Its picture.
    pub icon: Option<Icon>,
    /// What is on the machine.
    pub from: Option<String>,
    /// What there is.
    pub to: Option<String>,
    /// How much is downloaded, in bytes, where that is known.
    pub download_size: Option<u64>,
    /// Whether it comes only together with all others that say this. The packages of a distribution do, as a machine where
    /// some are new and some are old can break. With one of them [`Store::update`] updates all, also those that are in no
    /// list, whichever engine does it.
    pub together: bool,
    /// What is new, where its source tells.
    pub releases: Vec<Release>,
}

impl Store {
    /// That of this machine, with what the user chose in the settings. With `DWERG_STORE_FAKE` set it is [`fake::store`].
    pub fn open() -> Self {
        if env::var_os("DWERG_STORE_FAKE").is_some() {
            return fake::store(fake::Behaviour::default());
        }
        let file = user_file(|name| env::var_os(name));
        let preferences = file.map(|file| read_settings(&file, None).0.store.clone()).unwrap_or_default();
        Self::of(Environment::of_process(), preferences)
    }

    /// That of any machine.
    pub fn of(environment: Environment, preferences: Preferences) -> Self {
        let environment = Arc::new(environment);
        let alpm = Arc::new(Alpm::new(environment.clone()));
        let aur = Arc::new(Aur::new(environment.clone(), alpm.clone()));
        let mut sources: Vec<Box<dyn Source>> = Vec::new();
        if environment.has_pacman() {
            sources.push(Box::new(Distro::new(environment.clone(), alpm.clone())));
        }
        sources.push(Box::new(Flatpak::new(environment.clone())));
        if environment.has_pacman() {
            sources.push(Box::new(aur.clone()));
        }
        let direct = Direct::new(environment.clone(), alpm, aur.clone());
        let history = History::new(Some(environment.data.join("dwerg/store/history.json")));
        let lock = Some(environment.cache.join("transaction.lock"));
        let age = Arc::default();
        let make_spec: MakeSpec = Box::new(move |preferences| {
            let spec = FormalSpec::new(environment.clone(), aur.clone(), Arc::clone(&age), preferences)?;
            Ok(Arc::new(spec) as Arc<dyn Engine>)
        });
        Self::made(sources, make_spec, Arc::new(direct), preferences, history, lock)
    }

    /// A store of these. `spec` is the engine for a machine that has a spec.
    pub fn with(sources: Vec<Box<dyn Source>>, spec: Option<Arc<dyn Engine>>, direct: Box<dyn Engine>) -> Self {
        let none = || NoSpec::None(Error::Unsupported("this computer has no FormalSpec configuration".into()));
        let make_spec: MakeSpec = Box::new(move |_| spec.clone().ok_or_else(none));
        Self::made(sources, make_spec, Arc::from(direct), Preferences::default(), History::new(None), None)
    }

    fn made(
        sources: Vec<Box<dyn Source>>,
        make_spec: MakeSpec,
        direct: Arc<dyn Engine>,
        preferences: Preferences,
        history: Arc<History>,
        lock: Option<PathBuf>,
    ) -> Self {
        let chosen = Mutex::new((preferences.clone(), direct.clone()));
        let mut read = Read::default();
        read.listings.resize_with(sources.len(), Part::default);
        read.machine.resize_with(sources.len(), Part::default);
        let (read, turn) = (Mutex::new(read), Mutex::default());
        let store = Self(Arc::new(Inner { sources, make_spec, chosen, direct, read, history, turn, lock }));
        store.prefer(preferences);
        store
    }

    /// What the user chose.
    pub fn preferences(&self) -> Preferences {
        self.0.chosen().0.clone()
    }

    /// Does as the user chose from now on. What is running goes on as it began.
    ///
    /// Changes go past a spec only where the user chose that, or where the machine has none and the user did not ask for
    /// one. A spec that can not be used is told of instead.
    pub fn prefer(&self, preferences: Preferences) {
        let engine = match preferences.engine {
            StoreEngine::Direct => self.0.direct.clone(),
            chosen => match (self.0.make_spec)(&preferences) {
                Ok(spec) => spec,
                Err(NoSpec::None(_)) if chosen == StoreEngine::Automatic => self.0.direct.clone(),
                Err(NoSpec::None(error) | NoSpec::Broken(error)) => Arc::new(Unavailable(error)),
            },
        };
        *self.0.chosen() = (preferences, engine);
    }

    /// The same, and writes it into the user's settings.
    pub fn save(&self, preferences: Preferences) -> Result<(), Error> {
        let failed = |error: &dyn std::fmt::Display| Error::failed("Settings", error);
        let file = user_file(|name| env::var_os(name)).ok_or_else(|| failed(&"there is no folder for them"))?;
        self.save_in(&file, preferences)
    }

    fn save_in(&self, file: &Path, preferences: Preferences) -> Result<(), Error> {
        // What the store does now can have been chosen only for a while.
        let saved = read_settings(file, None).0.store.clone();
        write_choice(file, &saved, &preferences)?;
        self.prefer(preferences);
        Ok(())
    }

    /// The sources that there are, once they were read.
    pub fn sources(&self) -> Vec<SourceInfo> {
        self.catalog().sources.clone()
    }

    /// What was read last. It is empty before [`Store::load`].
    pub fn catalog(&self) -> Arc<Catalog> {
        self.0.read().catalog.clone()
    }

    /// Tells of each new catalog: after a load, a refresh and a transaction.
    pub fn follow(&self) -> Receiver<Arc<Catalog>> {
        let (tell, told) = async_channel::unbounded();
        self.0.read().followers.push(tell);
        told
    }

    /// Reads everything that is on the disk. What could not be read is in [`Catalog::failed`], and the rest is there.
    pub async fn load(&self) -> Arc<Catalog> {
        let inner = self.0.clone();
        unblock(move || inner.load()).await
    }

    /// Has each source fetch its lists anew, and reads them.
    pub async fn refresh(&self) -> Arc<Catalog> {
        let inner = self.0.clone();
        unblock(move || {
            let failed = inner.each(|source| source.refresh().map(|()| Vec::<()>::new())).1;
            // One that can not be fetched can still be read.
            inner.read().unfetched = failed;
            inner.load()
        })
        .await
    }

    /// Searches the catalog, and asks the sources that have too much to list, and FormalSpec if it is in use. The catalog
    /// alone answers at once, with [`Catalog::search`].
    pub async fn search(&self, query: &str) -> (Vec<Arc<App>>, Vec<(String, Error)>) {
        let (inner, query) = (self.0.clone(), query.to_owned());
        unblock(move || {
            let spec = (!query.trim().is_empty()).then(|| inner.engine());
            let ((mut found, mut failed), of_spec) = std::thread::scope(|scope| {
                let of_spec = scope.spawn(|| spec.map_or(Ok(Vec::new()), |spec| spec.find(&query)));
                let found = inner.each(|source| source.find(&query));
                let lost = |_| Err(Error::failed("fspec", "it could not be asked"));
                (found, of_spec.join().unwrap_or_else(lost))
            });
            let of_spec = of_spec.unwrap_or_else(|error| {
                failed.push(("FormalSpec".into(), error));
                Vec::new()
            });
            let ids: Vec<_> = of_spec.iter().flat_map(|it| &it.app.offers).map(|offer| offer.id.clone()).collect();
            let known = inner.read().catalog.clone();
            // What a source lists says more, and is the entry that this one belongs to.
            found.extend(
                of_spec.into_iter().filter(|it| it.app.offers.iter().all(|it| known.with_same(&it.id).is_none())),
            );
            if found.is_empty() {
                return (with_offers(&known, known.search(&query), &ids), failed);
            }
            // An app that was found is one entry with what other sources have of it, so all of it is put together again.
            let listings: Vec<_> =
                inner.read().listings.iter().flat_map(|part| &part.what).cloned().chain(found).collect();
            let machine = inner.read_machine().0;
            let catalog = Catalog::new(inner.info(), listings, &machine);
            (with_offers(&catalog, catalog.search(&query), &ids), failed)
        })
        .await
    }

    /// Everything that can be newer, by name.
    pub fn updates(&self) -> Vec<Update> {
        updates(&self.catalog())
    }

    /// Which engine installs this. It is the same for everything, and [`Store::refusal`] says what it can not install.
    pub fn engine_for(&self, _offer: &OfferId) -> EngineKind {
        self.engine()
    }

    /// Which engine does everything. [`Store::prefer`] changes it.
    pub fn engine(&self) -> EngineKind {
        self.0.engine().kind()
    }

    /// Why this can not be installed, if it can not. Nothing else installs it then. It can wait.
    pub fn refusal(&self, offer: &OfferId) -> Option<Error> {
        self.0.engine().refusal(offer).map(|error| in_names(error, &self.catalog(), std::slice::from_ref(offer)))
    }

    /// What [`Store::install`] does with this in the engine that is in use: for whom it is installed, and where FormalSpec
    /// writes it. An error says why it would not be installed, also that nobody knows whether it already is. It asks
    /// FormalSpec, which takes a moment.
    pub fn scope(&self, offer: &OfferId) -> Result<Scope, Error> {
        if let Some(error) = self.0.unread(offer) {
            return Err(error);
        }
        let scope = self.0.engine().scope(offer);
        scope.map_err(|error| in_names(error, &self.catalog(), std::slice::from_ref(offer)))
    }

    /// Which of these installed apps [`Store::update`] would refuse, and why: with FormalSpec those that are not in the list
    /// of the store. The packages of a distribution are never among them for that, as they update as a whole. A FormalSpec
    /// that can not be used refuses all of them. It is asked once for all, which takes a moment.
    pub fn update_refusals(&self, offers: &[OfferId]) -> Vec<(OfferId, Error)> {
        let (refused, catalog) = (self.0.engine().update_refusals(offers), self.catalog());
        let named = |(id, error): (OfferId, Error)| {
            let error = in_names(error, &catalog, std::slice::from_ref(&id));
            (id, error)
        };
        refused.into_iter().map(named).collect()
    }

    /// What [`Store::remove`] does to an installed app. It asks FormalSpec, which takes a moment.
    pub fn removal(&self, offer: &Offer) -> Result<Removal, Error> {
        let removal = self.0.engine().removal(offer);
        removal.map_err(|error| in_names(error, &self.catalog(), std::slice::from_ref(&offer.id)))
    }

    /// Whether FormalSpec is installed and the machine has a spec, whatever the user chose.
    pub fn has_spec(&self) -> bool {
        (self.0.make_spec)(&self.preferences()).is_ok()
    }

    /// Whose list new entries go in: [`StoreList::Machine`] or [`StoreList::User`], also where the user chose neither. It
    /// can wait.
    pub fn spec_list(&self) -> Result<StoreList, Error> {
        Ok(match self.spec()?.place(None)?.reach {
            Reach::Machine => StoreList::Machine,
            Reach::User => StoreList::User,
        })
    }

    /// Whether the spec has this file for entries, named from the folder of the spec on. It can wait.
    pub fn spec_file_exists(&self, file: &str) -> Result<bool, Error> {
        Ok(self.spec()?.place(Some(file))?.exists)
    }

    /// Makes this file in the checkout of the spec, and the module that reads it. Committing both and loading the module is
    /// left to who writes the spec. It can wait.
    pub fn init_spec_file(&self, file: &str) -> Result<(), Error> {
        self.spec()?.init(file)
    }

    fn spec(&self) -> Result<Arc<dyn Engine>, Error> {
        (self.0.make_spec)(&self.preferences()).map_err(|(NoSpec::None(error) | NoSpec::Broken(error))| error)
    }

    /// Installs an app.
    pub fn install(&self, offer: &Offer) -> Transaction {
        let offer = offer.clone();
        self.run(Goal::There, vec![offer.id.clone()], move |engine, job, machine, _| {
            engine.refusal(&offer.id).map_or(Ok(()), Err)?;
            if offer.installed.is_none() && is_done_already(engine, machine, &offer)? {
                return Ok(());
            }
            engine.install(job, &offer)
        })
    }

    /// Removes an app, as [`Store::removal`] says.
    pub fn remove(&self, offer: &Offer) -> Transaction {
        let offer = offer.clone();
        self.run(Goal::Gone, vec![offer.id.clone()], move |engine, job, _, _| {
            // The spec can have changed since the app asked.
            let name = offer.id.name();
            match engine.removal(&offer)? {
                Removal::Direct | Removal::FormalSpec => engine.remove(job, &offer),
                Removal::Declared(file) => {
                    Err(Error::Unsupported(format!("{name} is declared in {file}, and has to be taken out there")))
                }
                Removal::Unmanaged => {
                    let why = "was installed outside of the spec, and FormalSpec removes only what is in it";
                    Err(Error::Unsupported(format!("{name} {why}")))
                }
            }
        })
    }

    /// Takes back the last installation or removal of an app: exactly what that changed comes and goes. It is refused where
    /// that is not possible any more, and always for an update.
    pub fn undo(&self, offer: &Offer) -> Transaction {
        let offer = offer.clone();
        self.run(Goal::Undo, vec![offer.id.clone()], move |engine, job, machine, record| {
            let record = record.ok_or_else(|| Error::Unsupported("there is nothing to undo".into()))?;
            // The offer is likely one from before the change.
            let same = || machine.iter().find(|on| on.id.is_same(&offer.id));
            let there = machine.iter().find(|on| on.id == offer.id).or_else(same);
            engine.undo(job, &Offer { installed: there.map(|on| on.installed.clone()), ..offer }, record)
        })
    }

    /// Updates these, and with one package of the distribution all of them. What is gone by the time that it is its turn
    /// stays gone.
    pub fn update(&self, offers: &[OfferId]) -> Transaction {
        let catalog = self.catalog();
        let offers: Vec<_> = offers.iter().filter_map(|id| Some(catalog.with_offer(id)?.1.clone())).collect();
        let ids = offers.iter().map(|offer| offer.id.clone()).collect();
        self.run(Goal::Newer, ids, move |engine, job, machine, _| {
            let was_empty = offers.is_empty();
            let (mut gone, mut left) = (Vec::new(), Vec::new());
            for offer in offers {
                // A copy in the other installation is another app, whatever became of it.
                match machine.iter().find(|on| on.id == offer.id).map(|on| &on.installed) {
                    None => gone.push(offer.id.name().to_owned()),
                    Some(now) if !now.update && offer.installed.as_ref().is_some_and(|was| is_other(was, now)) => {}
                    Some(_) => left.push(offer),
                }
            }
            if was_empty || !left.is_empty() {
                engine.update(job, &left)?;
            }
            if gone.is_empty() {
                return Ok(());
            }
            let are = if gone.len() == 1 { "is" } else { "are" };
            Err(Error::Unsupported(format!("{} {are} not installed any more", gone.join(", "))))
        })
    }

    fn run(
        &self,
        goal: Goal,
        offers: Vec<OfferId>,
        work: impl FnOnce(&dyn Engine, &Job, &[OnMachine], Option<&Record>) -> Result<(), Error> + Send + 'static,
    ) -> Transaction {
        let (inner, engine) = (self.0.clone(), self.0.engine());
        let catalog = self.catalog();
        Transaction::start(engine.kind(), move |job| {
            let _turn = inner.turn(job)?;
            let (kind, list, history) = (engine.kind(), engine.list(), &inner.history);
            // It can be the very same change, and whatever it does would count as done by this one.
            if program::is_left() || engine.is_at_work() {
                return Err(Error::Busy);
            }
            let (before, unread) = inner.read_machine();
            if let Some(error) = offers.iter().find_map(|offer| inner.unread_of(&unread, offer)) {
                return Err(error);
            }
            if unread.iter().all(Option::is_none) {
                history.recover(&before)?;
            }
            let undone = match offers.first().filter(|_| goal == Goal::Undo) {
                Some(offer) => {
                    let last = history.last(offer, kind, list.as_deref(), &before);
                    Some(last.map_err(|error| in_names(error, &catalog, &offers))?)
                }
                None => None,
            };
            history.begin(offers.clone(), kind, list, &before)?;
            let during = inner.clone();
            job.on_change(move || {
                if let Err(error) = during.history.settle(&during.read_machine().0, &|_| true, None) {
                    tracing::warn!("{error}");
                }
                during.publish();
            });
            let result = work(&*engine, job, &before, undone.as_ref());
            let result = result.map_err(|error| in_names(error, &catalog, &offers));
            // How the machine is says more than how a program ended, which can have been cut off when it had done its work.
            let (after, unread_after) = inner.read_machine();
            // Somebody else can have changed something in the meantime, above all while a question waited for its answer.
            let made = |change: &Change| match (engine.tells_what_it_changes(), kind) {
                (true, EngineKind::Direct) => job.made(change),
                (true, EngineKind::FormalSpec) => job.has_begun().then_some(true),
                (false, EngineKind::Direct) => offers.contains(&change.id).then_some(true),
                (false, EngineKind::FormalSpec) => Some(true),
            };
            let is_ours = |change: &Change| {
                let is_read = |unread: &&Vec<_>| inner.unread_of(unread, &change.id).is_none();
                [&unread, &unread_after].iter().all(is_read) && made(change).is_some()
            };
            let changes = history.settle(&after, &is_ours, None).unwrap_or_default();
            let is_certain = changes.iter().all(|change| made(change) == Some(true));
            let result = came_of(result, goal, kind, &offers, &changes, is_certain);
            let lost = offers.iter().find_map(|offer| inner.unread_of(&unread_after, offer));
            let result = match (result, lost) {
                (Err(error), Some(why))
                    if job.has_begun()
                        && !matches!(error, Error::Denied | Error::Unknown(_) | Error::Partly { .. }) =>
                {
                    Err(Error::Unknown(format!("{error}; {why}")))
                }
                (result, _) => result,
            };
            // What can be somebody else's work is not taken back.
            let is_written = job.commit_made().is_some() || job.has_reached() == Outcome::Recorded;
            let ended = Some((result.is_ok() && is_certain, is_written, job.commit_made()));
            let mut settled = history.settle(&after, &is_ours, ended).map(drop);
            if let Some(undone) = undone.filter(|_| result.is_ok()) {
                settled = settled.and(history.undone(&undone));
            }
            if let Err(error) = settled {
                tracing::warn!("{error}");
            }
            if job.has_moved_lists() {
                inner.load();
            } else {
                inner.publish();
            }
            result
        })
    }
}

/// Whether an app came to the machine, for whom it would be installed, since the user was asked. An install that nobody heard
/// of again can have ended after all, and it is not sent twice, also not while nobody can say whose app it is.
fn is_done_already(engine: &dyn Engine, machine: &[OnMachine], offer: &Offer) -> Result<bool, Error> {
    // FormalSpec installs for the machine, whichever installation the offer is from. A copy that the user has besides says
    // nothing of that one.
    let is_it = |on: &&OnMachine| match engine.kind() {
        EngineKind::FormalSpec => on.installed.reach == Reach::Machine && on.id.is_same(&offer.id),
        EngineKind::Direct => on.id == offer.id,
    };
    // Every package of the AUR is one of the package manager too.
    let is_of_aur = |on: &OnMachine| on.id.source == SourceId::Aur && on.id.reference == offer.id.reference;
    if offer.id.source == SourceId::Distro && machine.iter().any(is_of_aur) {
        return Ok(false);
    }
    let Some(on) = machine.iter().filter(|on| !on.installed.needed).find(is_it) else { return Ok(false) };
    let there = Offer { id: on.id.clone(), installed: Some(on.installed.clone()), ..offer.clone() };
    Ok(matches!(engine.removal(&there)?, Removal::Direct | Removal::FormalSpec))
}

fn is_other(was: &Installed, now: &Installed) -> bool {
    (&was.version, &was.commit) != (&now.version, &now.commit)
}

/// What a transaction came to, by what it changed.
fn came_of(
    result: Result<(), Error>,
    goal: Goal,
    engine: EngineKind,
    offers: &[OfferId],
    changes: &[Change],
    is_certain: bool,
) -> Result<(), Error> {
    let Err(error) = result else { return Ok(()) };
    let is_done =
        |offer: &OfferId| changes.iter().any(|it| it.id == *offer && it.after.is_some() == (goal != Goal::Gone));
    // An upgrade of the distribution is more than the packages that it was asked for.
    let is_whole = goal == Goal::Newer && offers.iter().any(|offer| offer.source == SourceId::Distro);
    // FormalSpec says itself how it ended, and a machine that is changed is only half of its work.
    let is_told =
        engine == EngineKind::Direct && goal != Goal::Undo && !is_whole && !matches!(error, Error::Unknown(_));
    if is_told && is_certain && !offers.is_empty() && offers.iter().all(is_done) {
        return Ok(());
    }
    if changes.is_empty() || matches!(error, Error::Partly { .. }) {
        return Err(error);
    }
    let mut done: Vec<_> = changes.iter().map(|change| change.id.name().to_owned()).collect();
    done.dedup();
    Err(Error::Partly { done, error: Box::new(error) })
}

/// Puts the entries with these offers behind the ones that were found, where they are not among them.
fn with_offers(catalog: &Catalog, mut found: Vec<Arc<App>>, ids: &[OfferId]) -> Vec<Arc<App>> {
    for (app, _) in ids.iter().filter_map(|id| catalog.with_same(id)) {
        if !found.iter().any(|there| there.id == app.id) {
            found.push(app.clone());
        }
    }
    found
}

/// What a catalog has something newer for.
pub fn updates(catalog: &Catalog) -> Vec<Update> {
    let mut seen = Vec::new();
    let mut updates = Vec::new();
    for app in catalog.installed() {
        for offer in app.offers.iter().filter(|offer| offer.has_update()) {
            // One package can have several apps in it.
            if seen.contains(&&offer.id) {
                continue;
            }
            seen.push(&offer.id);
            updates.push(Update {
                app: app.id.clone(),
                offer: offer.id.clone(),
                name: app.name.clone(),
                icon: app.icon.clone(),
                from: offer.installed.as_ref().and_then(|installed| installed.version.clone()),
                to: offer.version.clone(),
                download_size: offer.download_size,
                together: offer.id.source == SourceId::Distro,
                releases: app.releases.clone(),
            });
        }
    }
    updates
}

impl Inner {
    fn read(&self) -> MutexGuard<'_, Read> {
        self.read.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn chosen(&self) -> MutexGuard<'_, (Preferences, Arc<dyn Engine>)> {
        self.chosen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn engine(&self) -> Arc<dyn Engine> {
        self.chosen().1.clone()
    }

    fn info(&self) -> Vec<SourceInfo> {
        self.sources.iter().flat_map(|source| source.info()).collect()
    }

    /// Waits until no other transaction runs, here or in another process.
    fn turn(&self, job: &Job) -> Result<(MutexGuard<'_, ()>, Option<File>), Error> {
        let turn = job.wait_for(|| Ok(self.turn.try_lock().ok()))?;
        let Some(lock) = &self.lock else { return Ok((turn, None)) };
        let failed = |error: std::io::Error| Error::failed("dwerg-store", error);
        fs::create_dir_all(lock.parent().unwrap_or(lock)).map_err(failed)?;
        let file = File::options().create(true).append(true).open(lock).map_err(failed)?;
        job.wait_for(|| match file.try_lock() {
            Ok(()) => Ok(Some(())),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(failed(error)),
        })?;
        Ok((turn, Some(file)))
    }

    /// Asks all sources at the same time. There is an answer for each, in their order.
    fn all<T: Send>(&self, ask: impl Fn(&dyn Source) -> Result<T, Error> + Sync) -> Vec<Result<T, Error>> {
        let ask = &ask;
        std::thread::scope(|scope| {
            let threads: Vec<_> = self.sources.iter().map(|source| scope.spawn(move || ask(&**source))).collect();
            let lost = |_| Err(Error::failed("dwerg-store", "a source could not be read"));
            threads.into_iter().map(|thread| thread.join().unwrap_or_else(lost)).collect()
        })
    }

    /// The same, all in one, with the names of those that could not answer.
    fn each<T: Send>(
        &self,
        ask: impl Fn(&dyn Source) -> Result<Vec<T>, Error> + Sync,
    ) -> (Vec<T>, Vec<(String, Error)>) {
        let (mut all, mut failed) = (Vec::new(), Vec::new());
        for (at, answer) in self.all(ask).into_iter().enumerate() {
            match answer {
                Ok(some) => all.extend(some),
                Err(error) => failed.push(self.failure(at, error)),
            }
        }
        (all, failed)
    }

    fn failure(&self, at: usize, error: Error) -> (String, Error) {
        let name = self.sources[at].info().first().map(|info| info.name.clone()).unwrap_or_default();
        tracing::warn!("{name}: {error}");
        (name, error)
    }

    fn load(&self) -> Arc<Catalog> {
        let ticket = self.read().ticket();
        let answers = self.all(|source| Ok((source.list()?, source.troubles())));
        let answers = answers.into_iter().enumerate().map(|(at, answer)| match answer {
            Ok((new, troubles)) => {
                let info = if troubles.is_empty() { Vec::new() } else { self.sources[at].info() };
                let ids: Vec<_> = info.into_iter().map(|info| info.id).collect();
                (Some((new, ids)), troubles.into_iter().map(|error| self.failure(at, error)).collect())
            }
            Err(error) => (None, vec![self.failure(at, error)]),
        });
        let answers: Vec<(_, Vec<_>)> = answers.collect();
        let mut read = self.read();
        for (part, (new, failed)) in read.listings.iter_mut().zip(answers) {
            if part.ticket > ticket {
                continue;
            }
            part.ticket = ticket;
            if let Some((mut new, ids)) = new {
                if !failed.is_empty() {
                    // The part that is still good is new, and the rest is what it was.
                    let is_new =
                        |id: &SourceId| new.iter().any(|it| it.app.offers.iter().any(|it| it.id.source == *id));
                    let old: Vec<_> = ids.into_iter().filter(|id| !is_new(id)).collect();
                    let is_old = |it: &Listing| it.app.offers.iter().any(|offer| old.contains(&offer.id.source));
                    new.extend(part.what.drain(..).filter(is_old));
                }
                part.what = new;
            }
            part.failed = failed;
        }
        drop(read);
        self.read_machine();
        self.publish()
    }

    /// Reads what is on the machine. The second has for each source why it could not say it: what there is of that one is
    /// how it was before.
    fn read_machine(&self) -> (Vec<OnMachine>, Vec<Option<Error>>) {
        let ticket = self.read().ticket();
        let answers = self.all(|source| source.inventory());
        let answers = answers.into_iter().enumerate().map(|(at, answer)| match answer {
            Ok(Inventory { on, doubts, keeps }) => {
                (Ok((on, keeps)), doubts.into_iter().map(|error| self.failure(at, error)).collect())
            }
            Err(error) => (Err(error.clone()), vec![self.failure(at, error)]),
        });
        let answers: Vec<(_, Vec<_>)> = answers.collect();
        let mut read = self.read();
        for (part, (answer, failed)) in read.machine.iter_mut().zip(answers) {
            if part.ticket > ticket {
                continue;
            }
            part.ticket = ticket;
            part.failed = failed;
            match answer {
                Ok((mut on, keeps)) => {
                    if let Some(keeps) = keeps {
                        on.extend(part.what.drain(..).filter(keeps));
                    }
                    (part.what, part.unread) = (on, None);
                }
                Err(error) => part.unread = Some(error),
            }
        }
        let machine = read.machine.iter().flat_map(|part| &part.what).cloned().collect();
        (machine, read.machine.iter().map(|part| part.unread.clone()).collect())
    }

    /// Why it is not known whether this is installed, by what [`Inner::read_machine`] says.
    fn unread_of(&self, unread: &[Option<Error>], offer: &OfferId) -> Option<Error> {
        if unread.iter().all(Option::is_none) {
            return None;
        }
        self.sources.iter().zip(unread).filter(|(source, _)| source.has(&offer.source)).find_map(|(_, why)| why.clone())
    }

    /// The same, by what was read last.
    fn unread(&self, offer: &OfferId) -> Option<Error> {
        let unread: Vec<_> = self.read().machine.iter().map(|part| part.unread.clone()).collect();
        self.unread_of(&unread, offer)
    }

    /// Makes a new catalog of what was read last, and tells of it. One that began later stays.
    fn publish(&self) -> Arc<Catalog> {
        let ticket = self.read().ticket();
        let (listings, machine) = {
            let read = self.read();
            let listings = read.listings.iter().flat_map(|part| &part.what).cloned().collect();
            (listings, read.machine.iter().flat_map(|part| &part.what).cloned().collect::<Vec<_>>())
        };
        let mut catalog = Catalog::new(self.info(), listings, &machine);
        if let Err(error) = self.engine().ready() {
            tracing::warn!("FormalSpec: {error}");
            catalog.failed.push(("FormalSpec".into(), error));
        }
        let mut read = self.read();
        if read.published > ticket {
            return read.catalog.clone();
        }
        read.published = ticket;
        let of_lists = read.listings.iter().flat_map(|part| &part.failed);
        for failure in of_lists.chain(read.machine.iter().flat_map(|part| &part.failed)) {
            if !catalog.failed.contains(failure) {
                catalog.failed.push(failure.clone());
            }
        }
        for failure in &read.unfetched {
            if !catalog.failed.iter().any(|(name, _)| *name == failure.0) {
                catalog.failed.push(failure.clone());
            }
        }
        read.catalog = Arc::new(catalog);
        let catalog = read.catalog.clone();
        read.followers.retain(|follower| follower.try_send(catalog.clone()).is_ok());
        catalog
    }
}

/// Tells of these Flatpaks by the names that the catalog has, where the text has their ids. What is a part of something
/// longer, like the id of an entry in the spec, stays, as somebody can have to look for exactly that.
fn in_names(error: Error, catalog: &Catalog, offers: &[OfferId]) -> Error {
    let named = |mut text: String| {
        for id in offers.iter().filter(|id| matches!(id.source, SourceId::Flatpak(_))) {
            if let Some((app, _)) = catalog.with_same(id).filter(|(app, _)| !app.name.is_empty()) {
                text = instead(&text, id.name(), &app.name);
            }
        }
        text
    };
    match error {
        Error::NotFound(what) => match offers.iter().find(|id| id.reference == what) {
            Some(id) => Error::NotFound(named(id.name().to_owned())),
            None => Error::NotFound(named(what)),
        },
        Error::Unknown(why) => Error::Unknown(named(why)),
        Error::Unsupported(why) => Error::Unsupported(named(why)),
        Error::Spec(why) => Error::Spec(named(why)),
        Error::Unapproved(why) => Error::Unapproved(named(why)),
        error => error,
    }
}

/// A text with another word for one, wherever that is a word by itself.
fn instead(text: &str, word: &str, by: &str) -> String {
    let is_letter = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '/');
    let (mut new, mut from) = (String::new(), 0);
    for (at, _) in text.match_indices(word) {
        let end = at + word.len();
        let mut after = text[end..].chars();
        let goes_on = match after.next() {
            // The end of a sentence, or one more part of an id.
            Some('.') => after.next().is_some_and(is_letter),
            next => next.is_some_and(is_letter),
        };
        if !goes_on && !text[..at].ends_with(|c| is_letter(c) || matches!(c, '.' | ':')) {
            new.push_str(&text[from..at]);
            new.push_str(by);
            from = end;
        }
    }
    new + &text[from..]
}

/// Writes what is different into the user's settings, all of it at once: a process can end between two writes, and half of a
/// choice is another one.
fn write_choice(file: &Path, before: &Preferences, now: &Preferences) -> Result<(), Error> {
    let failed = |error: &dyn std::fmt::Display| Error::failed("Settings", error);
    let value = |of: Result<Value, _>| of.map_err(|error| failed(&error));
    let spec_file = now.spec_file.as_ref().map(|file| Value::from(file.as_str()));
    let changes = [
        ("engine", before.engine != now.engine, Some(value(Value::try_from(now.engine))?)),
        ("spec-list", before.spec_list != now.spec_list, Some(value(Value::try_from(now.spec_list))?)),
        ("spec-file", before.spec_file != now.spec_file, spec_file),
    ];
    let changes: Vec<_> = changes.into_iter().filter(|(_, is_other, _)| *is_other).collect();
    if changes.is_empty() {
        return Ok(());
    }
    let change = |said: Option<Value>| {
        // Without a section of the user's own this is what a configuration manager declares, which is not the user's choice.
        let own = said.filter(|_| *read_settings(file, None).0.origin("store") == Origin::User);
        let is_there = own.is_some();
        let mut section = own.and_then(|own| own.as_table().cloned()).unwrap_or_default();
        for (key, _, value) in &changes {
            match value {
                Some(value) => section.insert((*key).into(), value.clone()),
                None => section.remove(*key),
            };
        }
        (is_there || !section.is_empty()).then_some(Value::Table(section))
    };
    write(file, "store", change).map(drop).map_err(|error| failed(&error))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    #[test]
    fn a_choice_is_saved_whole_and_nobody_ever_reads_a_half_of_it() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        let old = "# mine\n[store]\n# by hand\nengine = \"direct\"\n\n[motion]\n";
        fs::write(&file, old).unwrap();
        let before = read_settings(&file, None).0.store.clone();
        let now = Preferences {
            engine: StoreEngine::FormalSpec,
            spec_file: Some("hosts/desk/apps.star".into()),
            spec_list: StoreList::User,
        };
        let is_over = AtomicBool::new(false);
        let seen = std::thread::scope(|scope| {
            let reader = scope.spawn(|| {
                let mut seen = Vec::new();
                while !is_over.load(Ordering::Acquire) {
                    let text = fs::read_to_string(&file).unwrap();
                    if seen.last() != Some(&text) {
                        seen.push(text);
                    }
                }
                seen
            });
            let saved = write_choice(&file, &before, &now);
            is_over.store(true, Ordering::Release);
            saved.unwrap();
            reader.join().unwrap()
        });
        let new = fs::read_to_string(&file).unwrap();
        assert!(seen.iter().all(|text| *text == old || *text == new), "{seen:?}");
        assert_eq!(read_settings(&file, None).0.store, now);
        assert!(new.contains("# mine") && new.contains("# by hand") && new.contains("[motion]"), "{new}");

        write_choice(&file, &now, &Preferences { spec_file: None, ..now.clone() }).unwrap();
        assert_eq!(read_settings(&file, None).0.store, Preferences { spec_file: None, ..now });
    }

    #[test]
    fn a_choice_that_was_tried_before_is_still_saved() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        let store = fake::store(fake::Behaviour::default());
        let direct = Preferences { engine: StoreEngine::Direct, ..Preferences::default() };
        store.prefer(direct.clone());
        store.save_in(&file, direct.clone()).unwrap();
        assert_eq!(read_settings(&file, None).0.store, direct);
        store.prefer(Preferences::default());
        store.save_in(&file, direct.clone()).unwrap();
        assert_eq!((read_settings(&file, None).0.store.clone(), store.preferences()), (direct.clone(), direct));
    }

    #[test]
    fn a_first_choice_makes_the_file_with_nothing_but_that() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("dwerg/settings.toml");
        let direct = Preferences { engine: StoreEngine::Direct, ..Preferences::default() };
        write_choice(&file, &direct, &direct).unwrap();
        assert!(!file.exists(), "nothing was chosen");
        write_choice(&file, &Preferences::default(), &direct).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains("engine") && !text.contains("spec"), "{text}");
    }

    #[test]
    fn an_id_becomes_a_name_only_where_it_is_a_word() {
        let of = |text: &str| instead(text, "org.a.B", "Boxes");
        assert_eq!(of("org.a.B is here"), "Boxes is here");
        assert_eq!(of("no org.a.B, (org.a.B) or org.a.B."), "no Boxes, (Boxes) or Boxes.");
        for stays in ["flatpak:org.a.B", "org.a.B/x86_64/stable", "org.a.B.Devel", "org.a.Bee", "x.org.a.B", "none"] {
            assert_eq!(of(stays), stays);
        }
    }
}
