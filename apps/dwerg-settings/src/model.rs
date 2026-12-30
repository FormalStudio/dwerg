//! The settings as the pages show them: what the file says, and over it what has been changed here and is on its way.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use async_channel::{Receiver, Sender};
use dwerg_services::{
    audio::{self, Way, Wish},
    machine::{Ask, Told, network::Failure},
};
use dwerg_settings::{
    Display, Mistake, Monitor, Origin, Record, SaidOf, Settings, Watch, is_read_only, of_monitors, records,
    session_beside, value_in,
};
use dwerg_ui::{fingerprint::Progress, style::Style};
use nd::prelude::*;
use toml::{Table, Value};

use crate::{
    Output, Program,
    appearance::is_wallpaper,
    battery_data::Battery,
    fingers,
    machine::{self, Machine, Request, Voice},
    outputs,
    reader::{self, End, Hint, Order, Orders, Reader, Step},
    session,
    shares::{self, Share},
    shortcuts::Bindings,
    writer::{Arranged, Asked, TIME, Writer},
};

/// What the threads beside the one that draws have to say.
#[derive(Debug)]
pub enum News {
    /// A scan of the wallpaper folder, with its request number.
    Wallpapers(u64, Result<Vec<PathBuf>, String>),
    /// Charge, health and history for the system battery.
    Battery(Option<Battery>),
    /// The file says something else now.
    Read {
        /// When the watcher began reading this snapshot.
        started: Instant,
        /// What is in effect.
        settings: Box<Settings>,
        /// What is wrong in it.
        mistakes: Vec<Mistake>,
        /// Whether it can not be written.
        read_only: bool,
    },
    /// A change is in the file, or is refused with an error.
    Written {
        /// Its key.
        key: String,
        /// Which change of that key.
        number: u64,
        /// What the file says of the key now, or why it is not written.
        result: Result<Option<Value>, String>,
        /// Whether that is because nothing can be written.
        read_only: bool,
    },
    /// These are the displays that are connected.
    Outputs(Vec<Output>),
    /// What displays are to have of their own is in the file, or is not for this reason.
    Arranged(Option<String>),
    /// Displays wait for somebody to say that they can be seen, or have gone back.
    Asks(Option<Asked>),
    /// A service says this of the machine.
    Told(Told),
    /// What the machine was asked with this number is done, or is not.
    Done(u64, Result<Option<Told>, Failure>),
    /// PipeWire says this.
    Sound(audio::Event),
    /// This is the reader of fingerprints, if there is one.
    Reader(Option<Reader>),
    /// What the reader says to the finger that is added with this number.
    Adding(u64, Step),
    /// A finger is no longer in the reader, or is for this reason.
    Removed(String, Option<End>),
    /// These apps may record the screen without asking.
    Shares(Vec<Share>),
    /// This one still may, by its id, though it was to ask again.
    StillShares(String),
    /// What was kept of the session is thrown away, or is not for this reason.
    Forgotten(Result<(), String>),
}

/// A finger that is being added.
#[derive(Clone, Debug, Default)]
pub struct Adding {
    number: u64,
    /// Its name.
    pub finger: String,
    /// Whether the reader waits for it.
    pub has_begun: bool,
    /// How often it is to be seen, if the reader knows that.
    pub touches: Option<u32>,
    /// How often it was seen.
    pub seen: u32,
    /// What helps after the last touch, if that was no good.
    pub hint: Option<Hint>,
    /// Whether the reader looks at a finger.
    pub is_reading: bool,
    /// Whether it has seen the finger that is still there.
    pub is_to_lift: bool,
    /// How it ended.
    pub end: Option<End>,
    /// How much of it is done, as it is drawn. It is all only once it is saved.
    pub progress: Progress,
    is_touched: bool,
}

