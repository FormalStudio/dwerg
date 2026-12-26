//! Which display is lit on which connector, and what is to be done next to get from what is there to what should be. There is
//! no device, thread or clock in here: [`Displays::next`] says what the `display` thread is to do, and hears afterwards what
//! became of it. It is one thing at a time, chosen when the thread is free, so nothing waits that is out of date by then.
//!
//! The rules it keeps:
//!
//! * A display that stays, lit and in its place, is in [`Displays::known`] through anything that happens to the others or to the
//!   session.
//! * What the driver says while another session has the card is no refusal.
//! * What is gone is worked out before what is new, so a monitor that moves to another connector keeps its number.
//! * Each mode of a monitor is tried once, until something is different.
//! * What the settings say of a display changes its mode when they change, and never because another one comes or goes.
//! * One that the settings put out of use goes when another one is known, and never as the last.
//! * A display that is to be off is known and keeps its pipe, but nothing sets a mode on it.
//! * A display that is new is [named](News::Comes) to the compositor and waits for its first picture, while everything else goes
//!   on. Whatever ends that but the light is [said](News::StaysAway) as well.

use std::collections::{BTreeMap, BTreeSet};

use dwerg_comp::{
    backend::{Offer, OfferedMode},
    output::{Identity, recognise},
};
use dwerg_render::OutputId;
use dwerg_settings::{Display, Use, Vary, of_monitors};
use smithay::reexports::drm::control::{Mode, ModeTypeFlags, connector, crtc};

