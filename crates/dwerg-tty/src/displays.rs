//! Which display is lit on which connector, and what is to be done next to get from what is there to what should be. There is
//! no device, thread or clock in here: [`Displays::next`] says what the `display` thread is to do, and hears afterwards what
//! became of it. It is one thing at a time for each card, chosen when its thread is free, so nothing waits that is out of date by
//! then.
//!
//! The rules it keeps:
//!
//! * A display that stays, lit and in its place, is in [`Displays::known`] through anything that happens to the others or to the
//!   session.
//! * What the driver says while another session has the card is no refusal.
//! * What is gone is worked out before what is new, so a monitor that moves to another connector keeps its number, also on
//!   another card. The exception is one that goes to another card and back while the kernel says nothing of either: the one card
//!   is looked at while it is there and the other when it is back. Then there are two alike, and the second has a number of its
//!   own, which the monitor may get in its next place.
//! * What happens to one card is nothing to the displays of the others. All of them have the same settings and numbers.
//! * Each mode of a monitor is tried once, until something is different.
//! * What the settings say of a display changes its mode when they change, and never because another one comes or goes.
//! * One that the settings put out of use goes when another one is known, and never as the last.
//! * A display that is to be off is known and keeps its pipe, but nothing sets a mode on it.
//! * A display that is new is [named](News::Comes) to the compositor and waits for its first picture, while everything else goes
//!   on. Whatever ends that but the light is [said](News::StaysAway) as well.
//! * What another session has left lit when this one begins stays until its display is lit, and goes when that will not be. Whatever
//!   the driver refuses beside it is tried once more without it.

use std::collections::{BTreeMap, BTreeSet};

use dwerg_comp::{
    backend::{Offer, OfferedMode, transform},
    output::{Identity, recognise},
};
use dwerg_render::{DeviceId, OutputId};
use dwerg_settings::{Display, Use, Vary, of_monitors};
use smithay::{
    reexports::drm::control::{Mode, ModeTypeFlags, connector, crtc},
    utils::Transform,
};

use crate::{
    monitor::{Found, Monitor, rate},
    takeover::Left,
    trial::Want,
    work::Refusal,
};

/// How often in a row the same mode is set again for a link that fails.
const RELIGHTS: u8 = 3;

/// The screen of a display that has a pipe, as far as it matters here.
pub trait Pipe {
    /// Whether no other thread has a part of it.
    fn at_home(&self) -> bool;
    /// Whether something of it is on an overlay plane.
    fn overlaid(&self) -> bool;
    /// Its mode is set again, and what it was given to show is not seen any more. Says whether the compositor waits to hear
    /// of that.
    fn lose_frame(&mut self) -> bool;
    /// Its pipe is off, and the kernel has none of its pictures any more.
    fn goes_dark(&mut self);
    /// What it was to be lit with is not to be seen.
    fn forget_first(&mut self);
}

impl<S: Pipe> Pipe for Box<S> {
    fn at_home(&self) -> bool {
        (**self).at_home()
    }

    fn lose_frame(&mut self) -> bool {
        (**self).lose_frame()
    }

    fn goes_dark(&mut self) {
        (**self).goes_dark();
    }

    fn forget_first(&mut self) {
        (**self).forget_first();
    }

    fn overlaid(&self) -> bool {
        (**self).overlaid()
    }
}

/// How far a screen is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Light {
    /// Its pipe is off.
    Off,
    /// Its mode is to be set again, and an old picture may be seen until then.
    Dark,
    /// Its mode is being set, or its picture was not seen yet.
    Coming,
    Lit,
    /// Its pipe is being switched off.
    Going,
}

/// How far the first picture of a display is that the compositor does not know yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum First {
    /// The compositor has not heard of the display in this mode.
    Unasked,
    Asked,
    /// It has answered.
    Ready,
}

struct Screen<S> {
    id: OutputId,
    crtc: crtc::Handle,
    light: Light,
    first: First,
    /// The compositor knows it. It goes on doing so while the display is lit anew.
    known: bool,
    /// Whether the compositor was told that it is lit. It takes one that is new for that.
    told_on: Option<bool>,
    own: S,
}

enum Place<S> {
    /// For its turn, for a pipe, or for the others to give up their overlay planes.
    Waits,
    /// The `display` thread makes it ready.
    Preparing,
    Screen(Screen<S>),
    /// The driver takes none of its modes.
    Refused,
}

/// A connector, by its card.
type Key = (DeviceId, u32);

/// A monitor, and what its display is doing.
struct Entry<S> {
    connector: connector::Handle,
    monitor: Monitor,
    /// What the settings say of it.
    said: Display,
    /// The mode it has, or from which on they are tried.
    mode: usize,
    /// How often its mode was set again in a row since its link had failed.
    failed: u8,
    /// Its link has failed before its picture was seen, so its mode is set again after that.
    relight: bool,
    /// It was looked at again beside one that says the same of itself.
    compared: bool,
    /// There is no pipe for it, and that was said.
    left_out: bool,
    /// Whether it is to be lit, also while it has no screen.
    on: bool,
    /// Nobody could have a wish for it yet, since the compositor never knew it.
    new: bool,
    /// The number of its display, once it was given one.
    id: Option<OutputId>,
    place: Place<S>,
}

/// A screen of a display that is gone, or that gets another mode.
struct Leaving<S> {
    crtc: crtc::Handle,
    /// Its picture may still be seen.
    shows: bool,
    own: S,
}

/// Something for the `display` thread.
pub enum Step<S> {
    /// Takes the card, and clears away what another session has left on it. With `takes_over` what is lit stays so.
    Clear { takes_over: bool },
    /// Switches pipes off that another session has left lit.
    Free(Vec<crtc::Handle>),
    /// Asks what is on the connectors. Something was connected to the known ones, and the asked ones need not be asked again.
    Look { known: Vec<connector::Handle>, asked: Vec<connector::Handle> },
    /// Asks the driver whether it would have these displays together, or says why they cannot be.
    Test(Result<Vec<Want>, String>),
    /// Makes a display ready in one of the modes of its monitor from the first on.
    Prepare(Box<Prepare>),
    /// Sets the mode of [`Displays::on`] this connector. If the compositor waits for a frame of this output, nobody will see
    /// that one any more, and it has to hear so.
    Light { connector: connector::Handle, unseen: Option<OutputId> },
    /// Switches the pipe of [`Displays::on`] this connector off, for a display that is to stay dark. For `unseen` see
    /// [`Light`](Self::Light).
    Darken { connector: connector::Handle, unseen: Option<OutputId> },
    /// Switches a display off that is gone.
    PutOut(S),
}

pub struct Prepare {
    /// When its rate varies.
    pub vary: Vary,
    pub connector: connector::Handle,
    pub crtc: crtc::Handle,
    pub id: OutputId,
    pub monitor: Monitor,
    pub first: usize,
    /// Another display uses overlay planes, which it could do without.
    pub crowded: bool,
    /// Another session has left something lit, which could go off. Then only the first mode is tried.
    pub beside: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum AtWork {
    Clear,
    Free,
    Look,
    /// With the number of the question.
    Test(u64),
    Prepare(OutputId, crtc::Handle),
    Light,
    Darken,
    PutOut,
}

/// What the compositor is to hear of displays it does not know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum News {
    /// It is ready in its mode, or in another one than before, and waits for its first picture.
    Comes(OutputId),
    /// It will not be lit, or not soon.
    StaysAway(OutputId),
}