impl Adding {
    fn hear(&mut self, step: Step, style: &Style) {
        match step {
            Step::Begins(touches) => {
                (self.has_begun, self.touches) = (true, touches);
                self.progress.accept(self.seen, touches, style);
            }
            Step::Touched(is_there) => {
                (self.is_touched, self.is_reading) = (is_there, is_there);
                self.is_to_lift &= is_there;
            }
            Step::Seen => {
                self.seen += 1;
                // A touch can be told of before how many there are to be.
                if self.has_begun {
                    self.progress.accept(self.seen, self.touches, style);
                }
                (self.hint, self.is_reading, self.is_to_lift) = (None, false, self.is_touched);
            }
            Step::Missed(hint) => (self.hint, self.is_reading, self.is_to_lift) = (Some(hint), false, false),
            Step::Ended(end) => {
                (self.end, self.is_reading) = (Some(end), false);
                if end == End::Added {
                    self.progress.complete(style);
                }
            }
        }
    }
}

/// A change made here that the settings do not have yet.
#[derive(Debug)]
struct Change {
    number: u64,
    value: Option<Value>,
    written: bool,
}

/// A change that is not in the file.
#[derive(Debug)]
struct Refused {
    error: String,
    /// What it was to be, unless it was nothing that can be tried again.
    value: Option<Option<Value>>,
}

/// The settings and what the pages need to change them.
pub struct Model {
    file: PathBuf,
    /// Where the windows of a session are kept.
    session: Option<PathBuf>,
    /// What came of the wish to throw that away.
    session_forgotten: Option<Result<(), String>>,
    settings: Settings,
    table: Table,
    mistakes: Vec<Mistake>,
    read_only: bool,
    changes: BTreeMap<String, Change>,
    refused: BTreeMap<String, Refused>,
    pub(crate) gallery: crate::gallery::Gallery,
    pub(crate) wallpapers: BTreeMap<&'static str, PathBuf>,
    /// Pictures that can not be shown.
    unseen: BTreeSet<PathBuf>,
    last: u64,
    outputs: Vec<Output>,
    /// What displays are to have, until that is read.
    arranged: SaidOf,
    /// Why the last of that is not written.
    not_arranged: Option<String>,
    asks: Option<Asked>,
    /// The last question that was answered.
    answered: u64,
    reader: Option<Reader>,
    adding: Option<Adding>,
    /// The finger that is being removed.
    removing: Option<String>,
    not_removed: Option<(String, End)>,
    fingers: Option<Orders>,
    /// The apps that are installed, once they are read.
    programs: Option<Vec<Program>>,
    providers: Option<Vec<(String, bool)>>,
    shares: Vec<Share>,
    still_shares: Option<String>,
    forgets: Option<Sender<shares::Order>>,
    machine: Machine,
    pub(crate) adaptive: crate::headphones::Drafts,
    battery: Option<Battery>,
    pub(crate) care: crate::battery::Care,
    pub(crate) software: crate::updates::Software,
    bindings: Bindings,
    writer: Arc<Writer>,
    _watch: Option<Watch>,
}

impl Model {
    /// Reads the file and follows it. What the receiver gets is for [`Model::hear`].
    pub fn open(file: &Path, kept: Option<PathBuf>) -> (Self, Receiver<News>) {
        Self::open_for(file, kept, TIME)
    }

    /// The same, where displays wait so long for an answer.
    pub fn open_for(file: &Path, kept: Option<PathBuf>, time: Duration) -> (Self, Receiver<News>) {
        let (sender, news) = async_channel::unbounded();
        let session = kept.as_deref().map(session_beside);
        let writer = Arc::new(Writer::start(file, kept.clone(), sender.clone(), time));
        let (to, of) = (sender, file.to_owned());
        let changed = move |started, settings, mistakes| {
            let read_only = is_read_only(&of);
            to.send_blocking(News::Read { started, settings: Box::new(settings), mistakes, read_only }).ok();
        };
        let (settings, mistakes, watch) = Watch::start_timed(file, kept, changed);
        let watch = watch.inspect_err(|error| tracing::error!("{} is not followed: {error}", file.display())).ok();
        let mut model = Self {
            file: file.to_owned(),
            session,
            session_forgotten: None,
            table: settings.table(),
            settings,
            mistakes,
            read_only: is_read_only(file),
            changes: BTreeMap::new(),
            refused: BTreeMap::new(),
            gallery: Default::default(),
            wallpapers: BTreeMap::new(),
            unseen: BTreeSet::new(),
            last: 0,
            outputs: Vec::new(),
            arranged: SaidOf::new(),
            not_arranged: None,
            asks: None,
            answered: 0,
            reader: None,
            adding: None,
            removing: None,
            not_removed: None,
            fingers: None,
            programs: None,
            providers: None,
            shares: Vec::new(),
            still_shares: None,
            forgets: None,
            machine: Machine::default(),
            adaptive: Default::default(),
            battery: None,
            care: Default::default(),
            software: Default::default(),
            bindings: Bindings::default(),
            writer,
            _watch: watch,
        };
        model.bindings = Bindings::of(&model);
        (model, news)
    }

