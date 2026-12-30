use std::collections::{BTreeSet, btree_map};

use dwerg_settings::{Size, Turn};
use smithay::reexports::drm::control::{Mode, from_u32};

use super::*;
use crate::monitor::to_ask;

struct Fake {
    device: DeviceId,
    crtc: crtc::Handle,
    id: OutputId,
    serial: usize,
    mode: usize,
    home: bool,
    overlaid: bool,
    /// It has a frame that was not seen yet.
    flies: bool,
    /// It has what it is to be lit with, which is turned like this.
    first: Option<Option<Turn>>,
}

impl Fake {
    fn pipe(&self) -> (DeviceId, u32) {
        (self.device, self.crtc.into())
    }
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
        self.first = None;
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
const FIRST: DeviceId = DeviceId(0);
const SECOND: DeviceId = DeviceId(1);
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
    Clear(bool),
    Free(Vec<crtc::Handle>),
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
    /// The card of each socket.
    cards: [DeviceId; SOCKETS],
    /// How many each card has.
    pipes: u32,
    /// What the thread of each card does.
    doing: BTreeMap<DeviceId, Doing>,
    /// What the settings say of each monitor, by its serial number.
    said: Vec<Display>,
    /// Another session had the cards while the thread of one was at work.
    disturbed: BTreeSet<DeviceId>,
    /// The driver switches off whatever it is told to.
    obeys: bool,
    away: bool,
    /// The kernel has something to say of the connectors.
    news: bool,
    /// The pipes whose picture will be seen.
    flips: Vec<(DeviceId, crtc::Handle)>,
    /// The outputs that the compositor waits for, since they have a frame that was not seen yet.
    waits: BTreeSet<OutputId>,
    /// The displays that are to stay, by their sockets.
    staying: BTreeMap<usize, OutputId>,
    numbers: BTreeMap<usize, OutputId>,
    /// How often a mode of a monitor was refused, while others had planes that it could have had, and while none did.
    refusals: BTreeMap<(usize, usize, bool), usize>,
    /// The pipes that are really on with something of this session, and of which display that is.
    on: BTreeMap<(DeviceId, u32), OutputId>,
    /// What was asked for last, by the socket: whether that monitor is to be lit, whether it was never known, and its number
    /// once it has one.
    wishes: BTreeMap<usize, (bool, bool, Option<OutputId>)>,
    lights_new: bool,
    /// The pipes that are on with something of another session from before this one, and on which socket.
    left: BTreeMap<(DeviceId, u32), usize>,
    /// What another session had left on these could not be cleared away, so nobody knows what is on their pipes.
    unclear: BTreeSet<DeviceId>,
    /// What the compositor was told last of each display it knows.
    lit: BTreeMap<OutputId, bool>,
    /// The displays that the compositor was told of and does not know yet, and whether it has answered.
    coming: BTreeMap<OutputId, bool>,
    told: Vec<String>,
}

fn on_one_card() -> Displays<Fake> {
    let mut displays = Displays::default();
    displays.add_card(FIRST);
    displays
}