/// What there is to say of a look.
#[derive(Debug, PartialEq)]
pub enum Change {
    Came(connector::Handle),
    Gone { name: String, id: Option<OutputId> },
}

/// What is so of one card and its displays, and of no other.
struct Card<S> {
    /// Those with something on them that is no display for a desktop.
    others: Vec<connector::Handle>,
    /// They are switched off, and their pipes are free after that.
    leaving: Vec<Leaving<S>>,
    /// The pipe that is being switched off for good, if something may still be seen on it.
    going: Option<crtc::Handle>,
    /// Those that could not be, and that no other display has got since.
    stuck: Vec<crtc::Handle>,
    at_work: Option<AtWork>,
    /// Another session had the displays, and what it left on the card is still to be cleared away.
    foreign: bool,
    /// What is lit there stays until this session has a picture for it.
    takes_over: bool,
    /// What it has left there that is still lit.
    left: Vec<Left>,
    /// All of its connectors were asked once, or it stirs all the time.
    met_all: bool,
    /// The connectors that were asked since the card was taken, however often it has stirred.
    met: BTreeSet<u32>,
    /// Nothing of that is to stay, since the driver has refused something beside it.
    frees: bool,
    /// The card is not in the machine any more.
    gone: bool,
    /// The kernel has said that something is different.
    look: bool,
    /// The connectors that were asked since.
    asked: Vec<connector::Handle>,
    /// The last step was a look.
    looked: bool,
    /// For the display on this connector, which had no room, all others do without overlay planes until it was tried again.
    plain: Option<u32>,
}

/// A question to the drivers, each for the displays of its own card.
struct Trial {
    number: u64,
    /// What is to be said of the displays if all would have that.
    said: Vec<Display>,
    /// Those that are still to be asked.
    ask: BTreeSet<DeviceId>,
    /// Those that were, and have not answered.
    asked: BTreeSet<DeviceId>,
    /// What the first one has against it.
    refused: Option<String>,
}

pub struct Displays<S> {
    entries: BTreeMap<Key, Entry<S>>,
    cards: BTreeMap<DeviceId, Card<S>>,
    /// What the settings say of displays.
    said: Vec<Display>,
    trial: Option<Trial>,
    /// How many questions there were.
    trials: u64,
    /// All displays of this session, the one that was seen last at the end.
    numbers: Vec<(OutputId, Identity)>,
    /// Another session has the displays.
    paused: bool,
    /// The first card was taken. What is lit on one that comes later can be of anybody, or be a picture of this session.
    has_begun: bool,
    /// The others of the start, which are still being opened.
    opening: BTreeSet<DeviceId>,
    /// [`known`](Self::known) says something else.
    changed: bool,
    /// Whether a display that comes is to be lit.
    lights_new: bool,
    /// Those the compositor was told of, and that it does not know yet.
    named: BTreeSet<OutputId>,
}

impl<S> Default for Card<S> {
    fn default() -> Self {
        Self {
            others: Vec::new(),
            leaving: Vec::new(),
            going: None,
            stuck: Vec::new(),
            at_work: None,
            foreign: true,
            takes_over: false,
            left: Vec::new(),
            met_all: false,
            met: BTreeSet::new(),
            frees: false,
            gone: false,
            look: true,
            asked: Vec::new(),
            looked: false,
            plain: None,
        }
    }
}

impl<S> Card<S> {
    /// Whether nobody can say yet what is on its connectors.
    fn is_to_look(&self) -> bool {
        self.look || self.foreign || matches!(self.at_work, Some(AtWork::Look | AtWork::Clear))
    }

    /// Something is different on its connectors.
    fn stirred(&mut self) {
        self.look = !self.gone;
        self.asked.clear();
    }
}

impl<S: Pipe> Default for Displays<S> {
    fn default() -> Self {
        Self {
            entries: BTreeMap::new(),
            cards: BTreeMap::new(),
            said: Vec::new(),
            trial: None,
            trials: 0,
            numbers: Vec::new(),
            paused: false,
            has_begun: false,
            opening: BTreeSet::new(),
            changed: false,
            lights_new: true,
            named: BTreeSet::new(),
        }
    }
}

impl<S> Entry<S> {
    fn vary(&self) -> Vary {
        self.said.vrr.unwrap_or(if self.monitor.builtin { Vary::Always } else { Vary::Games })
    }
}

impl<S: Pipe> Displays<S> {
    fn pipes(&self) -> impl Iterator<Item = &Screen<S>> {
        self.entries.values().filter_map(|entry| match &entry.place {
            Place::Screen(screen) => Some(screen),
            _ => None,
        })
    }

    fn pipes_mut(&mut self) -> impl Iterator<Item = &mut Screen<S>> {
        self.entries.values_mut().filter_map(|entry| match &mut entry.place {
            Place::Screen(screen) => Some(screen),
            _ => None,
        })
    }

    fn pipes_of(&self, device: DeviceId) -> impl Iterator<Item = &Screen<S>> {
        let own = self.entries.range((device, 0)..=(device, u32::MAX));
        own.filter_map(|(_, entry)| if let Place::Screen(screen) = &entry.place { Some(screen) } else { None })
    }

    /// A card that is being opened, which takes a while.
    pub fn opens(&mut self, device: DeviceId) {
        if !self.has_begun {
            self.opening.insert(device);
        }
    }

    /// A card that is opened. Its displays are looked for, once it is cleared of what another session may have left there.
    pub fn add_card(&mut self, device: DeviceId) {
        let takes_over = self.opening.remove(&device) || !self.has_begun;
        self.cards.insert(device, Card { takes_over, ..Card::default() });
    }

    /// One that is to be closed. Whatever it still had is gone with it.
    pub fn drop_card(&mut self, device: DeviceId) {
        self.entries.retain(|(on, _), _| *on != device);
        self.cards.remove(&device);
        self.ask_no_more(device);
    }

    /// Whether nothing hangs on a card, and nothing is left of what did.
    pub fn is_empty(&self, device: DeviceId) -> bool {
        self.entries.range((device, 0)..=(device, u32::MAX)).next().is_none()
            && self.cards.get(&device).is_none_or(|card| {
                card.at_work.is_none()
                    && card.leaving.is_empty()
                    && card.left.is_empty()
                    && (card.gone || !card.is_to_look())
            })
    }

    /// All that have a pipe, lit or about to be.
    pub fn screens(&self) -> impl Iterator<Item = &S> {
        self.pipes().map(|screen| &screen.own)
    }

    /// Pipes still displaying a picture while the worker is preparing to turn them off.
    pub fn departing(&self) -> impl Iterator<Item = &S> {
        self.cards.values().flat_map(|card| &card.leaving).filter(|gone| gone.shows).map(|gone| &gone.own)
    }

    pub fn screens_mut(&mut self) -> impl Iterator<Item = &mut S> {
        self.pipes_mut().map(|screen| &mut screen.own)
    }