    /// The thread that writes, to wait for at the end.
    pub(crate) fn writer(&self) -> Arc<Writer> {
        self.writer.clone()
    }

    /// Has what is kept of the session thrown away. [`News::Forgotten`] says what came of it.
    pub(crate) fn forget_session(&mut self, cx: &mut Context<Self>) {
        self.session_forgotten = None;
        session::forget_saved(self.session.clone(), self.writer.news());
        cx.notify();
    }

    pub(crate) fn session_forgotten(&self) -> Option<&Result<(), String>> {
        self.session_forgotten.as_ref()
    }

    /// Takes what a thread says.
    pub fn hear(&mut self, news: News, cx: &mut Context<Self>) {
        let is_of_the_file = matches!(news, News::Read { .. } | News::Written { .. });
        if let News::Done(number, Ok(_)) = &news
            && let Some(address) = self.machine.pairing_changed(*number)
        {
            crate::bluetooth::auto_connect(self, address, false, cx);
        }
        if let News::Told(Told::Bluetooth(radio)) = &news {
            for nearby in &radio.near {
                // A missing device can mean the adapter went away. A paired device now reported as unpaired is definitive.
                if self
                    .machine
                    .known()
                    .bluetooth
                    .devices
                    .iter()
                    .any(|d| d.path == nearby.path && d.address == nearby.address)
                {
                    crate::bluetooth::auto_connect(self, nearby.address.to_string(), false, cx);
                }
            }
        }
        self.take(news, cx);
        if is_of_the_file {
            self.scan_wallpapers(false);
            self.bindings = Bindings::of(self);
        }
        cx.notify();
    }

    fn take(&mut self, news: News, cx: &App) {
        match news {
            News::Read { started, settings, mistakes, read_only } => {
                // What was refused may be possible after somebody else has changed the file.
                if self.changes.values().all(|change| !change.written) {
                    self.refused.clear();
                }
                self.changes.retain(|_, change| !change.written);
                if !self.arranged.is_empty() && self.writer.displays_written_before(started) {
                    self.arranged.clear();
                }
                self.table = settings.table();
                (self.settings, self.mistakes, self.read_only) = (*settings, mistakes, read_only);
            }
            News::Written { key, number, result, read_only } => {
                self.read_only |= read_only;
                let Some(change) = self.changes.get_mut(&key).filter(|change| change.number == number) else { return };
                match result {
                    Ok(value) => {
                        let is_read = match &value {
                            Some(value) => value_in(&self.table, &key).is_some_and(|read| is_same(read, value)),
                            None => *self.settings.origin(&key) != Origin::User,
                        };
                        // Somebody else can have a part in what is written.
                        (change.value, change.written) = (value, true);
                        if is_read {
                            self.changes.remove(&key);
                        }
                    }
                    Err(error) => {
                        let value = self.changes.remove(&key).map(|change| change.value);
                        self.refused.insert(key, Refused { error, value });
                    }
                }
            }
            News::Forgotten(result) => self.session_forgotten = Some(result),
            News::Outputs(outputs) => {
                if self.outputs.iter().map(|o| &o.monitor).ne(outputs.iter().map(|o| &o.monitor)) {
                    self.arranged.clear();
                }
                self.outputs = outputs;
            }
            News::Arranged(error) => {
                if error.is_some() {
                    self.arranged.clear();
                }
                self.not_arranged = error;
            }
            News::Asks(asked) => {
                if asked.is_none() {
                    // The file can be as it was before anybody has read it.
                    self.arranged.clear();
                }
                self.asks = asked.filter(|asked| asked.id > self.answered);
            }
            News::Wallpapers(scan, files) => self.gallery.loaded(scan, files),
            News::Battery(battery) => self.battery = battery,
            News::Told(told) => {
                if let Told::Headphones(sets) = &told {
                    self.adaptive.retain(sets);
                }
                self.machine.hear(told);
            }
            News::Done(number, done) => self.machine.done(number, done),
            News::Sound(event) => self.machine.hear_sound(event),
            News::Reader(reader) => self.reader = reader,
            News::Shares(shares) => self.shares = shares,
            News::StillShares(id) => self.still_shares = Some(id),
            News::Adding(number, step) => {
                let Some(adding) = self.adding.as_mut().filter(|adding| adding.number == number) else { return };
                adding.hear(step, &fingers::style(cx.reduce_motion()));
            }
            News::Removed(finger, error) => {
                self.removing = None;
                self.not_removed = error.map(|error| (finger, error));
            }
        }
    }