use crate::{
    monitor::{Found, Monitor, rate},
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
    /// Takes the card back, and clears away what another session has left on it.
    Clear,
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
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum AtWork {
    Clear,
    Look,
    Test,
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

pub struct Displays<S> {
    entries: BTreeMap<u32, Entry<S>>,
    /// What the settings say of displays.
    said: Vec<Display>,
    /// What is to be said of them if the driver would have that.
    trial: Option<Vec<Display>>,
    /// Those with something on them that is no display for a desktop.
    others: Vec<connector::Handle>,
    /// They are switched off, and their pipes are free after that.
    leaving: Vec<Leaving<S>>,
    /// The pipe that is being switched off for good, if something may still be seen on it.
    going: Option<crtc::Handle>,
    /// Those that could not be, and that no other display has got since.
    stuck: Vec<crtc::Handle>,
    /// All displays of this session, the one that was seen last at the end.
    numbers: Vec<(OutputId, Identity)>,
    at_work: Option<AtWork>,
    /// Another session has the displays.
    paused: bool,
    /// It had them, and what it left on the card is still to be cleared away.
    foreign: bool,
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
    /// [`known`](Self::known) says something else.
    changed: bool,
    /// Whether a display that comes is to be lit.
    lights_new: bool,
    /// Those the compositor was told of, and that it does not know yet.
    named: BTreeSet<OutputId>,
}

impl<S: Pipe> Default for Displays<S> {
    fn default() -> Self {
        Self {
            entries: BTreeMap::new(),
            said: Vec::new(),
            trial: None,
            others: Vec::new(),
            leaving: Vec::new(),
            going: None,
            stuck: Vec::new(),
            numbers: Vec::new(),
            at_work: None,
            paused: false,
            foreign: false,
            gone: false,
            look: true,
            asked: Vec::new(),
            looked: false,
            plain: None,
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

    /// All that have a pipe, lit or about to be.
    pub fn screens(&self) -> impl Iterator<Item = &S> {
        self.pipes().map(|screen| &screen.own)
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

    /// All screens, each with when its rate varies.
    pub fn varying(&mut self) -> impl Iterator<Item = (&mut S, Vary)> {
        self.entries.values_mut().filter_map(|entry| {
            let vary = entry.vary();
            if let Place::Screen(screen) = &mut entry.place { Some((&mut screen.own, vary)) } else { None }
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
    fn of_each(&self, said: &[Display]) -> Vec<(u32, Option<usize>)> {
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

    /// Asks the driver whether all displays can have what is said here of them. The last question counts.
    pub fn try_out(&mut self, said: &[Display]) {
        self.trial = Some(said.to_vec());
    }

    /// The driver has answered. Says whether that was the last question.
    pub fn tested(&mut self) -> bool {
        self.at_work = None;
        self.trial.is_none()
    }

    /// What is to be asked for that, or why it cannot be.
    fn wants(&self, all: &[Display]) -> Result<Vec<Want>, String> {
        let nothing = Display::default();
        let of: Vec<_> = self
            .of_each(all)
            .into_iter()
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
            let free = || monitor.crtcs.iter().copied().find(|crtc| !taken.contains(crtc));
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
        if !self.ours() || !self.leaving.is_empty() || self.going.is_some() {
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

    fn say(&mut self, key: u32, said: Display, changed: bool) {
        let Some(entry) = self.entries.get_mut(&key) else { return };
        if !changed && matches!(entry.place, Place::Screen(_) | Place::Preparing) {
            return;
        }
        let mode = entry.monitor.modes.get(entry.mode).copied();
        entry.monitor.order(&said);
        let before = std::mem::replace(&mut entry.said, said);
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
    fn is_unused(&self, key: u32) -> bool {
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
        let going = self.going.is_some() || !self.stuck.is_empty() || self.leaving.iter().any(|gone| gone.shows);
        !self.paused && (coming || going)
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

    /// What there is to say since the last call of those that are not [`known`](Self::known).
    pub fn take_news(&mut self) -> Vec<News> {
        let mut news = Vec::new();
        let ours = self.ours();
        let (mut known, mut on_their_way) = (BTreeSet::new(), BTreeSet::new());
        let unused: Vec<_> = self.entries.keys().copied().filter(|key| self.is_unused(*key)).collect();
        for (key, entry) in &mut self.entries {
            match &mut entry.place {
                Place::Screen(screen) if screen.known => drop(known.insert(screen.id)),
                Place::Screen(screen) => {
                    on_their_way.insert(screen.id);
                    if ours && entry.on && screen.first == First::Unasked {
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

    pub fn on(&mut self, connector: connector::Handle) -> Option<&mut S> {
        match &mut self.entries.get_mut(&connector.into())?.place {
            Place::Screen(screen) => Some(&mut screen.own),
            _ => None,
        }
    }

    /// The one with this pipe, also when it is to be switched off.
    pub fn at(&mut self, crtc: crtc::Handle) -> Option<&mut S> {
        let leaving = self.leaving.iter_mut().find(|gone| gone.crtc == crtc).map(|gone| &mut gone.own);
        let pipes = self.entries.values_mut().filter_map(|entry| match &mut entry.place {
            Place::Screen(screen) => Some(screen),
            _ => None,
        });
        leaving.or_else(|| pipes.into_iter().find(|screen| screen.crtc == crtc).map(|screen| &mut screen.own))
    }

    /// The monitor on a connector.
    pub fn monitor(&self, connector: connector::Handle) -> Option<&Monitor> {
        self.entries.get(&connector.into()).map(|entry| &entry.monitor)
    }

    /// Whether the session has the displays, with nothing of another one's on them.
    pub fn ours(&self) -> bool {
        !self.paused && !self.foreign && self.at_work != Some(AtWork::Clear)
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    /// Whether the kernel's modeset locks are taken, or about to be.
    pub fn sets_modes(&self) -> bool {
        self.at_work.is_some_and(|work| work != AtWork::Look)
    }

    /// Whether the `display` thread does something.
    pub fn at_work(&self) -> bool {
        self.at_work.is_some()
    }

    /// Whether no display is to use overlay planes, for one that needs what those take.
    pub fn plain(&self) -> bool {
        self.plain.is_some()
    }

    /// Something is different on the connectors.
    pub fn stirred(&mut self) {
        self.look = !self.gone;
        self.asked.clear();
    }

    /// Another session gets the displays.
    pub fn pause(&mut self) {
        (self.paused, self.foreign) = (true, true);
        for screen in self.pipes_mut() {
            screen.first = First::Unasked;
            screen.own.forget_first();
        }
    }

    /// The displays are this session's again.
    pub fn resume(&mut self) {
        self.paused = false;
    }

    /// The card is gone from the machine, and its displays with it. Says which.
    pub fn card_gone(&mut self) -> Vec<Change> {
        (self.gone, self.look, self.foreign) = (true, false, false);
        self.others.clear();
        let all: Vec<_> = self.entries.keys().copied().collect();
        all.into_iter().filter_map(|key| self.leave(key)).collect()
    }

    /// Nothing is on a connector any more.
    fn leave(&mut self, key: u32) -> Option<Change> {
        let entry = self.entries.remove(&key)?;
        self.plain.take_if(|other| *other == key);
        let id = match entry.place {
            Place::Screen(screen) => Some(self.put_out(screen)),
            _ => None,
        };
        Some(Change::Gone { name: entry.monitor.name, id })
    }

    fn put_out(&mut self, screen: Screen<S>) -> OutputId {
        self.changed |= screen.known;
        let Screen { id, crtc, light, own, .. } = screen;
        self.leaving.push(Leaving { crtc, shows: light != Light::Off, own });
        id
    }

    /// What the `display` thread is to do, or nothing if it is at work, has nothing to do, or may not reach the card.
    pub fn next(&mut self) -> Option<Step<S>> {
        if self.at_work.is_some() || self.paused {
            return None;
        }
        if self.foreign {
            if !self.screens().chain(self.leaving.iter().map(|gone| &gone.own)).all(S::at_home) {
                return None;
            }
            (self.foreign, self.at_work) = (false, Some(AtWork::Clear));
            return Some(Step::Clear);
        }
        // A connector that is never quiet does not keep the others from their turn.
        let looked = std::mem::take(&mut self.looked);
        if (looked || !self.look)
            && let Some(step) = self.change()
        {
            return Some(step);
        }
        if (looked || !self.look)
            && let Some(said) = self.trial.take()
        {
            self.at_work = Some(AtWork::Test);
            return Some(Step::Test(self.wants(&said)));
        }
        if !self.look {
            return None;
        }
        (self.look, self.looked, self.at_work) = (false, true, Some(AtWork::Look));
        let monitors = self.entries.values().map(|entry| entry.connector);
        Some(Step::Look { known: monitors.chain(self.others.iter().copied()).collect(), asked: self.asked.clone() })
    }

    fn change(&mut self) -> Option<Step<S>> {
        self.put_away();
        // One that is away comes back first.
        if let Some(at) = self.leaving.iter().position(|gone| gone.own.at_home()) {
            let Leaving { crtc, shows, own } = self.leaving.remove(at);
            self.going = shows.then_some(crtc);
            self.at_work = Some(AtWork::PutOut);
            return Some(Step::PutOut(own));
        }
        for entry in self.entries.values_mut() {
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
                self.at_work = Some(work);
                let unseen = screen.own.lose_frame().then_some(screen.id);
                if work == AtWork::Light {
                    screen.light = Light::Coming;
                    return Some(Step::Light { connector, unseen });
                }
                screen.light = Light::Going;
                return Some(Step::Darken { connector, unseen });
            }
        }
        let overlaid = self.screens().any(S::overlaid);
        if self.plain() && overlaid {
            return None;
        }
        let waiting = self.entries.iter().filter(|(_, entry)| matches!(entry.place, Place::Waits));
        for key in waiting.map(|(key, _)| *key).collect::<Vec<_>>() {
            let Some(entry) = self.entries.get(&key) else { continue };
            let is_unused = self.is_unused(key);
            if is_unused && entry.id.is_some() {
                continue;
            }
            // It may be one that has moved here, and has not been missed yet where it was. Two that say the same of themselves
            // are looked at together once, and are two then.
            if self.is_used(key, &entry.monitor.identity) && (self.look || !entry.compared) {
                if !self.look {
                    self.stirred();
                    self.entries.entry(key).and_modify(|entry| entry.compared = true);
                }
                continue;
            }
            let Some(id) = self.number(key, &entry.monitor.identity) else { continue };
            let identity = entry.monitor.identity.clone();
            self.numbers.retain(|(other, _)| *other != id);
            self.numbers.push((id, identity));
            self.entries.entry(key).and_modify(|entry| entry.id = Some(id));
            let Some(entry) = self.entries.get(&key).filter(|_| !is_unused) else { continue };
            let taken = |crtc: &&crtc::Handle| self.pipes().any(|screen| screen.crtc == **crtc);
            let gone = |crtc: &&crtc::Handle| self.leaving.iter().any(|gone| gone.crtc == **crtc);
            let Some(crtc) = entry.monitor.crtcs.iter().find(|crtc| !taken(crtc) && !gone(crtc)).copied() else {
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
                crowded: !self.plain() && overlaid,
            };
            self.entries.entry(key).and_modify(|entry| (entry.place, entry.left_out) = (Place::Preparing, false));
            self.at_work = Some(AtWork::Prepare(id, crtc));
            return Some(Step::Prepare(Box::new(prepare)));
        }
        None
    }

    /// Whether a monitor on another connector has this number.
    fn is_of_another(&self, key: u32, id: OutputId) -> bool {
        self.entries.iter().any(|(other, entry)| *other != key && entry.id == Some(id))
    }

    /// Whether the number a monitor had before is that of another display.
    fn is_used(&self, key: u32, identity: &Identity) -> bool {
        let had = recognise(&self.numbers, std::slice::from_ref(identity)).into_iter().flatten().next();
        had.is_some_and(|id| self.is_of_another(key, id))
    }

    /// The number a monitor had before in this session, or a new one.
    fn number(&self, key: u32, identity: &Identity) -> Option<OutputId> {
        let free = self.numbers.iter().filter(|(id, _)| !self.is_of_another(key, *id));
        let had = recognise(&free.cloned().collect::<Vec<_>>(), std::slice::from_ref(identity));
        let new = || (1..).filter_map(OutputId::new).find(|id| !self.numbers.iter().any(|(known, _)| known == id));
        had.into_iter().flatten().next().or_else(new)
    }

    /// The displays are cleared of what another session had left, or are not ours again after all. Says of which outputs the
    /// compositor waits for a frame that nobody will see.
    pub fn cleared(&mut self, result: &Result<(), Refusal>) -> Vec<OutputId> {
        self.at_work = None;
        if let Err(Refusal::Taken) = result {
            self.foreign = true;
        }
        if self.foreign {
            return Vec::new();
        }
        let light = if result.is_ok() { Light::Off } else { Light::Dark };
        let mut unseen = Vec::new();
        for screen in self.pipes_mut() {
            screen.light = light;
            if light == Light::Off {
                unseen.extend(screen.own.lose_frame().then_some(screen.id));
                screen.own.goes_dark();
            }
        }
        if light == Light::Off {
            self.stuck.clear();
        }
        self.entries.values_mut().for_each(|entry| entry.relight = false);
        self.retry();
        self.stirred();
        unseen
    }

    /// What was refused is tried once more.
    fn retry(&mut self) {
        for entry in self.entries.values_mut() {
            if let Place::Refused = entry.place {
                (entry.place, entry.mode) = (Place::Waits, 0);
            }
        }
    }

    /// What was found on the connectors that were asked, and whether others were not.
    pub fn looked(&mut self, found: Vec<(connector::Handle, Found)>, others: bool) -> Vec<Change> {
        self.at_work = None;
        if self.gone {
            return Vec::new();
        }
        if !self.look {
            self.look = others;
            self.asked.extend(found.iter().map(|(connector, _)| *connector));
        }
        let mut changes = Vec::new();
        for (connector, new) in &found {
            let key = u32::from(*connector);
            self.others.retain(|other| other != connector);
            let new = match new {
                Found::Monitor(new) => Some(new),
                Found::NoDesktop => {
                    self.others.push(*connector);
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
            self.retry();
        }
        let on = self.lights_new;
        for (connector, new) in found {
            if let Found::Monitor(monitor) = new {
                self.entries.entry(connector.into()).or_insert_with(|| {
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
    fn stays(&mut self, key: u32, new: &Monitor) {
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
    fn give_up(&mut self, key: u32, next: usize) {
        let Some(entry) = self.entries.get_mut(&key) else { return };
        (entry.mode, entry.failed) = (next, 0);
        let place = if next < entry.monitor.modes.len() { Place::Waits } else { Place::Refused };
        if let Place::Screen(screen) = std::mem::replace(&mut entry.place, place) {
            self.put_out(screen);
        }
    }

    /// A display is ready in one of its modes, or in none of them.
    pub fn prepared(&mut self, connector: connector::Handle, result: Result<(S, usize), Refusal>) {
        let Some(AtWork::Prepare(id, crtc)) = self.at_work.take() else { return };
        let key = connector.into();
        let entry = self.entries.get_mut(&key).filter(|entry| matches!(entry.place, Place::Preparing));
        let Some(entry) = entry else {
            self.leaving.extend(result.ok().map(|(own, _)| Leaving { crtc, shows: false, own }));
            return;
        };
        if !matches!(result, Err(Refusal::Taken)) {
            self.plain.take_if(|other| *other == key);
        }
        entry.place = match result {
            Ok((own, mode)) => {
                entry.mode = mode;
                // What could not be taken from the pipe is still on it.
                let stuck = self.stuck.extract_if(.., |other| *other == crtc).count() > 0;
                let light = if stuck { Light::Dark } else { Light::Off };
                let first = First::Unasked;
                Place::Screen(Screen { id, crtc, light, first, known: false, told_on: Some(true), own })
            }
            Err(Refusal::Driver(_)) if !self.foreign => Place::Refused,
            Err(Refusal::Room) => {
                self.plain = Some(key);
                Place::Waits
            }
            Err(_) => Place::Waits,
        };
    }

    /// The mode of a display is set, and its picture will be seen, or it is not.
    pub fn set(&mut self, connector: connector::Handle, result: &Result<(), Refusal>) {
        self.at_work = None;
        let Err(refusal) = result else { return };
        let key = connector.into();
        let Some(entry) = self.entries.get_mut(&key) else { return };
        let Place::Screen(screen) = &mut entry.place else { return };
        match refusal {
            Refusal::Driver(_) if !self.foreign => {
                let next = entry.mode.checked_add(1).unwrap_or_default();
                self.give_up(key, next);
            }
            _ => screen.light = Light::Dark,
        }
    }

    /// The pipe of a display that stays is off, or it is not. One that the driver does not switch off stays lit.
    pub fn darkened(&mut self, connector: connector::Handle, result: &Result<(), Refusal>) {
        self.at_work = None;
        let Some(entry) = self.entries.get_mut(&connector.into()) else { return };
        let Place::Screen(screen) = &mut entry.place else { return };
        screen.light = match result {
            Ok(()) => {
                screen.own.goes_dark();
                Light::Off
            }
            Err(Refusal::Driver(_)) if !self.foreign => {
                (entry.on, screen.told_on) = (true, None);
                Light::Dark
            }
            Err(_) => Light::Dark,
        };
    }

    /// The first picture of a display was seen.
    pub fn seen(&mut self, connector: connector::Handle) {
        // Another session has had the card since it was handed over, and everything is lit again.
        if !self.ours() {
            return;
        }
        let Some(entry) = self.entries.get_mut(&connector.into()) else { return };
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
            self.stirred();
        }
    }

    /// The pipe of a display that is gone is off, or it is not.
    pub fn off(&mut self, result: &Result<(), Refusal>) {
        self.at_work = None;
        let going = self.going.take();
        self.stuck.extend(going.filter(|_| result.is_err()));
    }
}

#[cfg(test)]
mod tests;
