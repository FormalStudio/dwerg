use std::collections::{BTreeSet, btree_map};

use dwerg_settings::Size;
use smithay::reexports::drm::control::{Mode, from_u32};

use super::*;
use crate::monitor::to_ask;

struct Fake {
    crtc: crtc::Handle,
    id: OutputId,
    serial: usize,
    mode: usize,
    home: bool,
    overlaid: bool,
    /// It has a frame that was not seen yet.
    flies: bool,
    /// It has what it is to be lit with.
    first: bool,
}

impl Pipe for Fake {
    fn at_home(&self) -> bool {
        self.home
    }

    fn overlaid(&self) -> bool {
        self.overlaid
    }

    fn lose_frame(&mut self) -> bool {
        std::mem::take(&mut self.flies)
    }

    fn goes_dark(&mut self) {
        self.overlaid = false;
    }

    fn forget_first(&mut self) {
        self.first = false;
    }
}

/// The same row of numbers for the same seed.
struct Dice(u64);

impl Dice {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit as u64) as usize
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
}

const SOCKETS: usize = 3;
const MODES: usize = 3;
/// Is no display for a desktop.
const HEADSET: usize = 4;
/// The driver takes none of its modes.
const HOPELESS: usize = 3;

/// What the driver says to a mode of a monitor when it is made ready, and when it is set.
fn takes(serial: usize, mode: usize) -> (bool, bool) {
    match (serial, mode) {
        (1, 0) => (true, false),
        (2, 0) => (false, false),
        (2, 1) => (true, false),
        (HOPELESS, _) => (mode == 1, false),
        _ => (true, true),
    }
}

/// Which mode this is, in the order of [`Monitor::fake`].
fn number(mode: &Mode) -> usize {
    (1920 - usize::from(mode.size().0)) / 100
}