    /// Hears of the displays from now on.
    pub(crate) fn follow_outputs(&self) {
        outputs::follow(self.writer.news());
    }

    /// The displays that are connected.
    pub fn outputs(&self) -> &[Output] {
        &self.outputs
    }

    /// Charge, health and history, once UPower has reported a system battery.
    pub fn battery(&self) -> Option<&Battery> {
        self.battery.as_ref()
    }

    /// The networks, Bluetooth and sound.
    pub fn machine(&self) -> &Machine {
        &self.machine
    }

    /// What the pages ask of the machine from now on, for whoever does it.
    pub fn requests(&mut self) -> Receiver<Request> {
        self.machine.requests()
    }

    /// Follows the services of the machine from now on, and has them do what is asked.
    pub(crate) fn follow_services(&mut self) {
        let requests = self.requests();
        machine::follow(requests, self.writer.news());
    }

    /// Has the machine do something.
    pub fn ask(&mut self, ask: Ask, cx: &mut Context<Self>) {
        self.machine.ask(ask);
        cx.notify();
    }

    /// Forgets what the machine did not do.
    pub fn forget_refused(&mut self, cx: &mut Context<Self>) {
        self.machine.forget_refused();
        cx.notify();
    }

    /// Changes how loud something is.
    pub fn change_volume(&mut self, voice: Voice, wish: Wish, most: f64, cx: &mut Context<Self>) {
        self.machine.change(voice, wish, most);
        cx.notify();
    }

    /// Has the sound go to a device, or come from it.
    pub fn use_device(&mut self, way: Way, id: u32, cx: &mut Context<Self>) {
        self.machine.use_device(way, id);
        cx.notify();
    }

    /// Hears of the apps that may record the screen from now on.
    pub fn follow_shares(&mut self) {
        self.forgets = Some(shares::follow(self.writer.news()));
    }

    /// The apps that may record the screen without asking.
    pub fn shares(&self) -> &[Share] {
        &self.shares
    }

    /// The one that still may though it was to ask again, by its id.
    pub(crate) fn still_shares(&self) -> Option<&str> {
        self.still_shares.as_deref()
    }

    /// Has an app ask again.
    pub(crate) fn forget_share(&mut self, id: &str, cx: &mut Context<Self>) {
        self.still_shares = None;
        if let Some(forgets) = &self.forgets {
            forgets.try_send(shares::Order::Forget(id.to_owned())).ok();
        }
        cx.notify();
    }

    /// Hears of the reader of fingerprints from now on.
    pub fn follow_reader(&mut self) {
        self.fingers = Some(reader::follow(self.writer.news()));
    }

    /// Looks whether the reader and its fingers are still the same.
    pub fn look_for_reader(&self) {
        // The thread looks by itself after it has added one.
        if self.adding.is_none() {
            self.order(Order::Look);
        }
    }