    /// Those that take frames, and go on doing so.
    pub fn lit(&self) -> impl Iterator<Item = &S> {
        self.entries.values().filter(|entry| entry.on).filter_map(|entry| match &entry.place {
            Place::Screen(screen) if screen.light == Light::Lit => Some(&screen.own),
            _ => None,
        })
    }

    /// The one with this number, if it takes frames.
    pub fn lit_mut(&mut self, id: OutputId) -> Option<&mut S> {
        self.pipes_mut().find(|screen| screen.id == id && screen.light == Light::Lit).map(|screen| &mut screen.own)
    }

    /// Those the compositor is to know.
    pub fn known(&self) -> impl Iterator<Item = &S> {
        self.pipes().filter(|screen| screen.known).map(|screen| &screen.own)
    }

    /// All screens, each with when its rate varies and how it is turned.
    pub fn as_said(&mut self) -> impl Iterator<Item = (&mut S, Vary, Transform)> {
        self.entries.values_mut().filter_map(|entry| {
            let (vary, transform) = (entry.vary(), transform(&entry.said));
            if let Place::Screen(screen) = &mut entry.place { Some((&mut screen.own, vary, transform)) } else { None }
        })
    }

    /// The settings say this of displays. Says whether that is something else than before.
    pub fn set_said(&mut self, said: &[Display]) -> bool {
        if self.said == said {
            return false;
        }
        self.said = said.to_vec();
        self.look_up(true);
        true
    }

    /// Finds what is said of each display, among all of this session, so that one that is away does not leave what is said
    /// of it to another one. Those that have a screen only hear of it when the settings have changed.
    fn look_up(&mut self, changed: bool) {
        if self.said.is_empty() && !changed {
            return;
        }
        for (key, at) in self.of_each(&self.said) {
            let said = at.map(|at| self.said[at].clone()).unwrap_or_default();
            self.say(key, said, changed);
        }
    }

    /// Which of these records is for each monitor.
    fn of_each(&self, said: &[Display]) -> Vec<(Key, Option<usize>)> {
        let mut all: BTreeMap<_, _> = self.numbers.iter().cloned().collect();
        let (named, new): (Vec<_>, Vec<_>) = self.entries.iter().partition(|(_, entry)| entry.id.is_some());
        let free: Vec<_> = self
            .numbers
            .iter()
            .filter(|(id, _)| !named.iter().any(|(_, entry)| entry.id == Some(*id)))
            .cloned()
            .collect();
        let of_new: Vec<_> = new.iter().map(|(_, entry)| entry.monitor.identity.clone()).collect();
        let mut keys: BTreeMap<_, _> =
            named.iter().filter_map(|(key, entry)| Some((entry.id?, (**key, &entry.monitor.identity)))).collect();
        let mut others = Vec::new();
        for ((key, entry), id) in new.iter().zip(recognise(&free, &of_new)) {
            match id {
                Some(id) => drop(keys.insert(id, (**key, &entry.monitor.identity))),
                None => others.push((**key, entry.monitor.identity.clone())),
            }
        }
        all.extend(keys.iter().map(|(id, (_, identity))| (*id, (*identity).clone())));
        let mut keys: Vec<_> = all.keys().map(|id| keys.get(id).map(|(key, _)| *key)).collect();
        keys.extend(others.iter().map(|(key, _)| Some(*key)));
        let monitors: Vec<_> =
            all.into_values().chain(others.into_iter().map(|(_, identity)| identity)).map(Into::into).collect();
        keys.into_iter().zip(of_monitors(said, &monitors)).filter_map(|(key, at)| Some((key?, at))).collect()
    }

    /// Asks the drivers whether all displays can have what is said here of them. The last question counts.
    pub fn try_out(&mut self, said: &[Display]) {
        self.trials += 1;
        let ask = self.cards.iter().filter(|(_, card)| !card.gone).map(|(device, _)| *device).collect();
        let (number, said) = (self.trials, said.to_vec());
        self.trial = Some(Trial { number, said, ask, asked: BTreeSet::new(), refused: None });
    }

    /// The driver of a card has answered.
    pub fn tested(&mut self, device: DeviceId, result: Result<(), String>) {
        let Some(card) = self.cards.get_mut(&device) else { return };
        let work = card.at_work.take();
        if let Some(trial) = &mut self.trial
            && work == Some(AtWork::Test(trial.number))
        {
            trial.asked.remove(&device);
            trial.refused = trial.refused.take().or(result.err());
        }
    }

    /// The answer to the last question, once each driver has given its own.
    pub fn take_answer(&mut self) -> Option<Result<(), String>> {
        let trial = self.trial.take_if(|trial| trial.ask.is_empty() && trial.asked.is_empty())?;
        Some(trial.refused.map_or(Ok(()), Err))
    }

    fn ask_no_more(&mut self, device: DeviceId) {
        if let Some(trial) = &mut self.trial {
            trial.ask.remove(&device);
            trial.asked.remove(&device);
        }
    }

    /// What is to be asked of a card for that, or why it cannot be.
    fn wants(&self, device: DeviceId, all: &[Display]) -> Result<Vec<Want>, String> {
        let nothing = Display::default();
        let of: Vec<_> = self
            .of_each(all)
            .into_iter()
            .filter(|((on, _), _)| *on == device)
            .filter_map(|(key, at)| Some((self.entries.get(&key)?, at.map_or(&nothing, |at| &all[at]))))
            .collect();
        let has = |entry: &Entry<S>| match &entry.place {
            Place::Screen(screen) => Some(screen.crtc),
            _ => None,
        };
        let is_off = |said: &Display| said.r#use == Some(Use::Off);
        let off = of.iter().filter(|(_, said)| is_off(said));
        let mut wants: Vec<_> = off
            .filter_map(|(entry, _)| Some(Want { connector: entry.connector, mode: None, now: Some(has(entry)?) }))
            .collect();
        let (there, new): (Vec<_>, Vec<_>) =
            of.iter().filter(|(_, said)| !is_off(said)).partition(|(entry, _)| has(entry).is_some());
        let mut taken: Vec<_> = there.iter().filter_map(|(entry, _)| has(entry)).collect();
        for (entry, said) in there.into_iter().chain(new) {
            let now = has(entry);
            let stays = now.is_some() && (said.mode, said.rate) == (entry.said.mode, entry.said.rate);
            // Nobody has asked for one that has no picture whatever is tried.
            if stays || (matches!(entry.place, Place::Refused) && *said == nothing) {
                continue;
            }
            let mut monitor = entry.monitor.clone();
            monitor.order(said);
            let Some(mode) = monitor.modes.first().copied() else {
                return Err(format!("{} has no mode", monitor.name));
            };
            // One that is still lit for a display that is not in the question is the last choice.
            let left = self.cards.get(&device).map_or(&[][..], |card| &card.left);
            let is_lit = |crtc| left.iter().any(|it| it.crtc == crtc && it.connector != entry.connector);
            let free = || {
                let free = monitor.crtcs.iter().copied().filter(|crtc| !taken.contains(crtc));
                free.min_by_key(|crtc| is_lit(*crtc))
            };
            let Some(crtc) = now.or_else(free) else {
                return Err(format!("the GPU cannot show {} beside the others", monitor.name));
            };
            if now.is_none() {
                taken.push(crtc);
            }
            wants.push(Want { connector: entry.connector, mode: Some((crtc, mode)), now });
        }
        Ok(wants)
    }