/// What is said of a monitor by its serial number.
fn say(serial: usize, mode: Option<u16>, r#use: Use) -> Display {
    let mode = mode.map(|mode| Size { width: 1920 - mode * 100, height: 1080 });
    Display { serial: Some(serial.to_string()), mode, r#use: Some(r#use), ..Display::default() }
}

enum Doing {
    Clear,
    Look(Vec<connector::Handle>, Vec<connector::Handle>),
    Test,
    Prepare(Box<Prepare>),
    Light(connector::Handle),
    Darken(connector::Handle, crtc::Handle),
    PutOut(crtc::Handle),
}

/// A machine with sockets and monitors, and a session that comes and goes.
struct World {
    seed: u64,
    dice: Dice,
    displays: Displays<Fake>,
    sockets: [Option<usize>; SOCKETS],
    links_failed: [bool; SOCKETS],
    pipes: u32,
    doing: Option<Doing>,
    /// What the settings say of each monitor, by its serial number.
    said: Vec<Display>,
    /// Another session had the card while the thread was at work.
    disturbed: bool,
    /// The driver switches off whatever it is told to.
    obeys: bool,
    away: bool,
    /// The kernel has something to say of the connectors.
    news: bool,
    /// The pipes whose picture will be seen.
    flips: Vec<crtc::Handle>,
    /// The outputs that the compositor waits for, since they have a frame that was not seen yet.
    waits: BTreeSet<OutputId>,
    /// The displays that are to stay, by their sockets.
    staying: BTreeMap<usize, OutputId>,
    numbers: BTreeMap<usize, OutputId>,
    /// How often a mode of a monitor was refused, while others had planes that it could have had, and while none did.
    refusals: BTreeMap<(usize, usize, bool), usize>,
    /// The pipes that are really on with something of this session, and of which display that is.
    on: BTreeMap<u32, OutputId>,
    /// What was asked for last, by the socket: whether that monitor is to be lit, whether it was never known, and its number
    /// once it has one.
    wishes: BTreeMap<usize, (bool, bool, Option<OutputId>)>,
    lights_new: bool,
    /// What another session had left could not be cleared away, so nobody knows what is on the pipes.
    unclear: bool,
    /// What the compositor was told last of each display it knows.
    lit: BTreeMap<OutputId, bool>,
    /// The displays that the compositor was told of and does not know yet, and whether it has answered.
    coming: BTreeMap<OutputId, bool>,
    told: Vec<String>,
}

fn handle(socket: usize) -> connector::Handle {
    from_u32(socket as u32 + 1).unwrap()
}

fn socket(connector: connector::Handle) -> usize {
    u32::from(connector) as usize - 1
}

impl World {
    fn new(seed: u64) -> Self {
        let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let pipes = 2 + dice.below(2) as u32;
        Self {
            seed,
            dice,
            displays: Displays::default(),
            sockets: [Some(0), None, None],
            links_failed: [false; SOCKETS],
            pipes,
            doing: None,
            said: Vec::new(),
            disturbed: false,
            obeys: false,
            away: false,
            news: false,
            flips: Vec::new(),
            waits: BTreeSet::new(),
            staying: BTreeMap::new(),
            numbers: BTreeMap::new(),
            refusals: BTreeMap::new(),
            on: BTreeMap::new(),
            wishes: BTreeMap::new(),
            lights_new: true,
            unclear: false,
            lit: BTreeMap::new(),
            coming: BTreeMap::new(),
            told: Vec::new(),
        }
    }

    fn note(&mut self, what: String) {
        self.told.push(what);
    }

    #[track_caller]
    fn check(&self, so: bool, what: &str) {
        let last = &self.told[self.told.len().saturating_sub(40)..];
        assert!(so, "seed {}: {what}\n{}", self.seed, last.join("\n"));
    }

    fn found(&self, connector: connector::Handle) -> Found {
        let at = socket(connector);
        let Some(serial) = self.sockets[at] else { return Found::Nothing };
        if serial == HEADSET {
            return Found::NoDesktop;
        }
        let pipes = (100..100 + self.pipes).map(|n| from_u32(n).unwrap()).collect();
        let mut monitor = Monitor::fake(&format!("{serial}"), &format!("DP-{at}"), MODES as u16, pipes);
        monitor.link_failed = self.links_failed[at];
        Found::Monitor(Box::new(monitor))
    }

    /// The thread takes its next step, if there is one.
    fn begin(&mut self) -> bool {
        if self.doing.is_some() {
            self.check(self.displays.at_work(), "it does not know that its thread is at work");
            return false;
        }
        let Some(step) = self.displays.next() else { return false };
        self.check(!self.away, "it reaches for the card of another session");
        self.disturbed = false;
        let doing = match step {
            Step::Clear => {
                self.check(self.displays.screens().all(|screen| screen.home), "a part of a display is away");
                self.flips.clear();
                Doing::Clear
            }
            Step::Look { known, asked } => Doing::Look(known, asked),
            Step::Test(wants) => {
                let pipes: Vec<_> = wants.iter().flatten().filter_map(|want| Some(u32::from(want.mode?.0))).collect();
                let is_each_once = pipes.iter().collect::<BTreeSet<_>>().len() == pipes.len();
                self.check(is_each_once, "two displays are to have the same pipe");
                Doing::Test
            }
            Step::Prepare(what) => {
                let serial: usize = what.monitor.identity.serial.parse().unwrap();
                let id = *self.numbers.entry(serial).or_insert(what.id);
                self.check(id == what.id, "a monitor has got another number");
                if let Some(wish) = self.wishes.get_mut(&socket(what.connector)) {
                    wish.2 = Some(id);
                }
                Doing::Prepare(what)
            }
            Step::Light { connector, unseen } => {
                if let Some(id) = unseen {
                    self.waits.remove(&id);
                }
                let home = self.displays.on(connector).is_some_and(|screen| screen.home);
                self.check(home, "nothing to light it with");
                let id = self.displays.on(connector).unwrap().id;
                self.check(self.wishes[&socket(connector)].0, "it lights a display that is to stay dark");
                self.check(self.displays.shows(id), "an old picture may be seen on it, and nobody says so");
                let ready = self.displays.on(connector).is_some_and(|screen| std::mem::take(&mut screen.first));
                self.check(ready || self.lit.contains_key(&id), "a new one is lit without its first picture");
                Doing::Light(connector)
            }
            Step::Darken { connector, unseen } => {
                if let Some(id) = unseen {
                    self.waits.remove(&id);
                }
                let screen =
                    self.displays.on(connector).filter(|screen| screen.home).map(|screen| (screen.id, screen.crtc));
                self.check(screen.is_some(), "nothing to switch it off with");
                let (id, crtc) = screen.unwrap();
                self.check(self.displays.shows(id), "it is still seen, and nobody says so");
                self.flips.retain(|other| *other != crtc);
                Doing::Darken(connector, crtc)
            }
            Step::PutOut(screen) => {
                self.check(screen.home, "a part of it is away");
                self.flips.retain(|crtc| *crtc != screen.crtc);
                Doing::PutOut(screen.crtc)
            }
        };
        let what = match &doing {
            Doing::Clear => "clear".into(),
            Doing::Look(known, asked) => format!("look, {known:?} known and {asked:?} asked"),
            Doing::Test => "test".into(),
            Doing::Prepare(what) => format!("prepare {} from mode {}", what.monitor.identity.serial, what.first),
            Doing::Light(connector) => format!("light {connector:?}"),
            Doing::Darken(connector, _) => format!("darken {connector:?}"),
            Doing::PutOut(crtc) => format!("put out {crtc:?}"),
        };
        self.note(what);
        self.doing = Some(doing);
        true
    }

    /// What is said to a commit by a kernel that may have the card for another session.
    fn answer(&mut self, (serial, mode, crowded): (usize, usize, bool), so: bool) -> Result<(), Refusal> {
        if self.away || (self.disturbed && self.dice.one_in(2)) {
            // It is not always known that this was the reason.
            return Err(if self.dice.one_in(2) { Refusal::Taken } else { Refusal::Driver("away".into()) });
        }
        if so {
            return Ok(());
        }
        let refusals = self.refusals.entry((serial, mode, crowded)).or_default();
        *refusals += 1;
        let often = *refusals;
        // One for the change itself, and one for what was under way when it came.
        self.check(often <= 2, &format!("mode {mode} of {serial} is tried again and again"));
        Err(Refusal::Driver("no".into()))
    }

    fn finish(&mut self) {
        let Some(doing) = self.doing.take() else { return };
        match doing {
            Doing::Test => _ = self.displays.tested(),
            Doing::Clear => {
                let result = self.switched_off();
                self.note(format!("cleared: {result:?}"));
                self.unclear = result.is_err();
                if result.is_ok() {
                    self.on.clear();
                }
                for id in self.displays.cleared(&result) {
                    self.waits.remove(&id);
                }
            }
            Doing::Look(known, asked) => {
                let now: Vec<_> = (0..SOCKETS).filter(|at| self.sockets[*at].is_some()).map(handle).collect();
                let gone = known.iter().filter(|old| !now.contains(old)).map(|old| (*old, Found::Nothing));
                let (ask, others) = to_ask(&now, &known, &asked);
                let found: Vec<_> = gone.chain(ask.iter().map(|it| (*it, self.found(*it)))).collect();
                self.note(format!("asked {ask:?} of {now:?}"));
                for change in self.displays.looked(found, others) {
                    match change {
                        Change::Came(connector) => {
                            self.wishes.insert(socket(connector), (self.lights_new, true, None));
                        }
                        Change::Gone { name, .. } => {
                            self.wishes.remove(&name.trim_start_matches("DP-").parse().unwrap());
                        }
                    }
                }
            }
            Doing::Prepare(what) => {
                let serial: usize = what.monitor.identity.serial.parse().unwrap();
                let mut result = Err(Refusal::Driver("no mode".into()));
                for (place, mode) in what.monitor.modes.iter().map(number).enumerate().skip(what.first) {
                    let no_room = what.crowded && self.dice.one_in(2);
                    let so = takes(serial, mode).0 && !no_room;
                    result = match self.answer((serial, mode, what.crowded), so) {
                        Ok(()) => Ok((
                            Fake {
                                crtc: what.crtc,
                                id: what.id,
                                serial,
                                mode,
                                home: true,
                                overlaid: false,
                                flies: false,
                                first: false,
                            },
                            place,
                        )),
                        Err(Refusal::Driver(_)) if what.crowded => Err(Refusal::Room),
                        Err(refusal) => Err(refusal),
                    };
                    if !matches!(result, Err(Refusal::Driver(_))) {
                        break;
                    }
                }
                self.note(format!("prepared: {:?}", result.as_ref().map(|(_, mode)| mode)));
                self.displays.prepared(what.connector, result);
            }
            Doing::Light(connector) => {
                let Some((serial, mode, crtc)) =
                    self.displays.on(connector).map(|screen| (screen.serial, screen.mode, screen.crtc))
                else {
                    return self.displays.set(connector, &Ok(()));
                };
                let result = self.answer((serial, mode, false), takes(serial, mode).1);
                self.note(format!("lit: {result:?}"));
                if result.is_ok() {
                    self.links_failed[socket(connector)] = false;
                    self.flips.push(crtc);
                    let id = self.displays.on(connector).unwrap().id;
                    self.on.insert(crtc.into(), id);
                }
                self.displays.set(connector, &result);
            }
            Doing::Darken(connector, crtc) => {
                let result = self.switched_off();
                self.note(format!("dark: {result:?}"));
                match &result {
                    Ok(()) => _ = self.on.remove(&crtc.into()),
                    // Nobody asks again and again. It stays on until it is wished off anew. One that was to get another mode
                    // meanwhile goes in any case.
                    Err(Refusal::Driver(_))
                        if !self.away && !self.displays.foreign && self.displays.on(connector).is_some() =>
                    {
                        self.wishes.get_mut(&socket(connector)).unwrap().0 = true;
                    }
                    Err(_) => {}
                }
                self.displays.darkened(connector, &result);
            }
            Doing::PutOut(crtc) => {
                // The pipe itself is asked, so one that is off is not said to be on.
                let is_on = self.on.contains_key(&crtc.into());
                let result = if is_on { self.switched_off() } else { self.answer((0, 0, false), true) };
                self.note(format!("put out: {result:?}"));
                if result.is_ok() {
                    self.on.remove(&crtc.into());
                }
                self.displays.off(&result);
            }
        }
    }

    /// What comes of switching something off, which the driver refuses now and then.
    fn switched_off(&mut self) -> Result<(), Refusal> {
        let result = self.answer((0, 0, false), true);
        if result.is_ok() && !self.obeys && self.dice.one_in(20) {
            return Err(Refusal::Driver("no".into()));
        }
        result
    }

    /// Something else is on some sockets.
    fn replug(&mut self) {
        let (a, b) = (self.dice.below(SOCKETS), self.dice.below(SOCKETS));
        match self.dice.below(3) {
            0 => self.sockets[a] = None,
            1 => self.sockets.swap(a, b),
            _ => {
                let new = self.dice.below(HEADSET + 1);
                if !self.sockets.contains(&Some(new)) {
                    self.sockets[a] = Some(new);
                }
            }
        }
        self.note(format!("on the sockets: {:?}", self.sockets));
        self.news = true;
    }

    /// Somebody wants other displays lit than now.
    fn wish(&mut self) {
        let on = self.dice.one_in(2);
        if self.dice.one_in(3) {
            self.note(format!("new ones are lit: {on}"));
            self.lights_new = on;
            self.wishes.values_mut().filter(|(_, new, _)| *new).for_each(|wish| wish.0 = on);
            return self.displays.power_new(on);
        }
        // Also one that has no screen at the moment, because it gets another mode.
        for (wish, _, id) in self.wishes.values_mut() {
            if let Some(id) = id.filter(|_| self.dice.one_in(2)) {
                self.told.push(format!("{id:?} is lit: {on}"));
                *wish = on;
                self.displays.power(id, on);
            }
        }
    }

    /// The user changes what is said of a monitor.
    fn settings(&mut self) {
        let mode = (!self.dice.one_in(3)).then(|| self.dice.below(MODES) as u16);
        let r#use = if self.dice.one_in(2) { Use::Off } else { Use::Extend };
        let serial = self.dice.below(HEADSET);
        self.said.retain(|said| said.serial != Some(serial.to_string()));
        self.said.push(say(serial, mode, r#use));
        self.note(format!("of {serial} is said: mode {mode:?} and {:?}", r#use));
        self.staying.retain(|at, _| self.sockets[*at] != Some(serial));
        self.refusals.clear();
        if self.dice.one_in(3) {
            self.displays.try_out(&self.said);
        }
        self.displays.set_said(&self.said);
    }

    fn is_said_off(&self, serial: usize) -> bool {
        self.said.iter().any(|said| said.serial == Some(serial.to_string()) && said.r#use == Some(Use::Off))
    }

    /// The compositor hears what is different.
    fn hear(&mut self) {
        if self.displays.has_changed() {
            let known: Vec<_> = self.displays.known().map(|screen| screen.id).collect();
            self.lit.retain(|id, _| known.contains(id));
            for id in known {
                let asked = self.coming.remove(&id);
                if let btree_map::Entry::Vacant(new) = self.lit.entry(id) {
                    new.insert(true);
                    let dark = !self.displays.shows(id);
                    self.check(dark || asked == Some(true), "a display is lit that nobody has heard of");
                }
                for wish in self.wishes.values_mut().filter(|wish| wish.2 == Some(id)) {
                    wish.1 = false;
                }
            }
        }
        for news in self.displays.take_news() {
            self.note(format!("{news:?}"));
            match news {
                News::Comes(id) => {
                    self.check(!self.lit.contains_key(&id), "one comes that is there");
                    self.coming.insert(id, false);
                }
                News::StaysAway(id) => {
                    let named = self.coming.remove(&id).is_some();
                    self.check(named, "one stays away that nobody has heard of");
                }
            }
        }
        for (id, on) in self.displays.take_powered() {
            self.note(format!("{id:?} is lit now: {on}"));
            self.check(self.lit.contains_key(&id), "it is told of a display that it does not know");
            self.check(on || !self.displays.shows(id), "it is told that one is off which is still seen");
            self.lit.insert(id, on);
        }
    }

    /// The compositor has the first picture of a display, or of all.
    fn answer_for(&mut self, all: bool) {
        for (id, answered) in &mut self.coming {
            if !*answered && (all || self.dice.one_in(2)) {
                *answered = true;
                self.told.push(format!("{id:?} is ready"));
                self.displays.ready(*id).into_iter().for_each(|screen| screen.first = true);
            }
        }
    }

    /// The session is locked, and what was drawn before is drawn again.
    fn lock(&mut self) {
        self.note("locked".into());
        self.displays.lock();
        let old = self.displays.screens().any(|screen| screen.first);
        self.check(!old, "a picture from before the lock is kept");
        for id in self.coming.iter().filter(|(_, answered)| **answered).map(|(id, _)| *id) {
            self.displays.ready(id).into_iter().for_each(|screen| screen.first = true);
        }
    }

    /// Something happens.
    fn event(&mut self) {
        let before = self.sockets;
        match self.dice.below(21) {
            20 => self.settings(),
            16 => self.wish(),
            17 | 18 => self.answer_for(false),
            19 => self.lock(),
            0 => self.replug(),
            1 => {
                self.away = !self.away;
                self.note(format!("another session has the card: {}", self.away));
                if self.away {
                    self.disturbed = true;
                    self.displays.pause();
                    self.flips.clear();
                } else {
                    self.displays.resume();
                }
                self.refusals.clear();
            }
            2 => {
                let at = self.dice.below(SOCKETS);
                if self.staying.contains_key(&at) {
                    self.links_failed[at] = true;
                    self.note(format!("the link of {at} has failed"));
                    let failed = self.displays.entries.get(&handle(at).into()).map_or(0, |entry| entry.failed);
                    if failed >= RELIGHTS {
                        self.staying.remove(&at);
                    }
                    self.news = true;
                }
            }
            3 => {
                // A frame is handed over by another thread.
                let nth = self.dice.below(SOCKETS);
                if let Some(screen) = self.displays.screens_mut().nth(nth).filter(|_| !self.away) {
                    screen.home = false;
                }
            }
            4 => {
                let (nth, overlaid) = (self.dice.below(SOCKETS), self.dice.one_in(2) && !self.displays.plain());
                let id = self.displays.lit().nth(nth).map(|screen| screen.id);
                if let Some(screen) = id.and_then(|id| self.displays.lit_mut(id)) {
                    screen.overlaid = overlaid;
                }
            }
            5 => self.come_home(),
            6 => {
                let free = self.displays.lit().find(|screen| !screen.flies).map(|screen| screen.id);
                if let Some(id) = free.filter(|_| self.displays.ours())
                    && let Some(screen) = self.displays.lit_mut(id)
                {
                    screen.flies = true;
                    let new = self.waits.insert(id);
                    self.check(new, "the compositor gives another frame to a display that it waits for");
                }
            }
            7 if std::mem::take(&mut self.news) => self.displays.stirred(),
            8..=10 => self.seen(),
            _ => self.finish(),
        }
        if before != self.sockets {
            self.refusals.clear();
            self.staying.retain(|at, _| before[*at] == self.sockets[*at]);
            for at in (0..SOCKETS).filter(|at| before[*at] != self.sockets[*at]) {
                self.links_failed[at] = false;
            }
        }
    }

    fn come_home(&mut self) {
        for crtc in (100..100 + self.pipes).map(|n| from_u32(n).unwrap()) {
            if let Some(screen) = self.displays.at(crtc) {
                screen.home = true;
            }
        }
    }

    fn seen(&mut self) {
        if !self.flips.is_empty() && !self.away {
            let crtc = self.flips.remove(self.dice.below(self.flips.len()));
            let on = |(key, entry): (&u32, &Entry<Fake>)| match &entry.place {
                Place::Screen(screen) if screen.crtc == crtc => Some(handle(*key as usize - 1)),
                _ => None,
            };
            let connector = self.displays.entries.iter().find_map(on);
            self.note(format!("seen on {connector:?}"));
            connector.into_iter().for_each(|connector| self.displays.seen(connector));
            let kept = self.displays.known().any(|screen| screen.first);
            self.check(!kept, "a first picture is kept that will never be shown");
        }
        // The other kind of picture that is seen.
        if !self.away {
            let on = &self.on;
            let screens = self.displays.screens_mut();
            let landed = screens.filter(|screen| screen.flies && screen.home && on.contains_key(&screen.crtc.into()));
            for screen in landed {
                screen.flies = false;
                self.waits.remove(&screen.id);
            }
        }
    }

    fn look_at_all(&mut self) {
        self.hear();
        let known: Vec<_> = self.displays.known().map(|screen| screen.id).collect();
        self.check(
            !self.away || self.coming.is_empty(),
            "one is still said to come while another session has the card",
        );
        let gone = |id: &&OutputId| !self.displays.entries.values().any(|entry| entry.id == Some(**id));
        self.check(!self.coming.keys().any(|id| gone(&id)), "one is still said to come that is gone");
        self.check(known.iter().collect::<BTreeSet<_>>().len() == known.len(), "two displays have the same number");
        self.waits.retain(|id| known.contains(id));
        for (at, id) in &self.staying {
            self.check(known.contains(id), &format!("the display on {at} stays, and apps are told that it is gone"));
        }
        let of_plain = self.displays.plain.map(|key| self.displays.entries.get(&key).map(|entry| &entry.place));
        let wants_room = matches!(of_plain, None | Some(Some(Place::Waits | Place::Preparing)));
        self.check(wants_room, "the others do without their planes, for a display that does not need it");
        if !self.away {
            let homes: BTreeMap<_, _> =
                self.displays.pipes().filter(|it| it.known).map(|screen| (u32::from(screen.crtc), screen.id)).collect();
            for (crtc, id) in &self.on {
                let is_known = homes.get(crtc) == Some(id);
                let said = if is_known { self.displays.shows(*id) } else { self.displays.shows_gone() };
                self.check(said, &format!("{id:?} is seen on {crtc:?}, known there: {is_known}, and nobody says so"));
            }
        }
        let mut pipes: Vec<_> = self.displays.pipes().map(|screen| u32::from(screen.crtc)).collect();
        pipes.extend(self.displays.leaving.iter().map(|gone| u32::from(gone.crtc)));
        self.check(pipes.iter().collect::<BTreeSet<_>>().len() == pipes.len(), "two displays have the same pipe");
        for (key, entry) in &self.displays.entries {
            let at = *key as usize - 1;
            if let Place::Screen(screen) = &entry.place
                && screen.known
                && self.sockets[at] == Some(screen.own.serial)
                // One that was never lit is known with a mode that nobody has seen it take.
                && takes(screen.own.serial, screen.own.mode) == (true, true)
                // One that is there only for want of another one goes when that comes.
                && !self.is_said_off(screen.own.serial)
            {
                self.staying.insert(at, screen.id);
            }
        }
    }

    /// Nothing more happens from outside, and everything comes to its end.
    fn rest(&mut self) {
        self.away = false;
        self.obeys = true;
        self.displays.resume();
        self.displays.stirred();
        for _ in 0..200 {
            // Those that are lit draw without their overlay planes when they are asked to.
            for id in self.displays.lit().map(|screen| screen.id).collect::<Vec<_>>() {
                self.displays.lit_mut(id).into_iter().for_each(|screen| screen.overlaid = false);
            }
            self.come_home();
            self.answer_for(true);
            self.begin();
            self.finish();
            self.seen();
            self.look_at_all();
        }
        let begins = self.begin();
        self.check(!begins, "it does not come to rest");
        self.check(self.waits.is_empty(), "the compositor waits for a frame that nobody tells it of");
        self.check(self.coming.is_empty(), "the compositor waits for a display that does not come");
        let lit = |at: usize| self.displays.entries.get(&handle(at).into()).map(|entry| &entry.place);
        let there = self.sockets.iter().flatten().filter(|serial| **serial != HEADSET).count();
        self.check(self.displays.offers().len() == there, "a monitor has no number");
        self.check(self.displays.keeps_to(0) == Some(Ok(())), "nobody hears that nothing more happens");
        let (mut dark, mut unused) = (0, 0);
        let used = |at: usize| self.sockets[at].is_some_and(|serial| !self.is_said_off(serial));
        let has_screen = |at: usize| matches!(lit(at), Some(Place::Screen(_)));
        let is_used = (0..SOCKETS).any(|at| used(at) && has_screen(at));
        let off = (0..SOCKETS).filter(|at| !used(*at) && has_screen(*at)).count();
        self.check(off <= usize::from(!is_used), "a display is lit that is not to be used");
        for at in 0..SOCKETS {
            let is_right = match (self.sockets[at], lit(at)) {
                (None | Some(HEADSET), place) => place.is_none(),
                (Some(HOPELESS), Some(Place::Refused)) => true,
                (Some(HOPELESS), Some(Place::Waits)) if !self.is_said_off(HOPELESS) => {
                    self.displays.pipes().count() == self.pipes as usize
                }
                (Some(serial), Some(Place::Screen(screen))) => {
                    let on = self.wishes[&at].0;
                    let light = if on { Light::Lit } else { Light::Off };
                    let told = self.lit.get(&screen.id) == Some(&on);
                    let takes = takes(serial, screen.own.mode) == (true, true);
                    let is_on = self.on.get(&screen.crtc.into()) == Some(&screen.id);
                    let shows = self.displays.shows(screen.id) == on;
                    screen.light == light && screen.known && told && (takes || !on) && is_on == on && shows
                }
                (Some(serial), Some(Place::Waits)) if self.is_said_off(serial) => {
                    unused += usize::from(serial < HOPELESS);
                    is_used || off == 1
                }
                (Some(_), Some(Place::Waits)) => {
                    dark += 1;
                    true
                }
                _ => false,
            };
            self.check(is_right, &format!("socket {at} is not right in the end: {:?}", self.sockets));
        }
        let known: BTreeSet<_> = self.displays.known().map(|screen| (u32::from(screen.crtc), screen.id)).collect();
        let gone = self.on.iter().any(|(crtc, id)| !known.contains(&(*crtc, *id)));
        self.check(
            self.displays.shows_gone() == gone || (self.unclear && !gone),
            "a pipe of a display that is gone is on, or is said to be",
        );
        let wanted = self.sockets.iter().flatten().filter(|serial| **serial < HOPELESS).count();
        // Nobody knows that one is hopeless before it is to be lit, so it can have a pipe while it is off.
        let hopeless = self.displays.pipes().filter(|screen| screen.own.serial == HOPELESS).count();
        let pipes = self.pipes as usize - hopeless;
        self.check(dark == (wanted - unused).saturating_sub(pipes), "a display is dark although there is a pipe");
    }
}

#[test]
fn any_row_of_events_leaves_each_display_right_and_those_that_stay_untouched() {
    for seed in 1..=4000 {
        let mut world = World::new(seed);
        for _ in 0..150 {
            world.event();
            world.begin();
            world.look_at_all();
        }
        world.rest();
    }
}

#[test]
fn a_card_that_is_gone_is_not_asked_again() {
    let mut world = World::new(1);
    while world.displays.known().count() == 0 {
        world.begin();
        world.finish();
        world.seen();
        world.hear();
        world.answer_for(true);
    }
    world.displays.stirred();
    assert!(world.begin());
    assert!(matches!(world.doing, Some(Doing::Look(..))));
    let gone = world.displays.card_gone();
    assert_eq!(gone, [Change::Gone { name: "DP-0".into(), id: OutputId::new(1) }]);
    world.finish();
    world.displays.stirred();
    assert!(world.begin(), "its display is put out");
    world.finish();
    assert!(!world.begin());
    assert_eq!(world.displays.known().count(), 0);
}

#[test]
fn a_display_whose_mode_was_set_across_a_look_at_another_terminal_is_not_lit_yet() {
    let mut world = World::new(1);
    world.obeys = true;
    while !matches!(world.doing, Some(Doing::Light(_))) {
        world.finish();
        world.answer_for(true);
        world.begin();
        world.hear();
    }
    world.displays.pause();
    world.hear();
    world.displays.resume();
    world.finish();
    world.seen();
    world.hear();
    assert_eq!(world.displays.known().count(), 0, "it was said to stay away");
    assert_eq!(settled(&mut world), [(0, 0)]);
}

/// Has everything done that is to be done, and says in which mode each display is lit.
fn settled(world: &mut World) -> Vec<(usize, usize)> {
    world.rest();
    world.displays.lit().map(|screen| (screen.serial, screen.mode)).collect()
}

#[test]
fn a_mode_of_the_settings_is_set_and_one_that_is_refused_gives_way_to_the_best() {
    let mut world = World::new(1);
    (world.sockets, world.obeys) = ([Some(0), Some(1), None], true);
    let say_all = |world: &mut World, said: &[Display]| {
        world.said = said.to_vec();
        (world.refusals, world.staying) = Default::default();
        world.displays.set_said(said);
        settled(world)
    };
    // The driver does not set the best mode of the second one.
    assert_eq!(say_all(&mut world, &[]), [(0, 0), (1, 1)]);
    assert_eq!(say_all(&mut world, &[say(0, Some(2), Use::Extend)]), [(0, 2), (1, 1)]);
    assert_eq!(say_all(&mut world, &[say(0, None, Use::Extend), say(1, Some(0), Use::Extend)]), [(0, 0), (1, 1)]);
    let number = world.numbers.clone();
    assert_eq!(say_all(&mut world, &[say(0, Some(1), Use::Extend)]), [(0, 1), (1, 1)]);
    assert_eq!(world.numbers, number, "each is the same display in another mode");
}

#[test]
fn a_set_is_asked_for_whole_and_judged_by_what_becomes_of_it() {
    let mut world = World::new(1);
    (world.sockets, world.obeys, world.pipes) = ([Some(0), Some(2), None], true, 2);
    assert_eq!(settled(&mut world), [(0, 0), (2, 2)]);
    let asked = |world: &mut World, said: &[Display]| {
        world.displays.try_out(said);
        let Some(Step::Test(wants)) = world.displays.next() else { panic!("the driver is not asked") };
        assert!(world.displays.tested());
        let what = |want: &Want| (socket(want.connector), want.mode.map(|(_, mode)| number(&mode)));
        wants.map(|wants| wants.iter().map(what).collect::<Vec<_>>())
    };
    assert_eq!(asked(&mut world, &[]), Ok(vec![]), "all have what they are to have");
    let set = [say(0, Some(1), Use::Extend), say(2, None, Use::Off)];
    assert_eq!(asked(&mut world, &set), Ok(vec![(1, None), (0, Some(1))]));
    world.sockets[2] = Some(1);
    (world.news, world.staying) = (true, BTreeMap::new());
    settled(&mut world);
    assert!(asked(&mut world, &[say(1, None, Use::Extend)]).is_err(), "there are two pipes");
    assert_eq!(asked(&mut world, &[say(0, None, Use::Off)]), Ok(vec![(0, None), (2, Some(0))]));

    world.sockets[2] = None;
    let mut becomes = |said: &[Display]| {
        (world.said, world.news) = (said.to_vec(), true);
        (world.refusals, world.staying) = Default::default();
        world.displays.set_said(said);
        settled(&mut world);
        [1, 0].map(|first| world.displays.keeps_to(first).unwrap().is_ok())
    };
    assert_eq!(becomes(&[say(0, Some(1), Use::Extend)]), [true, true]);
    assert_eq!(becomes(&[say(2, Some(1), Use::Extend)]), [false, true], "the driver does not set this mode");
    assert_eq!(becomes(&[say(2, None, Use::Off)]), [true, true]);
}

#[test]
fn what_the_settings_put_out_is_dark_until_it_is_the_only_one() {
    let mut world = World::new(1);
    (world.sockets, world.obeys) = ([Some(0), Some(1), None], true);
    world.said = vec![say(0, None, Use::Off)];
    world.displays.set_said(&world.said);
    assert_eq!(settled(&mut world), [(1, 1)]);
    let plug = |world: &mut World, sockets| {
        (world.sockets, world.staying, world.news) = (sockets, BTreeMap::new(), true);
        settled(world)
    };
    assert_eq!(plug(&mut world, [Some(0), None, None]), [(0, 0)]);
    assert_eq!(plug(&mut world, [Some(0), None, Some(1)]), [(1, 1)]);
}

#[test]
fn a_display_that_comes_takes_nothing_from_what_is_said_of_its_twin() {
    let mut displays: Displays<Fake> = Displays::default();
    let said = Display { model: Some("Model".into()), connector: Some("DP-1".into()), ..say(0, Some(1), Use::Extend) };
    displays.set_said(&[said]);
    let twin = |at: usize| {
        let pipes = vec![from_u32(100).unwrap(), from_u32(101).unwrap()];
        (handle(at), Found::Monitor(Box::new(Monitor::fake("0", &format!("DP-{at}"), 2, pipes))))
    };
    let first = |displays: &Displays<Fake>, at: usize| number(&displays.entries[&handle(at).into()].monitor.modes[0]);
    assert!(matches!(displays.next(), Some(Step::Look { .. })));
    displays.looked(vec![twin(0)], false);
    assert_eq!(first(&displays, 0), 1, "it is the only one like that");
    let Some(Step::Prepare(what)) = displays.next() else { panic!("it is not made ready") };
    let own = Fake {
        crtc: what.crtc,
        id: what.id,
        serial: 0,
        mode: 1,
        home: true,
        overlaid: false,
        flies: false,
        first: false,
    };
    displays.prepared(what.connector, Ok((own, 0)));
    displays.looked(vec![twin(1)], false);
    assert_eq!([first(&displays, 0), first(&displays, 1)], [1, 1]);
    assert!(matches!(displays.entries[&handle(0).into()].place, Place::Screen(_)), "the first one is not touched");
}

/// Two monitors of the same kind that say the same of themselves.
#[test]
fn a_wish_for_a_display_is_not_one_for_its_twin() {
    let mut displays: Displays<Fake> = Displays::default();
    let twin = |at: usize| {
        let monitor = Monitor::fake("0", &format!("DP-{at}"), 1, vec![from_u32(100).unwrap(), from_u32(101).unwrap()]);
        (handle(at), Found::Monitor(Box::new(monitor)))
    };
    assert!(matches!(displays.next(), Some(Step::Look { .. })));
    displays.looked(vec![twin(0), twin(1)], false);
    let mut prepared = Vec::new();
    while let Some(step) = displays.next() {
        match step {
            Step::Prepare(what) => {
                prepared.push((what.connector, what.id));
                displays.prepared(what.connector, Err(Refusal::Driver("no".into())));
            }
            _ => drop(displays.looked(vec![twin(0), twin(1)], false)),
        }
    }
    assert_eq!(prepared, [(handle(0), OutputId::new(1).unwrap()), (handle(1), OutputId::new(2).unwrap())]);
    displays.power(OutputId::new(2).unwrap(), false);
    let lights: Vec<_> = displays.entries.values().map(|entry| entry.on).collect();
    assert_eq!(lights, [true, false]);
}