    fn order(&self, order: Order) {
        if let Some(fingers) = &self.fingers {
            fingers.send(order);
        }
    }

    /// The reader of fingerprints, if there is one.
    pub fn reader(&self) -> Option<&Reader> {
        self.reader.as_ref()
    }

    /// The finger that is being added.
    pub fn adding(&self) -> Option<&Adding> {
        self.adding.as_ref()
    }

    /// Adds a finger, from the start.
    pub fn add_finger(&mut self, finger: &str, cx: &mut Context<Self>) {
        self.last += 1;
        self.not_removed = None;
        self.adding = Some(Adding { number: self.last, finger: finger.to_owned(), ..Adding::default() });
        self.order(Order::Add(self.last, finger.to_owned()));
        cx.notify();
    }

    /// Adds it no longer.
    pub fn stop_adding(&mut self, cx: &mut Context<Self>) {
        if self.adding.take().is_some() {
            self.order(Order::Stop);
            cx.notify();
        }
    }

    /// Removes a finger.
    pub fn remove_finger(&mut self, finger: &str, cx: &mut Context<Self>) {
        (self.removing, self.not_removed) = (Some(finger.to_owned()), None);
        self.order(Order::Remove(finger.to_owned()));
        cx.notify();
    }

    /// Whether a finger is being removed.
    pub fn is_removing(&self, finger: &str) -> bool {
        self.removing.as_deref() == Some(finger)
    }

    /// The last finger that was to be removed and is still there, and why.
    pub fn not_removed(&self) -> Option<&(String, End)> {
        self.not_removed.as_ref()
    }

    fn monitors(&self) -> Vec<Monitor> {
        self.outputs.iter().map(|output| output.monitor.clone()).collect()
    }

    /// What each of them has of its own, with what is on its way into the file.
    pub fn displays(&self) -> Vec<Display> {
        let of = of_monitors(&self.settings.display, &self.monitors());
        let all = of.into_iter().map(|one| one.map(|one| self.settings.display[one].clone()).unwrap_or_default());
        let with = |(at, display): (usize, Display)| {
            let new = self.arranged.iter().filter(|(of, _)| *of == at).flat_map(|(_, values)| values);
            crate::displays::with(&display, new)
        };
        all.enumerate().map(with).collect()
    }

    /// Gives displays something of their own, or takes it away. With `asks` they go back to what they had when nobody says
    /// in time that they can be seen.
    pub fn arrange(&mut self, values: SaidOf, asks: bool, cx: &mut Context<Self>) {
        self.not_arranged = None;
        self.writer.arrange(Arranged { monitors: self.monitors(), values: values.clone(), asks });
        self.arranged.extend(values);
        cx.notify();
    }

    /// What a list has, as it is written.
    pub fn entries(&self, key: &str) -> Vec<Value> {
        self.now(key).and_then(Value::as_array).cloned().unwrap_or_default()
    }

    /// Changes all of a list. An empty override must still hide an inherited list.
    pub fn set_entries(&mut self, key: &str, entries: Vec<Value>, cx: &mut Context<Self>) {
        self.set(
            key,
            (!entries.is_empty() || self.settings.beneath(key).is_some()).then_some(Value::Array(entries)),
            cx,
        );
    }

    /// Where an entry of a list is after the list has changed, or none if it is there no longer. A new one, which `was`
    /// nothing, is after the last.
    pub fn place(&self, key: &str, was: Option<&Value>, at: usize) -> Option<usize> {
        let entries = self.entries(key);
        match was {
            None => Some(entries.len()),
            Some(was) if entries.get(at) == Some(was) => Some(at),
            Some(was) => entries.iter().position(|one| one == was),
        }
    }

    /// Why the last of that is not in the file.
    pub fn not_arranged(&self) -> Option<&str> {
        self.not_arranged.as_deref()
    }

    /// How displays wait for an answer, if they do.
    pub fn asks(&self) -> Option<&Asked> {
        self.asks.as_ref()
    }