    /// Whether each display is as the first of these records say it, once nothing is on its way there any more. What any other
    /// one has refused was so before.
    pub fn keeps_to(&self, first: usize) -> Option<Result<(), String>> {
        let is_busy = |card: &Card<S>| !card.leaving.is_empty() || card.going.is_some();
        if !self.all_ours() || self.cards.values().any(is_busy) {
            return None;
        }
        let mut is_whole = true;
        for (key, at) in self.of_each(&self.said) {
            let Some(entry) = self.entries.get(&key) else { continue };
            let name = &entry.monitor.name;
            let counts = at.is_some_and(|at| at < first);
            let asks = entry.said.mode.is_some() || entry.said.rate.is_some();
            let is_unused = self.is_unused(key);
            match &entry.place {
                Place::Screen(_) if is_unused => is_whole = false,
                _ if is_unused => {}
                Place::Refused if counts => {
                    return Some(Err(format!("{name} takes none of its modes")));
                }
                Place::Waits if entry.left_out && counts => {
                    return Some(Err(format!("the GPU cannot show {name} beside the others")));
                }
                Place::Refused => {}
                Place::Waits if entry.left_out => {}
                _ if counts && asks && entry.mode != 0 => return Some(Err(format!("{name} has refused this mode"))),
                Place::Waits | Place::Preparing => is_whole = false,
                Place::Screen(screen) => {
                    is_whole &= screen.known && screen.light == if entry.on { Light::Lit } else { Light::Off };
                }
            }
        }
        is_whole.then_some(Ok(()))
    }

    /// Each monitor that has a number.
    pub fn offers(&self) -> Vec<Offer> {
        let offer = |entry: &Entry<S>| {
            let listed = entry.monitor.listed();
            let now = match &entry.place {
                Place::Screen(screen) if screen.known => entry.monitor.modes.get(entry.mode),
                _ => None,
            };
            let mode = |mode: &Mode| OfferedMode {
                size: (mode.size().0.into(), mode.size().1.into()),
                refresh: rate(mode) as i32,
                preferred: mode.mode_type().contains(ModeTypeFlags::PREFERRED),
            };
            Some(Offer {
                id: entry.id?,
                name: entry.monitor.name.clone(),
                identity: entry.monitor.identity.clone(),
                millimetres: entry.monitor.millimetres,
                mode: now.and_then(|now| listed.iter().position(|mode| mode == now)),
                modes: listed.iter().map(mode).collect(),
                builtin: entry.monitor.builtin,
                can_vary: entry.monitor.can_vary,
                vary: entry.vary(),
            })
        };
        self.entries.values().filter_map(offer).collect()
    }

    fn say(&mut self, key: Key, said: Display, changed: bool) {
        let Some(entry) = self.entries.get_mut(&key) else { return };
        if !changed && matches!(entry.place, Place::Screen(_) | Place::Preparing) {
            return;
        }
        let mode = entry.monitor.modes.get(entry.mode).copied();
        entry.monitor.order(&said);
        let before = std::mem::replace(&mut entry.said, said);
        // What was drawn for one that comes is turned as it was.
        if let Place::Screen(screen) = &mut entry.place
            && !screen.known
            && matches!(screen.light, Light::Off | Light::Dark)
            && before.transform != entry.said.transform
        {
            screen.first = First::Unasked;
            screen.own.forget_first();
        }
        if (before.mode, before.rate) == (entry.said.mode, entry.said.rate) {
            return;
        }
        match entry.place {
            Place::Screen(_) if mode.is_some() && entry.monitor.modes.first() == mode.as_ref() => entry.mode = 0,
            Place::Screen(_) => self.give_up(key, 0),
            // What the thread makes ready is not wanted any more.
            Place::Waits | Place::Preparing | Place::Refused => (entry.place, entry.mode) = (Place::Waits, 0),
        }
    }

    /// Whether the settings put a display out of use, and another one is there. If they say so of all, the first one stays.
    fn is_unused(&self, key: Key) -> bool {
        let is_off = |entry: &Entry<S>| entry.said.r#use == Some(Use::Off);
        let mut there =
            self.entries.iter().filter(|(_, entry)| !matches!(entry.place, Place::Refused) && !entry.left_out);
        self.entries.get(&key).is_some_and(is_off)
            && there
                .clone()
                .find(|(_, entry)| !is_off(entry))
                .or_else(|| there.next())
                .is_some_and(|(at, _)| *at != key)
    }

    /// Takes away what is not used, once something else can be seen.
    fn put_away(&mut self) {
        let known = |entry: &Entry<S>| matches!(&entry.place, Place::Screen(screen) if screen.known);
        for key in self.entries.keys().copied().collect::<Vec<_>>() {
            let has_screen = matches!(self.entries[&key].place, Place::Screen(_));
            let mut others = self.entries.iter().filter(|(other, _)| **other != key);
            if has_screen && self.is_unused(key) && others.any(|(other, entry)| known(entry) && !self.is_unused(*other))
            {
                self.give_up(key, 0);
            }
        }
    }

    /// Whether a display is to be lit.
    pub fn power(&mut self, id: OutputId, on: bool) {
        self.entries.values_mut().filter(|entry| entry.id == Some(id)).for_each(|entry| entry.on = on);
    }

    /// Whether a display that comes is to be lit, or that is on its way and was never known.
    pub fn power_new(&mut self, on: bool) {
        self.lights_new = on;
        self.entries.values_mut().filter(|entry| entry.new).for_each(|entry| entry.on = on);
    }

    /// Whether something of this session can be seen on the pipe that a display has now, if only an old picture. While another
    /// session has the displays nobody can say.
    pub fn shows(&self, id: OutputId) -> bool {
        !self.paused && self.pipes().any(|screen| screen.id == id && screen.light != Light::Off)
    }

    /// Whether it can be on a pipe that is not that of a [`known`](Self::known) display.
    pub fn shows_gone(&self) -> bool {
        let coming = self.pipes().any(|screen| !screen.known && screen.light != Light::Off);
        let shows = |card: &Card<S>| {
            card.going.is_some() || !card.stuck.is_empty() || card.leaving.iter().any(|gone| gone.shows)
        };
        !self.paused && (coming || self.cards.values().any(shows))
    }

    /// Whether one is on its way that is not [`known`](Self::known).
    pub fn bring_more(&self) -> bool {
        self.entries.iter().any(|(key, entry)| match &entry.place {
            Place::Screen(screen) => !screen.known,
            Place::Waits => !entry.left_out && !self.is_unused(*key),
            Place::Preparing => true,
            Place::Refused => false,
        })
    }

    /// Whether a card of the start is still being opened, or was not asked yet for all of its displays.
    pub fn are_searched(&self) -> bool {
        !self.opening.is_empty() || self.cards.values().any(|card| !card.gone && !card.met_all)
    }