/// The same with nothing on it.
fn on_one_clear_card() -> Displays<Fake> {
    let mut displays = on_one_card();
    assert!(matches!(displays.next(FIRST), Some(Step::Clear { takes_over: true })));
    displays.cleared(FIRST, Ok(Vec::new()));
    displays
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
        let mut displays = on_one_card();
        let mut cards = [FIRST; SOCKETS];
        if seed.is_multiple_of(2) {
            displays.add_card(SECOND);
            cards[1 + dice.below(2)..].fill(SECOND);
        }
        let mut left = BTreeMap::new();
        for (at, card) in cards.into_iter().enumerate() {
            let pipe = (card, 100 + dice.below(pipes as usize) as u32);
            if seed.is_multiple_of(3) && dice.one_in(2) {
                left.entry(pipe).or_insert(at);
            }
        }
        Self {
            seed,
            dice,
            left,
            displays,
            cards,
            sockets: [Some(0), None, None],
            links_failed: [false; SOCKETS],
            pipes,
            doing: BTreeMap::new(),
            said: Vec::new(),
            disturbed: BTreeSet::new(),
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
            unclear: BTreeSet::new(),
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

    fn key(&self, socket: usize) -> Key {
        (self.cards[socket], handle(socket).into())
    }

    fn stirred(&mut self) {
        self.devices().into_iter().for_each(|device| self.displays.stirred(device));
    }

    fn devices(&self) -> BTreeSet<DeviceId> {
        self.cards.into_iter().collect()
    }

    /// The thread of each card takes its next step, if there is one.
    fn begin(&mut self) -> bool {
        self.devices().into_iter().filter(|device| self.begin_on(*device)).count() > 0
    }

    fn begin_on(&mut self, device: DeviceId) -> bool {
        if self.doing.contains_key(&device) {
            self.check(self.displays.at_work(device), "it does not know that its thread is at work");
            return false;
        }
        let Some(step) = self.displays.next(device) else { return false };
        self.check(!self.away, "it reaches for the card of another session");
        self.disturbed.remove(&device);
        let doing = match step {
            Step::Clear { takes_over } => {
                self.check(self.displays.pipes_of(device).all(|screen| screen.own.home), "a part of a display is away");
                self.flips.retain(|(on, _)| *on != device);
                Doing::Clear(takes_over)
            }
            Step::Free(pipes) => Doing::Free(pipes),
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
                self.check(self.cards[socket(what.connector)] == device, "it is on another card");
                Doing::Prepare(what)
            }
            Step::Light { connector, unseen } => {
                if let Some(id) = unseen {
                    self.waits.remove(&id);
                }
                let home = self.displays.on(device, connector).is_some_and(|screen| screen.home);
                self.check(home, "nothing to light it with");
                let id = self.displays.on(device, connector).unwrap().id;
                self.check(self.wishes[&socket(connector)].0, "it lights a display that is to stay dark");
                self.check(self.displays.shows(id), "an old picture may be seen on it, and nobody says so");
                let first =
                    self.displays.on(device, connector).and_then(|screen| Some((screen.serial, screen.first.take()?)));
                let ready = first.is_some_and(|(serial, turn)| turn == self.turn(serial));
                self.check(ready || self.lit.contains_key(&id), "a new one is lit without its first picture");
                Doing::Light(connector)
            }
            Step::Darken { connector, unseen } => {
                if let Some(id) = unseen {
                    self.waits.remove(&id);
                }
                let screen = self
                    .displays
                    .on(device, connector)
                    .filter(|screen| screen.home)
                    .map(|screen| (screen.id, screen.crtc));
                self.check(screen.is_some(), "nothing to switch it off with");
                let (id, crtc) = screen.unwrap();
                self.check(self.displays.shows(id), "it is still seen, and nobody says so");
                self.flips.retain(|other| *other != (device, crtc));
                Doing::Darken(connector, crtc)
            }
            Step::PutOut(screen) => {
                self.check(screen.home, "a part of it is away");
                self.flips.retain(|other| *other != (device, screen.crtc));
                Doing::PutOut(screen.crtc)
            }
        };
        let what = match &doing {
            Doing::Clear(takes_over) => format!("clear, and take over: {takes_over}"),
            Doing::Free(pipes) => format!("free {pipes:?}"),
            Doing::Look(known, asked) => format!("look, {known:?} known and {asked:?} asked"),
            Doing::Test => "test".into(),
            Doing::Prepare(what) => format!("prepare {} from mode {}", what.monitor.identity.serial, what.first),
            Doing::Light(connector) => format!("light {connector:?}"),
            Doing::Darken(connector, _) => format!("darken {connector:?}"),
            Doing::PutOut(crtc) => format!("put out {crtc:?}"),
        };
        self.note(format!("{device:?}: {what}"));
        self.doing.insert(device, doing);
        true
    }

    /// What is said to a commit by a kernel that may have the card for another session.
    fn answer(
        &mut self,
        device: DeviceId,
        (serial, mode, crowded): (usize, usize, bool),
        so: bool,
    ) -> Result<(), Refusal> {
        if self.away || (self.disturbed.contains(&device) && self.dice.one_in(2)) {
            // It is not always known that this was the reason.
            return Err(if self.dice.one_in(2) { Refusal::Taken } else { Refusal::Driver("away".into()) });
        }
        if so {
            return Ok(());
        }
        if !self.left_on(device).is_empty() {
            return Err(Refusal::Driver("not beside that either".into()));
        }
        let refusals = self.refusals.entry((serial, mode, crowded)).or_default();
        *refusals += 1;
        let often = *refusals;
        // One for the change itself, and one for what was under way when it came.
        self.check(often <= 2, &format!("mode {mode} of {serial} is tried again and again"));
        Err(Refusal::Driver("no".into()))
    }

    fn finish(&mut self) {
        self.devices().into_iter().for_each(|device| self.finish_on(device));
    }

    fn finish_on(&mut self, device: DeviceId) {
        let Some(doing) = self.doing.remove(&device) else { return };
        match doing {
            Doing::Test => self.displays.tested(device, Ok(())),
            Doing::Clear(takes_over) => {
                let result = self.switched_off(device);
                self.note(format!("cleared: {result:?}"));
                if result.is_ok() && !takes_over {
                    self.left.retain(|(on, _), _| *on != device);
                }
                let result = result.map(|()| self.left_on(device));
                if result.is_ok() {
                    self.unclear.remove(&device);
                    self.on.retain(|(on, _), _| *on != device);
                } else {
                    self.unclear.insert(device);
                }
                for id in self.displays.cleared(device, result) {
                    self.waits.remove(&id);
                }
            }
            Doing::Free(pipes) => {
                let result = self.switched_off(device);
                self.note(format!("freed: {result:?}"));
                if !matches!(result, Err(Refusal::Taken)) {
                    // One that the driver does not switch off is nobody's concern any more.
                    self.left.retain(|(on, crtc), _| *on != device || !pipes.iter().any(|it| u32::from(*it) == *crtc));
                }
                self.displays.freed(device);
            }
            Doing::Look(known, asked) => {
                let now: Vec<_> = (0..SOCKETS)
                    .filter(|at| self.cards[*at] == device && self.sockets[*at].is_some())
                    .map(handle)
                    .collect();
                let gone = known.iter().filter(|old| !now.contains(old)).map(|old| (*old, Found::Nothing));
                let (ask, others) = to_ask(&now, &known, &asked);
                let found: Vec<_> = gone.chain(ask.iter().map(|it| (*it, self.found(*it)))).collect();
                self.note(format!("asked {ask:?} of {now:?}"));
                for change in self.displays.looked(device, found, others) {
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
                    let answer = if what.beside && self.dice.one_in(2) {
                        Err(Refusal::Driver("not beside that".into()))
                    } else {
                        self.answer(device, (serial, mode, what.crowded), so)
                    };
                    result = match answer {
                        Ok(()) => Ok((
                            Fake {
                                device,
                                crtc: what.crtc,
                                id: what.id,
                                serial,
                                mode,
                                home: true,
                                overlaid: false,
                                flies: false,
                                first: None,
                            },
                            place,
                        )),
                        Err(Refusal::Driver(_)) if what.crowded => Err(Refusal::Room),
                        Err(refusal) => Err(refusal),
                    };
                    if what.beside || !matches!(result, Err(Refusal::Driver(_))) {
                        break;
                    }
                }
                self.note(format!("prepared: {:?}", result.as_ref().map(|(_, mode)| mode)));
                self.displays.prepared(device, what.connector, result);
            }
            Doing::Light(connector) => {
                let Some((serial, mode, crtc)) =
                    self.displays.on(device, connector).map(|screen| (screen.serial, screen.mode, screen.crtc))
                else {
                    return self.displays.set(device, connector, &Ok(()));
                };
                let result = if !self.left_on(device).is_empty() && self.dice.one_in(4) {
                    Err(Refusal::Driver("not beside that".into()))
                } else {
                    self.answer(device, (serial, mode, false), takes(serial, mode).1)
                };
                self.note(format!("lit: {result:?}"));
                if result.is_ok() {
                    self.links_failed[socket(connector)] = false;
                    self.flips.push((device, crtc));
                    let at = socket(connector);
                    self.left.retain(|pipe, on| *pipe != (device, crtc.into()) && *on != at);
                    let id = self.displays.on(device, connector).unwrap().id;
                    self.on.insert((device, crtc.into()), id);
                }
                self.displays.set(device, connector, &result);
            }
            Doing::Darken(connector, crtc) => {
                let result = self.switched_off(device);
                self.note(format!("dark: {result:?}"));
                match &result {
                    Ok(()) => _ = self.on.remove(&(device, crtc.into())),
                    // Nobody asks again and again. It stays on until it is wished off anew. One that was to get another mode
                    // meanwhile goes in any case.
                    Err(Refusal::Driver(_))
                        if !self.away
                            && !self.displays.cards[&device].foreign
                            && self.displays.on(device, connector).is_some() =>
                    {
                        self.wishes.get_mut(&socket(connector)).unwrap().0 = true;
                    }
                    Err(_) => {}
                }
                self.displays.darkened(device, connector, &result);
            }
            Doing::PutOut(crtc) => {
                // The pipe itself is asked, so one that is off is not said to be on.
                let is_on = self.on.contains_key(&(device, crtc.into()));
                let result = if is_on { self.switched_off(device) } else { self.answer(device, (0, 0, false), true) };
                self.note(format!("put out: {result:?}"));
                if result.is_ok() {
                    self.on.remove(&(device, crtc.into()));
                }
                self.displays.off(device, &result);
            }
        }
    }

    /// What comes of switching something off, which the driver refuses now and then.
    fn switched_off(&mut self, device: DeviceId) -> Result<(), Refusal> {
        let result = self.answer(device, (0, 0, false), true);
        if result.is_ok() && !self.obeys && self.dice.one_in(20) {
            return Err(Refusal::Driver("no".into()));
        }
        result
    }

    fn left_on(&self, device: DeviceId) -> Vec<Left> {
        let own = self.left.range((device, 0)..=(device, u32::MAX));
        own.map(|((_, crtc), at)| Left { connector: handle(*at), crtc: from_u32(*crtc).unwrap() }).collect()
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
        let transform = self.dice.one_in(2).then_some(Turn::Quarter);
        self.said.push(Display { transform, ..say(serial, mode, r#use) });
        self.note(format!("of {serial} is said: mode {mode:?}, {:?} and {transform:?}", r#use));
        self.staying.retain(|at, _| self.sockets[*at] != Some(serial));
        self.refusals.clear();
        if self.dice.one_in(3) {
            self.displays.try_out(&self.said);
        }
        self.displays.set_said(&self.said);
    }

    /// How a monitor is to be turned.
    fn turn(&self, serial: usize) -> Option<Turn> {
        self.said.iter().find(|said| said.serial == Some(serial.to_string()))?.transform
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

    /// What a display is to be lit with, turned as it is said now.
    fn draw_first(&mut self, id: OutputId) {
        let serial = self.displays.ready(id).map(|screen| screen.serial);
        let turn = serial.map(|serial| self.turn(serial));
        self.displays.ready(id).into_iter().for_each(|screen| screen.first = turn);
    }

    /// The compositor has the first picture of a display, or of all.
    fn answer_for(&mut self, all: bool) {
        for id in self.coming.keys().copied().collect::<Vec<_>>() {
            if !self.coming[&id] && (all || self.dice.one_in(2)) {
                self.coming.insert(id, true);
                self.told.push(format!("{id:?} is ready"));
                self.draw_first(id);
            }
        }
    }

    /// The session is locked, and what was drawn before is drawn again.
    fn lock(&mut self) {
        self.note("locked".into());
        self.displays.lock();
        let old = self.displays.screens().any(|screen| screen.first.is_some());
        self.check(!old, "a picture from before the lock is kept");
        let answered = self.coming.iter().filter(|(_, answered)| **answered).map(|(id, _)| *id);
        for id in answered.collect::<Vec<_>>() {
            self.draw_first(id);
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
                    self.disturbed = self.devices();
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
                    let failed = self.displays.entries.get(&self.key(at)).map_or(0, |entry| entry.failed);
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
                let (nth, overlaid) = (self.dice.below(SOCKETS), self.dice.one_in(2));
                let id = self.displays.lit().nth(nth).map(|screen| screen.id);
                if let Some(screen) = id.and_then(|id| self.displays.lit_mut(id)) {
                    let device = screen.device;
                    let plain = self.displays.plain(device);
                    let screen = id.and_then(|id| self.displays.lit_mut(id));
                    screen.into_iter().for_each(|screen| screen.overlaid = overlaid && !plain);
                }
            }
            5 => self.come_home(),
            6 => {
                let free = self.displays.lit().find(|screen| !screen.flies).map(|screen| screen.id);
                if let Some(id) = free
                    && let Some(device) = self.displays.lit_mut(id).map(|screen| screen.device)
                    && self.displays.ours(device)
                    && let Some(screen) = self.displays.lit_mut(id)
                {
                    screen.flies = true;
                    let new = self.waits.insert(id);
                    self.check(new, "the compositor gives another frame to a display that it waits for");
                }
            }
            7 if std::mem::take(&mut self.news) => self.stirred(),
            8..=10 => self.seen(),
            _ => {
                let devices: Vec<_> = self.devices().into_iter().collect();
                let device = devices[self.dice.below(devices.len())];
                self.finish_on(device);
            }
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
        for device in self.devices() {
            for crtc in (100..100 + self.pipes).map(|n| from_u32(n).unwrap()) {
                self.displays.at(device, crtc).into_iter().for_each(|screen| screen.home = true);
            }
        }
    }

    fn seen(&mut self) {
        if !self.flips.is_empty() && !self.away {
            let (device, crtc) = self.flips.remove(self.dice.below(self.flips.len()));
            let on = |((on, key), entry): (&Key, &Entry<Fake>)| match &entry.place {
                Place::Screen(screen) if (*on, screen.crtc) == (device, crtc) => Some(handle(*key as usize - 1)),
                _ => None,
            };
            let connector = self.displays.entries.iter().find_map(on);
            self.note(format!("seen on {connector:?}"));
            connector.into_iter().for_each(|connector| self.displays.seen(device, connector));
            let kept = self.displays.known().any(|screen| screen.first.is_some());
            self.check(!kept, "a first picture is kept that will never be shown");
        }
        // The other kind of picture that is seen.
        if !self.away {
            let on = &self.on;
            let screens = self.displays.screens_mut();
            let landed = screens
                .filter(|screen| screen.flies && screen.home && on.contains_key(&(screen.device, screen.crtc.into())));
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
        for (device, card) in &self.displays.cards {
            let of_plain = card.plain.map(|key| self.displays.entries.get(&(*device, key)).map(|entry| &entry.place));
            let wants_room = matches!(of_plain, None | Some(Some(Place::Waits | Place::Preparing)));
            self.check(wants_room, "the others do without their planes, for a display that does not need it");
        }
        if !self.away {
            let homes: BTreeMap<_, _> =
                self.displays.pipes().filter(|it| it.known).map(|screen| (screen.own.pipe(), screen.id)).collect();
            for (crtc, id) in &self.on {
                let is_known = homes.get(crtc) == Some(id);
                let said = if is_known { self.displays.shows(*id) } else { self.displays.shows_gone() };
                self.check(said, &format!("{id:?} is seen on {crtc:?}, known there: {is_known}, and nobody says so"));
            }
        }
        let mut pipes: Vec<_> = self.displays.pipes().map(|screen| screen.own.pipe()).collect();
        let leaving = self.displays.cards.values().flat_map(|card| &card.leaving);
        pipes.extend(leaving.map(|gone| gone.own.pipe()));
        self.check(pipes.iter().collect::<BTreeSet<_>>().len() == pipes.len(), "two displays have the same pipe");
        for ((device, key), entry) in &self.displays.entries {
            let at = *key as usize - 1;
            self.check(self.cards[at] == *device, "a display is on the wrong card");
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
        self.stirred();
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
        // One that the driver has refused to clear away stays.
        let stays = self.left.keys().all(|(device, _)| self.unclear.contains(device));
        self.check(stays, "something of another session is still seen");
        self.check(self.waits.is_empty(), "the compositor waits for a frame that nobody tells it of");
        self.check(self.coming.is_empty(), "the compositor waits for a display that does not come");
        let lit = |at: usize| self.displays.entries.get(&self.key(at)).map(|entry| &entry.place);
        let there = self.sockets.iter().flatten().filter(|serial| **serial != HEADSET).count();
        self.check(self.displays.offers().len() == there, "a monitor has no number");
        self.check(self.displays.keeps_to(0) == Some(Ok(())), "nobody hears that nothing more happens");
        let (mut dark, mut unused) = (BTreeMap::<_, usize>::new(), BTreeMap::<_, usize>::new());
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
                    self.displays.pipes_of(self.cards[at]).count() == self.pipes as usize
                }
                (Some(serial), Some(Place::Screen(screen))) => {
                    let on = self.wishes[&at].0;
                    let light = if on { Light::Lit } else { Light::Off };
                    let told = self.lit.get(&screen.id) == Some(&on);
                    let takes = takes(serial, screen.own.mode) == (true, true);
                    let is_on = self.on.get(&screen.own.pipe()) == Some(&screen.id);
                    let shows = self.displays.shows(screen.id) == on;
                    screen.light == light && screen.known && told && (takes || !on) && is_on == on && shows
                }
                (Some(serial), Some(Place::Waits)) if self.is_said_off(serial) => {
                    *unused.entry(self.cards[at]).or_default() += usize::from(serial < HOPELESS);
                    is_used || off == 1
                }
                (Some(_), Some(Place::Waits)) => {
                    *dark.entry(self.cards[at]).or_default() += 1;
                    true
                }
                _ => false,
            };
            self.check(is_right, &format!("socket {at} is not right in the end: {:?}", self.sockets));
        }
        let known: BTreeSet<_> = self.displays.known().map(|screen| (screen.pipe(), screen.id)).collect();
        let gone = self.on.iter().any(|(crtc, id)| !known.contains(&(*crtc, *id)));
        self.check(
            self.displays.shows_gone() == gone || (!self.unclear.is_empty() && !gone),
            "a pipe of a display that is gone is on, or is said to be",
        );
        for device in self.devices() {
            let on = (0..SOCKETS).filter(|at| self.cards[*at] == device).filter_map(|at| self.sockets[at]);
            let wanted = on.filter(|serial| *serial < HOPELESS).count();
            // Nobody knows that one is hopeless before it is to be lit, so it can have a pipe while it is off.
            let hopeless = self.displays.pipes_of(device).filter(|screen| screen.own.serial == HOPELESS).count();
            let pipes = self.pipes as usize - hopeless;
            let [dark, unused] = [&dark, &unused].map(|counted| counted.get(&device).copied().unwrap_or_default());
            self.check(dark == (wanted - unused).saturating_sub(pipes), "a display is dark although there is a pipe");
        }
    }
}

#[test]
fn any_row_of_events_leaves_each_display_right_and_those_that_stay_untouched() {
    // Here a card can be looked at long before anybody hears of what was unplugged. In 1 of 12,000 more rows, that of seed 5826, a
    // monitor gets another number by that, the exception in the rules.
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

/// What the thread of the first card is given to do, one after the other, when these were left lit and the driver refuses the
/// first mode as often as is said here.
fn steps_after(left: &[(usize, u32)], sockets: [Option<usize>; SOCKETS], refuses: usize) -> Vec<String> {
    let mut displays = on_one_card();
    let mut world = World { sockets, pipes: 2, ..World::new(1) };
    let mut steps = Vec::new();
    let mut refusals = refuses;
    loop {
        for news in displays.take_news() {
            if let News::Comes(id) = news {
                displays.ready(id);
            }
        }
        let Some(step) = displays.next(FIRST) else { return steps };
        match step {
            Step::Clear { takes_over } => {
                assert!(takes_over);
                let left =
                    left.iter().map(|(at, crtc)| Left { connector: handle(*at), crtc: from_u32(*crtc).unwrap() });
                displays.cleared(FIRST, Ok(left.collect()));
            }
            Step::Look { .. } => {
                let there = (0..SOCKETS).filter(|at| world.sockets[*at].is_some()).map(handle);
                let found = there.map(|connector| (connector, world.found(connector))).collect();
                displays.looked(FIRST, found, false);
            }
            Step::Prepare(what) => {
                let (at, crtc) = (socket(what.connector), u32::from(what.crtc));
                steps.push(format!("prepare {at} on {crtc} from {}", what.first));
                let own = Fake {
                    device: FIRST,
                    crtc: what.crtc,
                    id: what.id,
                    serial: 0,
                    mode: what.first,
                    home: true,
                    overlaid: false,
                    flies: false,
                    first: None,
                };
                displays.prepared(FIRST, what.connector, Ok((own, what.first)));
            }
            Step::Light { connector, .. } => {
                steps.push(format!("light {}", socket(connector)));
                let result = if refusals > 0 { Err(Refusal::Driver("no".into())) } else { Ok(()) };
                refusals = refusals.saturating_sub(1);
                displays.set(FIRST, connector, &result);
                displays.seen(FIRST, connector);
            }
            Step::Free(pipes) => {
                steps.push(format!("free {:?}", pipes.into_iter().map(u32::from).collect::<Vec<_>>()));
                displays.freed(FIRST);
            }
            Step::PutOut(_) => displays.off(FIRST, &Ok(())),
            Step::Test(_) | Step::Darken { .. } => panic!("nobody asked for that"),
        }
        world.refusals.clear();
    }
}

#[test]
fn what_another_session_has_left_lit_stays_until_its_display_is_lit() {
    // On the pipe that it has, also when that is not the first one.
    assert_eq!(steps_after(&[(0, 101)], [Some(0), None, None], 0), ["prepare 0 on 101 from 0", "light 0"]);
    let steps = steps_after(&[(0, 101), (1, 100)], [Some(0), Some(1), None], 0);
    assert_eq!(steps.iter().filter(|step| step.starts_with("prepare")).count(), 2, "{steps:?}");
    assert!(steps.contains(&"prepare 0 on 101 from 0".into()) && steps.contains(&"prepare 1 on 100 from 0".into()));
    assert!(!steps.iter().any(|step| step.starts_with("free")), "{steps:?}");
}

#[test]
fn what_nobody_takes_over_goes_and_so_does_what_is_in_the_way() {
    // Nothing is on that connector any more.
    let steps = steps_after(&[(0, 100), (1, 101)], [Some(0), None, None], 0);
    assert_eq!(steps, ["free [101]", "prepare 0 on 100 from 0", "light 0"]);
    // The same mode once more without it, and only then the next one.
    let steps = steps_after(&[(0, 100)], [Some(0), None, None], 2);
    let first = ["prepare 0 on 100 from 0", "light 0"];
    assert_eq!(steps[..5], [&first[..], &["free [100]"], &first].concat());
    assert_eq!(steps[5..], ["prepare 0 on 100 from 1", "light 0"]);
}

#[test]
fn a_connector_that_is_never_quiet_keeps_no_old_picture() {
    let world = World::new(1);
    let mut displays = on_one_card();
    assert!(matches!(displays.next(FIRST), Some(Step::Clear { .. })));
    displays.cleared(FIRST, Ok(vec![Left { connector: handle(1), crtc: from_u32(101).unwrap() }]));
    assert!(matches!(displays.next(FIRST), Some(Step::Look { .. })));
    displays.stirred(FIRST);
    displays.looked(FIRST, vec![(handle(1), world.found(handle(1)))], false);
    assert!(matches!(displays.next(FIRST), Some(Step::Free(_))));
}

#[test]
fn a_card_that_comes_later_is_cleared() {
    let mut displays = on_one_clear_card();
    displays.add_card(SECOND);
    assert!(matches!(displays.next(SECOND), Some(Step::Clear { takes_over: false })));
}

#[test]
fn all_cards_of_the_start_are_taken_over_however_long_they_take_to_open() {
    for goes_away in [false, true] {
        let mut displays = on_one_card();
        displays.opens(SECOND);
        assert!(matches!(displays.next(FIRST), Some(Step::Clear { takes_over: true })));
        displays.cleared(FIRST, Ok(Vec::new()));
        if goes_away {
            displays.pause();
            displays.resume();
        }
        displays.add_card(SECOND);
        let Some(Step::Clear { takes_over }) = displays.next(SECOND) else { panic!("it is not cleared") };
        assert_eq!(takes_over, !goes_away);
        displays.drop_card(SECOND);
        displays.opens(SECOND);
        displays.add_card(SECOND);
        assert!(matches!(displays.next(SECOND), Some(Step::Clear { takes_over: false })), "it came later");
    }
}

/// The last picture of the login screen stays until no display of the start is still to be found.
#[test]
fn the_displays_are_searched_until_each_card_of_the_start_has_said_all() {
    let mut displays = on_one_card();
    displays.opens(SECOND);
    assert!(displays.next(FIRST).is_some());
    displays.cleared(FIRST, Ok(Vec::new()));
    let look = |displays: &mut Displays<Fake>, device, sockets: &[usize], others| {
        assert!(matches!(displays.next(device), Some(Step::Look { .. })));
        let found = sockets.iter().map(|at| (handle(*at), Found::Nothing)).collect();
        displays.looked(device, found, others);
    };
    look(&mut displays, FIRST, &[0], true);
    look(&mut displays, FIRST, &[1], false);
    assert!(displays.are_searched(), "the second card is still being opened");
    displays.add_card(SECOND);
    assert!(displays.are_searched(), "nobody has asked it");
    assert!(displays.next(SECOND).is_some());
    displays.cleared(SECOND, Ok(Vec::new()));
    look(&mut displays, SECOND, &[0], true);
    assert!(displays.are_searched(), "one of its connectors was asked");
    look(&mut displays, SECOND, &[1], false);
    assert!(!displays.are_searched());
}

#[test]
fn a_card_that_cannot_be_opened_is_not_waited_for() {
    let mut displays = on_one_card();
    displays.opens(SECOND);
    assert!(displays.next(FIRST).is_some());
    displays.cleared(FIRST, Ok(Vec::new()));
    assert!(displays.next(FIRST).is_some());
    displays.looked(FIRST, Vec::new(), false);
    assert!(displays.are_searched());
    displays.stays_closed(SECOND);
    assert!(!displays.are_searched());
}

#[test]
fn a_session_that_begins_away_from_the_seat_takes_over_when_it_gets_there() {
    let mut displays = on_one_card();
    displays.wait();
    assert!(displays.next(FIRST).is_none());
    displays.resume();
    assert!(matches!(displays.next(FIRST), Some(Step::Clear { takes_over: true })));
    displays.pause();
    displays.cleared(FIRST, Err(Refusal::Taken));
    displays.resume();
    assert!(matches!(displays.next(FIRST), Some(Step::Clear { takes_over: false })), "it can be of anybody now");
}

#[test]
fn a_card_that_another_program_took_without_a_word_is_asked_for_again() {
    let mut displays = on_one_clear_card();
    displays.add_card(SECOND);
    assert!(displays.next(SECOND).is_some());
    displays.cleared(SECOND, Ok(Vec::new()));
    displays.taken(SECOND);
    assert!(displays.ours(FIRST) && !displays.ours(SECOND));
    for result in [Err(Refusal::Taken), Ok(Vec::new())] {
        assert!(matches!(displays.next(SECOND), Some(Step::Clear { takes_over: false })));
        displays.cleared(SECOND, result);
    }
    assert!(displays.ours(SECOND));
}

#[test]
fn a_card_that_goes_while_it_is_asked_for_is_not_asked_again() {
    let mut displays = on_one_clear_card();
    displays.add_card(SECOND);
    assert!(matches!(displays.next(SECOND), Some(Step::Clear { .. })));
    displays.card_gone(SECOND);
    displays.cleared(SECOND, Err(Refusal::Taken));
    assert!(displays.next(SECOND).is_none());
    assert!(!displays.at_work(SECOND));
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
    world.stirred();
    assert!(world.begin());
    assert!(matches!(world.doing.get(&FIRST), Some(Doing::Look(..))));
    let gone = world.displays.card_gone(FIRST);
    assert_eq!(gone, [Change::Gone { name: "DP-0".into(), id: OutputId::new(1) }]);
    world.finish();
    world.stirred();
    assert!(world.begin(), "its display is put out");
    world.finish();
    assert!(!world.begin());
    assert_eq!(world.displays.known().count(), 0);
}

#[test]
fn a_display_whose_mode_was_set_across_a_look_at_another_terminal_is_not_lit_yet() {
    let mut world = World::new(1);
    world.obeys = true;
    while !matches!(world.doing.get(&FIRST), Some(Doing::Light(_))) {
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
        let Some(Step::Test(wants)) = world.displays.next(FIRST) else { panic!("the driver is not asked") };
        world.displays.tested(FIRST, Ok(()));
        assert_eq!(world.displays.take_answer(), Some(Ok(())));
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
    let mut displays = on_one_clear_card();
    let said = Display { model: Some("Model".into()), connector: Some("DP-1".into()), ..say(0, Some(1), Use::Extend) };
    displays.set_said(&[said]);
    let twin = |at: usize| {
        let pipes = vec![from_u32(100).unwrap(), from_u32(101).unwrap()];
        (handle(at), Found::Monitor(Box::new(Monitor::fake("0", &format!("DP-{at}"), 2, pipes))))
    };
    let first =
        |displays: &Displays<Fake>, at: usize| number(&displays.entries[&(FIRST, handle(at).into())].monitor.modes[0]);
    assert!(matches!(displays.next(FIRST), Some(Step::Look { .. })));
    displays.looked(FIRST, vec![twin(0)], false);
    assert_eq!(first(&displays, 0), 1, "it is the only one like that");
    let Some(Step::Prepare(what)) = displays.next(FIRST) else { panic!("it is not made ready") };
    let own = Fake {
        device: FIRST,
        crtc: what.crtc,
        id: what.id,
        serial: 0,
        mode: 1,
        home: true,
        overlaid: false,
        flies: false,
        first: None,
    };
    displays.prepared(FIRST, what.connector, Ok((own, 0)));
    displays.looked(FIRST, vec![twin(1)], false);
    assert_eq!([first(&displays, 0), first(&displays, 1)], [1, 1]);
    assert!(
        matches!(displays.entries[&(FIRST, handle(0).into())].place, Place::Screen(_)),
        "the first one is not touched"
    );
}

/// Two monitors of the same kind that say the same of themselves.
#[test]
fn a_wish_for_a_display_is_not_one_for_its_twin() {
    let mut displays = on_one_clear_card();
    let twin = |at: usize| {
        let monitor = Monitor::fake("0", &format!("DP-{at}"), 1, vec![from_u32(100).unwrap(), from_u32(101).unwrap()]);
        (handle(at), Found::Monitor(Box::new(monitor)))
    };
    assert!(matches!(displays.next(FIRST), Some(Step::Look { .. })));
    displays.looked(FIRST, vec![twin(0), twin(1)], false);
    let mut prepared = Vec::new();
    while let Some(step) = displays.next(FIRST) {
        match step {
            Step::Prepare(what) => {
                prepared.push((what.connector, what.id));
                displays.prepared(FIRST, what.connector, Err(Refusal::Driver("no".into())));
            }
            _ => drop(displays.looked(FIRST, vec![twin(0), twin(1)], false)),
        }
    }
    assert_eq!(prepared, [(handle(0), OutputId::new(1).unwrap()), (handle(1), OutputId::new(2).unwrap())]);
    displays.power(OutputId::new(2).unwrap(), false);
    let lights: Vec<_> = displays.entries.values().map(|entry| entry.on).collect();
    assert_eq!(lights, [true, false]);
}

/// Two cards with a socket each on the second and two on the first, and both displays of the first lit.
fn on_two_cards() -> World {
    let mut world = World::new(2);
    (world.cards, world.sockets, world.obeys, world.pipes) =
        ([FIRST, FIRST, SECOND], [Some(0), Some(1), None], true, 2);
    settled(&mut world);
    world
}

#[test]
fn a_monitor_that_moves_to_another_card_is_the_same_display() {
    let mut world = on_two_cards();
    let id = world.numbers[&0];
    for sockets in [[None, Some(1), Some(0)], [Some(0), Some(1), None]] {
        (world.sockets, world.staying) = (sockets, BTreeMap::new());
        // The card that it is on now is the first to hear of it.
        for device in [SECOND, FIRST] {
            world.displays.stirred(device);
            world.begin_on(device);
            world.finish_on(device);
        }
        settled(&mut world);
        assert_eq!(world.numbers[&0], id);
        assert!(world.displays.known().any(|screen| screen.id == id && screen.serial == 0));
    }
}

#[test]
fn a_card_that_does_not_answer_keeps_nobody_from_the_other() {
    let mut world = on_two_cards();
    world.displays.stirred(FIRST);
    assert!(world.begin_on(FIRST));
    (world.sockets[2], world.staying) = (Some(2), BTreeMap::new());
    world.displays.stirred(SECOND);
    for _ in 0..40 {
        world.answer_for(true);
        world.begin_on(SECOND);
        world.finish_on(SECOND);
        world.seen();
        world.hear();
    }
    assert!(world.doing.contains_key(&FIRST));
    assert_eq!(world.displays.known().filter(|screen| screen.device == SECOND).count(), 1);
}

#[test]
fn a_card_that_goes_takes_only_its_own_displays_and_comes_back_with_them() {
    let mut world = on_two_cards();
    (world.sockets[2], world.staying) = (Some(2), BTreeMap::new());
    settled(&mut world);
    let id = world.numbers[&2];
    for _ in 0..5 {
        assert!(!world.displays.is_empty(SECOND));
        assert_eq!(world.displays.card_gone(SECOND), [Change::Gone { name: "DP-2".into(), id: Some(id) }]);
        world.staying.remove(&2);
        while world.begin_on(SECOND) {
            world.finish_on(SECOND);
        }
        assert!(world.displays.is_empty(SECOND));
        assert_eq!(world.displays.known().count(), 2);
        world.displays.drop_card(SECOND);
        world.hear();
        world.displays.add_card(SECOND);
        world.refusals.clear();
        assert!(!world.displays.is_empty(SECOND), "nobody has looked");
        settled(&mut world);
        assert!(world.displays.known().any(|screen| screen.id == id && screen.device == SECOND));
    }
}

#[test]
fn a_set_is_only_taken_when_each_card_takes_its_part() {
    for (second, answer) in [(Ok(()), Ok(())), (Err("no".to_owned()), Err("no".to_owned()))] {
        let mut world = on_two_cards();
        (world.sockets[2], world.staying) = (Some(2), BTreeMap::new());
        settled(&mut world);
        world.displays.try_out(&[say(0, Some(1), Use::Extend), say(2, Some(0), Use::Extend)]);
        for device in [FIRST, SECOND] {
            let Some(Step::Test(Ok(wants))) = world.displays.next(device) else { panic!("{device:?} is not asked") };
            assert_eq!(wants.len(), 1, "each is asked for its own");
        }
        world.displays.tested(FIRST, Ok(()));
        assert_eq!(world.displays.take_answer(), None, "the other one has not answered");
        world.displays.tested(SECOND, second);
        assert_eq!(world.displays.take_answer(), Some(answer));
        world.displays.try_out(&[]);
        assert!(world.displays.next(FIRST).is_some());
        world.displays.tested(FIRST, Ok(()));
        world.displays.card_gone(SECOND);
        assert_eq!(world.displays.take_answer(), Some(Ok(())), "a card that is gone is not waited for");
    }
}

#[test]
fn a_set_waits_for_a_card_that_is_still_cleared() {
    let mut world = on_two_cards();
    world.displays.drop_card(SECOND);
    world.displays.add_card(SECOND);
    world.displays.try_out(&[say(0, Some(1), Use::Extend)]);
    assert!(world.begin_on(FIRST));
    world.finish_on(FIRST);
    assert_eq!(world.displays.take_answer(), None, "the other one has not even been cleared");
    while world.begin_on(SECOND) {
        world.finish_on(SECOND);
    }
    assert_eq!(world.displays.take_answer(), Some(Ok(())));
}

#[test]
fn what_is_put_out_on_one_card_goes_when_the_other_has_something() {
    let mut world = on_two_cards();
    (world.sockets, world.staying) = ([Some(0), None, None], BTreeMap::new());
    world.said = vec![say(0, None, Use::Off)];
    world.displays.set_said(&world.said);
    assert_eq!(settled(&mut world), [(0, 0)]);
    (world.sockets, world.staying) = ([Some(0), None, Some(1)], BTreeMap::new());
    assert_eq!(settled(&mut world), [(1, 1)]);
}

#[test]
fn a_monitor_of_the_last_session_has_the_number_that_was_said_for_it() {
    let id = |number| OutputId::new(number).unwrap();
    let identity = |serial: usize| Monitor::fake(&format!("{serial}"), "DP-7", MODES as u16, Vec::new()).identity;
    let known = [(id(9), identity(1)), (id(4), identity(2)), (id(6), identity(0))];
    let said = |world: &World, numbers: Vec<(OutputId, OutputId)>| {
        let of = |had| numbers.iter().find(|(old, _)| *old == id(had)).unwrap().1;
        assert_eq!(numbers.iter().map(|(_, new)| *new).collect::<BTreeSet<_>>().len(), known.len());
        assert_eq!([world.numbers[&0], world.numbers[&1]], [of(6), of(9)]);
        of(4)
    };
    for is_early in [true, false] {
        let mut world = World::new(2);
        (world.cards, world.obeys, world.pipes) = ([FIRST, FIRST, SECOND], true, 2);
        let early = is_early.then(|| world.displays.recall(&known));
        world.sockets = [Some(0), Some(1), None];
        settled(&mut world);
        let numbers = early.unwrap_or_else(|| world.displays.recall(&known));
        let away = said(&world, numbers);
        // The one that was away comes later.
        (world.sockets[2], world.staying) = (Some(2), BTreeMap::new());
        settled(&mut world);
        assert_eq!(world.numbers[&2], away);
    }
}