    /// Says that they can be seen, or takes them back at once.
    pub fn answer(&mut self, keeps: bool, cx: &mut Context<Self>) {
        let Some(asked) = self.asks.take() else { return };
        self.answered = asked.id;
        self.writer.answer(asked.id, keeps);
        cx.notify();
    }

    /// Changes a key, or takes it out of the file.
    pub fn set(&mut self, key: &str, value: Option<Value>, cx: &mut Context<Self>) {
        if self.apply_power(key, value.as_ref(), cx) {
            return;
        }
        self.write_value(key, value, cx);
    }

    pub(crate) fn write_value(&mut self, key: &str, value: Option<Value>, cx: &mut Context<Self>) {
        self.refused.remove(key);
        self.last += 1;
        let was = match self.changes.get(key) {
            Some(change) => change.value.clone(),
            None => self.now(key).filter(|_| matches!(self.origin(key), Origin::User | Origin::Managed(_))).cloned(),
        };
        self.writer.send(key, self.last, was, value.clone());
        self.changes.insert(key.to_owned(), Change { number: self.last, value, written: false });
        if key.starts_with("keys.") {
            self.bindings = Bindings::of(self);
        }
        cx.notify();
    }

    /// Says beside a control why it did not take something.
    pub fn refuse(&mut self, key: &str, error: String, cx: &mut Context<Self>) {
        self.refused.insert(key.to_owned(), Refused { error, value: None });
        cx.notify();
    }

    pub(crate) fn power_refused(&mut self, key: &str, error: String, value: Option<Value>, cx: &mut Context<Self>) {
        self.refused.insert(key.to_owned(), Refused { error, value: Some(value) });
        cx.notify();
    }

    /// Hears whether a picture can be shown.
    pub fn sees(&mut self, picture: &Path, is_seen: bool, cx: &mut Context<Self>) {
        let is_new = if is_seen { self.unseen.remove(picture) } else { self.unseen.insert(picture.to_owned()) };
        if is_new {
            cx.notify();
        }
    }

    /// Whether a change that was refused can be tried again.
    pub fn can_retry(&self, key: &str) -> bool {
        self.refused.get(key).is_some_and(|refused| refused.value.is_some())
    }

    /// Tries that.
    pub fn retry(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(Refused { value: Some(value), .. }) = self.refused.remove(key) {
            self.set(key, value, cx);
        }
    }

    /// Gesture controls describe the configured layout. A workspace can still
    /// override that layout at runtime without changing these preferences.
    pub(crate) fn vertical_workspaces(&self) -> bool {
        let key = match self.now("tiling.layout").and_then(Value::as_str) {
            Some("scrolling") => "workspaces.scrolling-direction",
            Some("dwindle") => "workspaces.dwindle-direction",
            _ => "workspaces.free-direction",
        };
        self.now(key).and_then(Value::as_str) == Some("vertical")
    }