    /// A card that could not be opened.
    pub fn stays_closed(&mut self, device: DeviceId) {
        self.opening.remove(&device);
    }

    /// What there is to say since the last call of those that are not [`known`](Self::known).
    pub fn take_news(&mut self) -> Vec<News> {
        let mut news = Vec::new();
        let ours: Vec<_> = self.cards.keys().copied().filter(|device| self.ours(*device)).collect();
        let (mut known, mut on_their_way) = (BTreeSet::new(), BTreeSet::new());
        let unused: Vec<_> = self.entries.keys().copied().filter(|key| self.is_unused(*key)).collect();
        for (key, entry) in &mut self.entries {
            match &mut entry.place {
                Place::Screen(screen) if screen.known => drop(known.insert(screen.id)),
                Place::Screen(screen) => {
                    on_their_way.insert(screen.id);
                    if ours.contains(&key.0) && entry.on && screen.first == First::Unasked {
                        screen.first = First::Asked;
                        news.push(News::Comes(screen.id));
                    }
                }
                Place::Waits if entry.left_out || unused.contains(key) => {}
                Place::Waits | Place::Preparing => on_their_way.extend(entry.id),
                Place::Refused => {}
            }
        }
        self.named.retain(|id| !known.contains(id));
        let away = self.named.extract_if(.., |id| self.paused || !on_their_way.contains(id));
        let away: Vec<_> = away.map(News::StaysAway).collect();
        self.named.extend(news.iter().filter_map(|news| if let News::Comes(id) = news { Some(*id) } else { None }));
        away.into_iter().chain(news).collect()
    }

    /// The compositor has answered for a display that comes, which is lit when it is its turn. Gives its screen, unless it is
    /// none of those any more.
    pub fn ready(&mut self, id: OutputId) -> Option<&mut S> {
        let mut coming = self.pipes_mut().filter(|screen| !screen.known && screen.first != First::Unasked);
        let screen = coming.find(|screen| screen.id == id)?;
        screen.first = First::Ready;
        Some(&mut screen.own)
    }

    /// The session is locked. No answer from before that is good.
    pub fn lock(&mut self) {
        for screen in self.pipes_mut().filter(|screen| screen.first == First::Ready) {
            screen.first = First::Asked;
            screen.own.forget_first();
        }
    }

    /// The known displays that went on or off since the last call.
    pub fn take_powered(&mut self) -> Vec<(OutputId, bool)> {
        let news = |entry: &mut Entry<S>| {
            let Place::Screen(screen) = &mut entry.place else { return None };
            let on = match screen.light {
                Light::Lit => true,
                Light::Off if !entry.on => false,
                _ => return None,
            };
            (screen.known && screen.told_on.replace(on) != Some(on)).then_some((screen.id, on))
        };
        self.entries.values_mut().filter_map(news).collect()
    }

    /// Whether [`known`](Self::known) says something else since the last call.
    pub fn has_changed(&mut self) -> bool {
        // Nothing will be seen on one that stays dark, and it is known all the same.
        for entry in self.entries.values_mut().filter(|entry| !entry.on) {
            if let Place::Screen(screen) = &mut entry.place
                && screen.light == Light::Off
            {
                self.changed |= !std::mem::replace(&mut screen.known, true);
                entry.new = false;
                screen.own.forget_first();
            }
        }
        std::mem::take(&mut self.changed)
    }

    pub fn on(&mut self, device: DeviceId, connector: connector::Handle) -> Option<&mut S> {
        match &mut self.entries.get_mut(&(device, connector.into()))?.place {
            Place::Screen(screen) => Some(&mut screen.own),
            _ => None,
        }
    }

    /// The one with this pipe, also when it is to be switched off.
    pub fn at(&mut self, device: DeviceId, crtc: crtc::Handle) -> Option<&mut S> {
        let leaving = self.cards.get_mut(&device)?.leaving.iter_mut();
        let leaving = leaving.into_iter().find(|gone| gone.crtc == crtc).map(|gone| &mut gone.own);
        let own = self.entries.range_mut((device, 0)..=(device, u32::MAX));
        let pipes = own.filter_map(|(_, entry)| match &mut entry.place {
            Place::Screen(screen) => Some(screen),
            _ => None,
        });
        leaving.or_else(|| pipes.into_iter().find(|screen| screen.crtc == crtc).map(|screen| &mut screen.own))
    }

    /// The monitor on a connector.
    pub fn monitor(&self, device: DeviceId, connector: connector::Handle) -> Option<&Monitor> {
        self.entries.get(&(device, connector.into())).map(|entry| &entry.monitor)
    }

    /// Whether the session has the displays of a card, with nothing of another one's on them.
    pub fn ours(&self, device: DeviceId) -> bool {
        let ours = |card: &Card<S>| !card.foreign && card.at_work != Some(AtWork::Clear);
        !self.paused && self.cards.get(&device).is_some_and(ours)
    }