    pub(crate) fn default_value<'a>(&self, record: &'a Record) -> Option<&'a Value> {
        use std::sync::LazyLock;
        static DEFAULTS: LazyLock<Settings> = LazyLock::new(Settings::default);
        static OVERVIEW: LazyLock<Value> = LazyLock::new(|| "overview".into());
        static SWITCH: LazyLock<Value> = LazyLock::new(|| "workspaces".into());
        static OFF: LazyLock<Value> = LazyLock::new(|| "off".into());
        if let Some(corner @ ("top-left" | "top-right" | "bottom-left" | "bottom-right")) =
            record.key.strip_prefix("overview.")
        {
            return Some(if self.now("overview.hot-corner").and_then(Value::as_str) == Some(corner) {
                &OVERVIEW
            } else {
                &OFF
            });
        }
        let (fingers, axis) = match record.key.as_str() {
            "gestures.three-vertical" => (3, 0),
            "gestures.three-horizontal" => (3, 1),
            "gestures.four-vertical" => (4, 0),
            "gestures.four-horizontal" => (4, 1),
            _ => return record.default.as_ref(),
        };
        let scrolling = self.now("tiling.layout").and_then(Value::as_str) == Some("scrolling");
        match DEFAULTS.swipe_gestures(fingers, self.vertical_workspaces(), scrolling)[axis] {
            dwerg_settings::keys::Gesture::Overview => Some(&OVERVIEW),
            dwerg_settings::keys::Gesture::Workspaces => Some(&SWITCH),
            _ => record.default.as_ref(),
        }
    }

    /// The value of a key of a record.
    pub fn value<'a>(&'a self, record: &'a Record, key: &str) -> Option<&'a Value> {
        if (key.starts_with("gestures.") || key.starts_with("overview.")) && *self.origin(key) == Origin::Default {
            return self.default_value(record);
        }
        match self.changes.get(key) {
            Some(change) => change.value.as_ref().or_else(|| self.beneath(record, key).1),
            None => value_in(&self.table, key),
        }
    }

    /// The value of a setting by its key alone.
    pub fn now(&self, key: &str) -> Option<&Value> {
        self.value(records().iter().find(|record| record.key == key)?, key)
    }

    /// What a key has when the user does not set it, and where that is from.
    pub fn beneath<'a>(&'a self, record: &'a Record, key: &str) -> (&'a Origin, Option<&'a Value>) {
        match self.settings.beneath(key) {
            Some((origin, value)) => (origin, Some(value)),
            None => (&Origin::Default, self.default_value(record)),
        }
    }

    /// Where that is from.
    pub fn origin(&self, key: &str) -> &Origin {
        match self.changes.get(key) {
            Some(Change { value: Some(_), .. }) => &Origin::User,
            Some(_) => self.settings.beneath(key).map_or(&Origin::Default, |(origin, _)| origin),
            None => self.settings.origin(key),
        }
    }

    /// What is wrong with a key: why the last change was refused, or else what the file has.
    pub fn trouble(&self, key: &str) -> Option<String> {
        let mistake = || {
            let mistake = self.mistakes.iter().find(|mistake| mistake.key == key)?;
            Some(match mistake.line {
                Some(line) => format!("Line {line} of the file: {}.", mistake.error),
                None => format!("In the file: {}.", mistake.error),
            })
        };
        let unseen = || {
            let picture = self.now(key).filter(|_| is_wallpaper(key))?.as_str()?;
            self.unseen.contains(Path::new(picture)).then(|| "This picture can’t be opened.".into())
        };
        self.refused
            .get(key)
            .map(|refused| format!("Couldn’t save this change: {}.", refused.error))
            .or_else(mistake)
            .or_else(unseen)
    }

    /// What is wrong with the whole file, and whether nothing can be written because of it.
    pub fn broken(&self) -> Option<(String, bool)> {
        if self.read_only {
            return Some(("Settings are locked.".into(), true));
        }
        let name = self.file.file_name().unwrap_or_default().to_string_lossy();
        let Some(mistake) =
            self.mistakes.iter().find(|mistake| mistake.origin == Origin::User && mistake.key.is_empty())
        else {
            if let Some((source, mistake)) = self.mistakes.iter().find_map(|m| match m.origin {
                Origin::Managed(source) => Some((source, m)),
                _ => None,
            }) {
                let at = mistake.line.map_or_else(String::new, |line| format!(" on line {line}"));
                return Some((format!("{source}{at} · {}", mistake.error), false));
            }
            return None;
        };
        Some(match mistake.line {
            Some(line) => {
                (format!("Line {line} of {name}: {}. Nothing is changed until it is right.", mistake.error), true)
            }
            None => (format!("{name}: {}.", mistake.error), false),
        })
    }

    /// Looks whether the file can be written now.
    pub fn look(&mut self, cx: &mut Context<Self>) {
        let read_only = is_read_only(&self.file);
        if read_only != self.read_only {
            self.read_only = read_only;
            cx.notify();
        }
    }

    /// The user's file.
    pub fn file(&self) -> &Path {
        &self.file
    }

    /// The names under which the user has something of `apps`.
    pub fn apps(&self) -> Vec<&str> {
        let apps = self.table.get("apps").and_then(Value::as_table);
        // What is reset leaves its heading in the file.
        let has_any = |(_, app): &(&String, &Value)| app.as_table().is_none_or(|app| !app.is_empty());
        apps.into_iter().flatten().filter(has_any).map(|(id, _)| id.as_str()).collect()
    }

    /// Takes the apps that are installed.
    pub(crate) fn offer_programs(&mut self, programs: Vec<Program>, cx: &mut Context<Self>) {
        self.programs = Some(programs);
        cx.notify();
    }

    /// The apps that are installed, by their names, once they are read.
    pub fn programs(&self) -> Option<&[Program]> {
        self.programs.as_deref()
    }

    pub(crate) fn offer_providers(&mut self, providers: Vec<(String, bool)>, cx: &mut Context<Self>) {
        self.providers = Some(providers);
        cx.notify();
    }

    /// The apps that find something for the overview, once they are read.
    pub(crate) fn providers(&self) -> Option<&[(String, bool)]> {
        self.providers.as_deref()
    }

    /// An app that is installed, by its id.
    pub(crate) fn program(&self, id: &str) -> Option<&Program> {
        self.programs()?.iter().find(|app| app.id == id)
    }

    /// What an app is called, which is its id where it is not installed.
    pub(crate) fn name_of(&self, id: &str) -> String {
        self.program(id).map_or(id, |app| &app.name).to_owned()
    }

    /// The names and ids of the apps that are installed or that something is set for, by their names.
    pub(crate) fn all_apps(&self) -> Vec<(String, String)> {
        let installed = self.programs().unwrap_or_default().iter().map(|app| (app.name.clone(), app.id.clone()));
        let others = self.apps().into_iter().filter(|app| self.program(app).is_none());
        let mut all: Vec<_> = installed.chain(others.map(|app| (app.to_owned(), app.to_owned()))).collect();
        all.sort_by_cached_key(|(name, id)| (name.to_lowercase(), id.clone()));
        all
    }

    /// The app that a key is of, for a record of apps.
    pub fn app(&self, record: &Record, key: &str) -> Option<&str> {
        self.apps().into_iter().find(|app| record.key.contains('*') && record.key_of(app) == key)
    }

    /// Every setting for which `on` is true, with its key: one for each app where the record is of apps.
    pub fn settings(&self, on: impl Fn(&Record) -> bool) -> Vec<(&'static Record, String)> {
        let mut all = Vec::new();
        for record in records().iter().filter(|record| on(record)) {
            if record.key.contains('*') {
                all.extend(self.apps().into_iter().map(|app| (record, record.key_of(app))));
            } else {
                all.push((record, record.key.clone()));
            }
        }
        all
    }

    /// Those of them that the user has set.
    pub fn changed(&self, on: impl Fn(&Record) -> bool) -> Vec<(&'static Record, String)> {
        let mut all = self.settings(on);
        all.retain(|(_, key)| *self.origin(key) == Origin::User);
        all
    }

    /// Every shortcut, with who has it.
    pub(crate) fn bindings(&self) -> &Bindings {
        &self.bindings
    }

    /// Whether every change is in the file, and read again.
    pub fn is_settled(&self) -> bool {
        self.changes.is_empty()
    }
}

/// Whether two values are one. A number that can have a fraction may be a whole one in the file, and is none when read.
fn is_same(one: &Value, other: &Value) -> bool {
    match (one, other) {
        (Value::Table(one), Value::Table(other)) => {
            one.len() == other.len()
                && one.iter().all(|(name, value)| other.get(name).is_some_and(|other| is_same(value, other)))
        }
        (Value::Array(one), Value::Array(other)) => {
            one.len() == other.len() && one.iter().zip(other).all(|(one, other)| is_same(one, other))
        }
        (Value::Integer(whole), Value::Float(number)) | (Value::Float(number), Value::Integer(whole)) => {
            *whole as f64 == *number
        }
        _ => one == other,
    }
}

impl Drop for Model {
    fn drop(&mut self) {
        // The thread that reads has it as well, and lets go of it later.
        self.writer.finish();
    }
}