    /// The same of all cards.
    fn all_ours(&self) -> bool {
        !self.paused && self.cards.keys().all(|device| self.ours(*device))
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    fn work(&self, device: DeviceId) -> Option<AtWork> {
        self.cards.get(&device)?.at_work
    }

    /// Whether the kernel's modeset locks of a card are taken, or about to be.
    pub fn sets_modes(&self, device: DeviceId) -> bool {
        self.work(device).is_some_and(|work| work != AtWork::Look)
    }

    /// Whether the `display` thread of a card does something.
    pub fn at_work(&self, device: DeviceId) -> bool {
        self.work(device).is_some()
    }

    /// Whether no display of a card is to use overlay planes, for one that needs what those take.
    pub fn plain(&self, device: DeviceId) -> bool {
        self.cards.get(&device).is_some_and(|card| card.plain.is_some())
    }

    /// Something is different on the connectors of a card.
    pub fn stirred(&mut self, device: DeviceId) {
        self.cards.get_mut(&device).into_iter().for_each(Card::stirred);
    }

    /// Another session gets the displays.
    pub fn pause(&mut self) {
        (self.paused, self.has_begun) = (true, true);
        self.opening.clear();
        for device in self.cards.keys().copied().collect::<Vec<_>>() {
            self.taken(device);
        }
    }

    /// Another session has a card, which the kernel can say before the seat does, or when the seat says nothing.
    pub fn taken(&mut self, device: DeviceId) {
        let Some(card) = self.cards.get_mut(&device) else { return };
        (card.foreign, card.takes_over) = (!card.gone, false);
        card.left.clear();
        for (_, entry) in self.entries.range_mut((device, 0)..=(device, u32::MAX)) {
            if let Place::Screen(screen) = &mut entry.place {
                screen.first = First::Unasked;
                screen.own.forget_first();
            }
        }
    }

    /// The session begins before the seat has given it the displays.
    pub fn wait(&mut self) {
        self.paused = true;
    }

    /// The connectors with a monitor whose modes are not all there, and that was waited for.
    pub fn short(&self, device: DeviceId) -> Vec<connector::Handle> {
        let own = self.entries.range((device, 0)..=(device, u32::MAX));
        own.filter(|(_, entry)| entry.monitor.lacks_own_size).map(|(_, entry)| entry.connector).collect()
    }

    /// The displays are this session's, or again.
    pub fn resume(&mut self) {
        self.paused = false;
    }

    /// A card is gone from the machine, and its displays with it. Says which.
    pub fn card_gone(&mut self, device: DeviceId) -> Vec<Change> {
        let Some(card) = self.cards.get_mut(&device) else { return Vec::new() };
        (card.gone, card.look, card.foreign) = (true, false, false);
        card.others.clear();
        card.left.clear();
        self.ask_no_more(device);
        let all: Vec<_> = self.entries.keys().copied().filter(|(on, _)| *on == device).collect();
        all.into_iter().filter_map(|key| self.leave(key)).collect()
    }

    /// Nothing is on a connector any more.
    fn leave(&mut self, key: Key) -> Option<Change> {
        let entry = self.entries.remove(&key)?;
        let (device, connector) = key;
        self.cards.get_mut(&device)?.plain.take_if(|other| *other == connector);
        let id = match entry.place {
            Place::Screen(screen) => Some(self.put_out(device, screen)),
            _ => None,
        };
        Some(Change::Gone { name: entry.monitor.name, id })
    }

    fn put_out(&mut self, device: DeviceId, screen: Screen<S>) -> OutputId {
        self.changed |= screen.known;
        let Screen { id, crtc, light, own, .. } = screen;
        if let Some(card) = self.cards.get_mut(&device) {
            card.leaving.push(Leaving { crtc, shows: light != Light::Off, own });
        }
        id
    }

    /// What the `display` thread of a card is to do, or nothing if it is at work, has nothing to do, or may not reach the card.
    pub fn next(&mut self, device: DeviceId) -> Option<Step<S>> {
        let at_home = self.pipes_of(device).all(|screen| screen.own.at_home());
        let card = self.cards.get_mut(&device)?;
        if card.at_work.is_some() || self.paused {
            return None;
        }
        if card.foreign {
            if !at_home || !card.leaving.iter().all(|gone| gone.own.at_home()) {
                return None;
            }
            (card.foreign, card.at_work) = (false, Some(AtWork::Clear));
            self.has_begun = true;
            return Some(Step::Clear { takes_over: std::mem::take(&mut card.takes_over) });
        }
        // A connector that is never quiet does not keep the others from their turn.
        let is_turn = std::mem::take(&mut card.looked) || !card.look;
        if is_turn && let Some(step) = self.change(device) {
            return Some(step);
        }
        if is_turn
            && let Some(trial) = &mut self.trial
            && trial.ask.remove(&device)
        {
            trial.asked.insert(device);
            let (number, said) = (trial.number, trial.said.clone());
            self.cards.get_mut(&device)?.at_work = Some(AtWork::Test(number));
            return Some(Step::Test(self.wants(device, &said)));
        }
        let card = self.cards.get_mut(&device)?;
        if !card.look {
            return None;
        }
        (card.look, card.looked, card.at_work) = (false, true, Some(AtWork::Look));
        let own = self.entries.range((device, 0)..=(device, u32::MAX));
        let known = own.map(|(_, entry)| entry.connector).chain(card.others.iter().copied()).collect();
        Some(Step::Look { known, asked: card.asked.clone() })
    }

    fn change(&mut self, device: DeviceId) -> Option<Step<S>> {
        self.put_away();
        let own = (device, 0)..=(device, u32::MAX);
        let card = self.cards.get_mut(&device)?;
        // One that is away comes back first.
        if let Some(at) = card.leaving.iter().position(|gone| gone.own.at_home()) {
            let Leaving { crtc, shows, own } = card.leaving.remove(at);
            card.going = shows.then_some(crtc);
            card.at_work = Some(AtWork::PutOut);
            return Some(Step::PutOut(own));
        }
        for (_, entry) in self.entries.range_mut(own.clone()) {
            if let Place::Screen(screen) = &mut entry.place
                && screen.own.at_home()
            {
                let connector = entry.connector;
                let work = match (screen.light, entry.on) {
                    (Light::Off | Light::Dark, true) if !screen.known && screen.first != First::Ready => continue,
                    (Light::Off | Light::Dark, true) => AtWork::Light,
                    (Light::Dark | Light::Lit, false) => AtWork::Darken,
                    _ => continue,
                };
                card.at_work = Some(work);
                let unseen = screen.own.lose_frame().then_some(screen.id);
                if work == AtWork::Light {
                    screen.light = Light::Coming;
                    return Some(Step::Light { connector, unseen });
                }
                screen.light = Light::Going;
                return Some(Step::Darken { connector, unseen });
            }
        }
        if let Some(pipes) = self.unwanted(device) {
            let card = self.cards.get_mut(&device)?;
            card.left.retain(|left| !pipes.contains(&left.crtc));
            (card.frees, card.at_work) = (false, Some(AtWork::Free));
            return Some(Step::Free(pipes));
        }
        let overlaid = self.pipes_of(device).any(|screen| screen.own.overlaid());
        if self.plain(device) && overlaid {
            return None;
        }
        let waiting = self.entries.range(own).filter(|(_, entry)| matches!(entry.place, Place::Waits));
        for key in waiting.map(|(key, _)| *key).collect::<Vec<_>>() {
            let Some(entry) = self.entries.get(&key) else { continue };
            let is_unused = self.is_unused(key);
            if is_unused && entry.id.is_some() {
                continue;
            }
            // It may be one that has moved here, and has not been missed yet where it was. Two that say the same of themselves
            // are looked at together once, and are two then.
            if let Some(there) = self.user(key, &entry.monitor.identity) {
                let cards = [device, there];
                let looks = |device: &DeviceId| self.cards.get(device).is_some_and(Card::is_to_look);
                if cards.iter().any(looks) {
                    continue;
                }
                if !entry.compared {
                    cards.into_iter().for_each(|device| self.stirred(device));
                    self.entries.entry(key).and_modify(|entry| entry.compared = true);
                    continue;
                }
            }
            let Some(id) = self.number(key, &entry.monitor.identity) else { continue };
            let identity = entry.monitor.identity.clone();
            self.numbers.retain(|(other, _)| *other != id);
            self.numbers.push((id, identity));
            self.entries.entry(key).and_modify(|entry| entry.id = Some(id));
            let Some(entry) = self.entries.get(&key).filter(|_| !is_unused) else { continue };
            let taken = |crtc: &&crtc::Handle| self.pipes_of(device).any(|screen| screen.crtc == **crtc);
            let leaving = self.cards.get(&device).map(|card| &card.leaving);
            let gone = |crtc: &&crtc::Handle| leaving.into_iter().flatten().any(|gone| gone.crtc == **crtc);
            // The one it is lit with goes on. One that another display is lit with is the last choice.
            let left = self.cards.get(&device).map_or(&[][..], |card| &card.left);
            let is_own = |crtc: &crtc::Handle| {
                let left = left.iter().find(|left| left.crtc == *crtc);
                left.map(|left| left.connector == entry.connector)
            };
            let free = entry.monitor.crtcs.iter().filter(|crtc| !taken(crtc) && !gone(crtc));
            let Some(crtc) = free.min_by_key(|crtc| is_own(crtc).map_or(1, |own| if own { 0 } else { 2 })).copied()
            else {
                if !entry.left_out && !entry.monitor.crtcs.iter().any(|crtc| gone(&crtc)) {
                    tracing::error!(name = entry.monitor.name, "a display stays dark while others have all pipes");
                    self.entries.entry(key).and_modify(|entry| entry.left_out = true);
                }
                continue;
            };
            let prepare = Prepare {
                connector: entry.connector,
                crtc,
                id,
                monitor: entry.monitor.clone(),
                first: entry.mode,
                vary: entry.vary(),
                crowded: !self.plain(device) && overlaid,
                beside: !left.is_empty(),
            };
            self.entries.entry(key).and_modify(|entry| (entry.place, entry.left_out) = (Place::Preparing, false));
            self.cards.get_mut(&device)?.at_work = Some(AtWork::Prepare(id, crtc));
            return Some(Step::Prepare(Box::new(prepare)));
        }
        None
    }

    /// The pipes that another session has left lit, and that are to go: those whose display is not to be lit.
    fn unwanted(&self, device: DeviceId) -> Option<Vec<crtc::Handle>> {
        let card = self.cards.get(&device)?;
        let comes = |left: &Left| {
            let key = (device, left.connector.into());
            self.entries.get(&key).filter(|entry| entry.on).is_some_and(|entry| match &entry.place {
                Place::Waits => !entry.left_out && !self.is_unused(key),
                Place::Preparing => true,
                Place::Screen(screen) => screen.crtc == left.crtc,
                Place::Refused => false,
            })
        };
        // One that has not been asked yet may just not have been found. A card that is never quiet would keep all of them.
        let is_known = |left: &Left| !card.look || card.met.contains(&left.connector.into());
        let goes = |left: &&Left| card.frees || (is_known(left) && !comes(left));
        let pipes: Vec<_> = card.left.iter().filter(goes).map(|left| left.crtc).collect();
        (!pipes.is_empty()).then_some(pipes)
    }

    /// The thread of a card has switched off what another session had left, or could not.
    pub fn freed(&mut self, device: DeviceId) {
        self.is_done(device);
    }

    /// Whether a monitor on another connector has this number.
    fn is_of_another(&self, key: Key, id: OutputId) -> bool {
        self.entries.iter().any(|(other, entry)| *other != key && entry.id == Some(id))
    }

    /// The card of the other display that has the number this monitor had before, if there is one.
    fn user(&self, key: Key, identity: &Identity) -> Option<DeviceId> {
        let had = recognise(&self.numbers, std::slice::from_ref(identity)).into_iter().flatten().next()?;
        let mut others = self.entries.iter().filter(|(other, _)| **other != key);
        others.find(|(_, entry)| entry.id == Some(had)).map(|((device, _), _)| *device)
    }

    /// Gives the monitors of the last session numbers that they have as soon as they are there.
    pub fn recall(&mut self, known: &[(OutputId, Identity)]) -> Vec<(OutputId, OutputId)> {
        let there = self.numbers.clone();
        let mut new = Vec::new();
        let numbers = dwerg_comp::renumbered(&there, known, |_, identity| {
            let is_free = |id: &OutputId| there.iter().chain(&new).all(|(other, _)| other != id);
            let id = (1..).filter_map(OutputId::new).find(is_free)?;
            new.push((id, identity.clone()));
            Some(id)
        });
        // Those that were seen in this session are at the end.
        self.numbers.splice(..0, new);
        numbers
    }

    /// The number a monitor had before in this session, or a new one.
    fn number(&self, key: Key, identity: &Identity) -> Option<OutputId> {
        let free = self.numbers.iter().filter(|(id, _)| !self.is_of_another(key, *id));
        let had = recognise(&free.cloned().collect::<Vec<_>>(), std::slice::from_ref(identity));
        let new = || (1..).filter_map(OutputId::new).find(|id| !self.numbers.iter().any(|(known, _)| known == id));
        had.into_iter().flatten().next().or_else(new)
    }

    /// The displays of a card are cleared of what another session had left, or are not ours again after all. Says of which
    /// outputs the compositor waits for a frame that nobody will see.
    pub fn cleared(&mut self, device: DeviceId, result: Result<Vec<Left>, Refusal>) -> Vec<OutputId> {
        let Some(card) = self.cards.get_mut(&device) else { return Vec::new() };
        card.at_work = None;
        if let Err(Refusal::Taken) = result {
            // One that is gone refuses everything as well.
            card.foreign = !card.gone;
        }
        if card.foreign {
            return Vec::new();
        }
        let light = if result.is_ok() { Light::Off } else { Light::Dark };
        if light == Light::Off {
            card.stuck.clear();
        }
        (card.left, card.frees) = (result.unwrap_or_default(), false);
        card.met.clear();
        let mut unseen = Vec::new();
        for (_, entry) in self.entries.range_mut((device, 0)..=(device, u32::MAX)) {
            entry.relight = false;
            let Place::Screen(screen) = &mut entry.place else { continue };
            screen.light = light;
            if light == Light::Off {
                unseen.extend(screen.own.lose_frame().then_some(screen.id));
                screen.own.goes_dark();
            }
        }
        self.retry(device);
        self.stirred(device);
        unseen
    }

    /// What was refused is tried once more.
    fn retry(&mut self, device: DeviceId) {
        for (_, entry) in self.entries.range_mut((device, 0)..=(device, u32::MAX)) {
            if let Place::Refused = entry.place {
                (entry.place, entry.mode) = (Place::Waits, 0);
            }
        }
    }

    /// What was found on the connectors of a card that were asked, and whether others were not.
    pub fn looked(&mut self, device: DeviceId, found: Vec<(connector::Handle, Found)>, others: bool) -> Vec<Change> {
        let Some(card) = self.cards.get_mut(&device) else { return Vec::new() };
        card.at_work = None;
        if card.gone {
            return Vec::new();
        }
        let is_new = found.iter().any(|(connector, _)| !card.met.contains(&u32::from(*connector)));
        card.met_all |= !others || (card.look && !is_new);
        card.met.extend(found.iter().map(|(connector, _)| u32::from(*connector)));
        if !card.look {
            card.look = others;
            card.asked.extend(found.iter().map(|(connector, _)| *connector));
        }
        let mut changes = Vec::new();
        for (connector, new) in &found {
            let key = (device, u32::from(*connector));
            let Some(card) = self.cards.get_mut(&device) else { continue };
            card.others.retain(|other| other != connector);
            let new = match new {
                Found::Monitor(new) => Some(new),
                Found::NoDesktop => {
                    card.others.push(*connector);
                    None
                }
                Found::Nothing => None,
            };
            match self.entries.get_mut(&key) {
                Some(entry) if new.is_some_and(|new| new.identity == entry.monitor.identity) => {
                    if let Some(new) = new {
                        self.stays(key, new);
                    }
                }
                _ => changes.extend(self.leave(key)),
            }
        }
        if !changes.is_empty() {
            // There may be room now.
            self.retry(device);
        }
        let on = self.lights_new;
        for (connector, new) in found {
            if let Found::Monitor(monitor) = new {
                self.entries.entry((device, connector.into())).or_insert_with(|| {
                    changes.push(Change::Came(connector));
                    Entry {
                        connector,
                        monitor: *monitor,
                        said: Display::default(),
                        mode: 0,
                        failed: 0,
                        relight: false,
                        compared: false,
                        left_out: false,
                        on,
                        new: true,
                        id: None,
                        place: Place::Waits,
                    }
                });
            }
        }
        self.look_up(false);
        changes
    }

    /// The same monitor is where it was.
    fn stays(&mut self, key: Key, new: &Monitor) {
        let Some(entry) = self.entries.get_mut(&key) else { return };
        let old = std::mem::replace(&mut entry.monitor, new.clone());
        entry.monitor.order(&entry.said);
        let new = &entry.monitor;
        let mode = old.modes.get(entry.mode).and_then(|mode| new.modes.iter().position(|other| other == mode));
        match (&mut entry.place, mode) {
            // The mode is set again, and nobody has to hear of it.
            (Place::Screen(screen), Some(mode)) if new.link_failed => {
                entry.mode = mode;
                match screen.light {
                    Light::Lit if entry.failed == RELIGHTS => self.give_up(key, mode + 1),
                    Light::Lit => (screen.light, entry.failed) = (Light::Dark, entry.failed + 1),
                    Light::Coming => entry.relight = true,
                    Light::Off | Light::Dark | Light::Going => {}
                }
            }
            // The link does not carry it any more.
            (Place::Screen(_), None) if new.link_failed => self.give_up(key, 0),
            (Place::Screen(_), mode) => (entry.mode, entry.failed) = (mode.unwrap_or(usize::MAX), 0),
            (Place::Refused, _) if old.modes != new.modes => (entry.place, entry.mode) = (Place::Waits, 0),
            _ => {}
        }
    }

    /// A display cannot have its mode, and gets another one from this one on.
    fn give_up(&mut self, key: Key, next: usize) {
        let Some(entry) = self.entries.get_mut(&key) else { return };
        (entry.mode, entry.failed) = (next, 0);
        let place = if next < entry.monitor.modes.len() { Place::Waits } else { Place::Refused };
        if let Place::Screen(screen) = std::mem::replace(&mut entry.place, place) {
            self.put_out(key.0, screen);
        }
    }

    /// A display is ready in one of its modes, or in none of them.
    pub fn prepared(&mut self, device: DeviceId, connector: connector::Handle, result: Result<(S, usize), Refusal>) {
        let Some(card) = self.cards.get_mut(&device) else { return };
        let Some(AtWork::Prepare(id, crtc)) = card.at_work.take() else { return };
        let connector = connector.into();
        let key = (device, connector);
        let entry = self.entries.get_mut(&key).filter(|entry| matches!(entry.place, Place::Preparing));
        let Some(entry) = entry else {
            card.leaving.extend(result.ok().map(|(own, _)| Leaving { crtc, shows: false, own }));
            return;
        };
        if !matches!(result, Err(Refusal::Taken)) {
            card.plain.take_if(|other| *other == connector);
        }
        entry.place = match result {
            // The ones before it may have been refused only because another session had the card.
            Ok((own, mode)) if card.foreign && mode != entry.mode => {
                card.leaving.push(Leaving { crtc, shows: false, own });
                Place::Waits
            }
            Ok((own, mode)) => {
                entry.mode = mode;
                // What could not be taken from the pipe is still on it.
                let stuck = card.stuck.extract_if(.., |other| *other == crtc).count() > 0;
                let light = if stuck { Light::Dark } else { Light::Off };
                let first = First::Unasked;
                Place::Screen(Screen { id, crtc, light, first, known: false, told_on: Some(true), own })
            }
            // Without a mode it is not the others that are in its way.
            Err(Refusal::Driver(_))
                if !card.foreign && !card.left.is_empty() && entry.mode < entry.monitor.modes.len() =>
            {
                card.frees = true;
                Place::Waits
            }
            Err(Refusal::Driver(_)) if !card.foreign => Place::Refused,
            Err(Refusal::Room) => {
                card.plain = Some(connector);
                Place::Waits
            }
            Err(_) => Place::Waits,
        };
    }

    /// The thread of a card has nothing to do any more. Says whether another session has had the card.
    fn is_done(&mut self, device: DeviceId) -> Option<bool> {
        let card = self.cards.get_mut(&device)?;
        card.at_work = None;
        Some(card.foreign)
    }

    /// The mode of a display is set, and its picture will be seen, or it is not.
    pub fn set(&mut self, device: DeviceId, connector: connector::Handle, result: &Result<(), Refusal>) {
        let Some(foreign) = self.is_done(device) else { return };
        let key = (device, connector.into());
        let Some(entry) = self.entries.get_mut(&key) else { return };
        let Place::Screen(screen) = &mut entry.place else { return };
        let Some(card) = self.cards.get_mut(&device) else { return };
        let Err(refusal) = result else { return card.left.retain(|left| left.crtc != screen.crtc) };
        match refusal {
            Refusal::Driver(_) if !foreign && !card.left.is_empty() => {
                card.frees = true;
                let same = entry.mode;
                self.give_up(key, same);
            }
            Refusal::Driver(_) if !foreign => {
                let next = entry.mode.checked_add(1).unwrap_or_default();
                self.give_up(key, next);
            }
            _ => screen.light = Light::Dark,
        }
    }

    /// The pipe of a display that stays is off, or it is not. One that the driver does not switch off stays lit.
    pub fn darkened(&mut self, device: DeviceId, connector: connector::Handle, result: &Result<(), Refusal>) {
        let Some(foreign) = self.is_done(device) else { return };
        let Some(entry) = self.entries.get_mut(&(device, connector.into())) else { return };
        let Place::Screen(screen) = &mut entry.place else { return };
        screen.light = match result {
            Ok(()) => {
                screen.own.goes_dark();
                Light::Off
            }
            Err(Refusal::Driver(_)) if !foreign => {
                (entry.on, screen.told_on) = (true, None);
                Light::Dark
            }
            Err(_) => Light::Dark,
        };
    }

    /// The first picture of a display was seen.
    pub fn seen(&mut self, device: DeviceId, connector: connector::Handle) {
        // Another session has had the card since it was handed over, and everything is lit again.
        if !self.ours(device) {
            return;
        }
        let Some(entry) = self.entries.get_mut(&(device, connector.into())) else { return };
        let Place::Screen(screen) = &mut entry.place else { return };
        if screen.light != Light::Coming {
            return;
        }
        self.changed |= !std::mem::replace(&mut screen.known, true);
        (screen.light, entry.new) = (Light::Lit, false);
        // One that was drawn while the mode was being set is never shown.
        screen.own.forget_first();
        // Whether the link holds this time is only known when it is asked for.
        if std::mem::take(&mut entry.relight) || entry.failed > 0 {
            self.stirred(device);
        }
    }

    /// The pipe of a display that is gone is off, or it is not.
    pub fn off(&mut self, device: DeviceId, result: &Result<(), Refusal>) {
        let Some(card) = self.cards.get_mut(&device) else { return };
        card.at_work = None;
        let going = card.going.take();
        card.stuck.extend(going.filter(|_| result.is_err()));
    }
}

#[cfg(test)]
mod tests;
