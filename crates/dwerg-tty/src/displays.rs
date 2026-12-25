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
//! * A display that is to be off is known and keeps its pipe, but nothing sets a mode on it.

use std::collections::BTreeMap;

use dwerg_comp::output::{Identity, recognise};
use dwerg_render::OutputId;
use smithay::reexports::drm::control::{connector, crtc};

use crate::{
    monitor::{Found, Monitor},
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
}

impl<S: Pipe> Pipe for Box<S> {
    fn at_home(&self) -> bool {
        (**self).at_home()
    }

    fn lose_frame(&mut self) -> bool {
        (**self).lose_frame()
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

struct Screen<S> {
    id: OutputId,
    crtc: crtc::Handle,
    light: Light,
    /// The compositor knows it. It goes on doing so while the display is lit anew.
    known: bool,
    /// Whether it is to be lit.
    on: bool,
    /// Whether the compositor was told that it is. It takes one that is new for lit.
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
    /// The mode it has, or from which on they are tried.
    mode: usize,
    /// How often its mode was set again in a row since its link had failed.
    failed: u8,
    /// Its link has failed before its picture was seen, so its mode is set again after that.
    relight: bool,
    /// It was looked at again beside one that says the same of itself.
    compared: bool,
    /// It was said that there is no pipe for it.
    told: bool,
    place: Place<S>,
}

/// Something for the `display` thread.
pub enum Step<S> {
    /// Takes the card back, and clears away what another session has left on it.
    Clear,
    /// Asks what is on the connectors. Something was connected to the known ones, and the asked ones need not be asked again.
    Look { known: Vec<connector::Handle>, asked: Vec<connector::Handle> },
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
    Prepare(OutputId, crtc::Handle),
    Light,
    Darken,
    PutOut,
}

/// What there is to say of a look.
#[derive(Debug, PartialEq)]
pub enum Change {
    Came(connector::Handle),
    Gone { name: String, id: Option<OutputId> },
}

pub struct Displays<S> {
    entries: BTreeMap<u32, Entry<S>>,
    /// Those with something on them that is no display for a desktop.
    others: Vec<connector::Handle>,
    /// They are switched off, and their pipes are free after that.
    leaving: Vec<(crtc::Handle, S)>,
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
}

impl<S: Pipe> Default for Displays<S> {
    fn default() -> Self {
        Self {
            entries: BTreeMap::new(),
            others: Vec::new(),
            leaving: Vec::new(),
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
        }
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
        self.pipes().filter(|screen| screen.light == Light::Lit && screen.on).map(|screen| &screen.own)
    }

    /// The one with this number, if it takes frames.
    pub fn lit_mut(&mut self, id: OutputId) -> Option<&mut S> {
        self.pipes_mut().find(|screen| screen.id == id && screen.light == Light::Lit).map(|screen| &mut screen.own)
    }

    /// Those the compositor is to know.
    pub fn known(&self) -> impl Iterator<Item = &S> {
        self.pipes().filter(|screen| screen.known).map(|screen| &screen.own)
    }

    /// Whether a display is to be lit.
    pub fn power(&mut self, id: OutputId, on: bool) {
        self.pipes_mut().filter(|screen| screen.id == id).for_each(|screen| screen.on = on);
    }

    /// Whether a display that comes is to be lit, or that is on its way and not known yet.
    pub fn power_new(&mut self, on: bool) {
        self.lights_new = on;
        self.pipes_mut().filter(|screen| !screen.known).for_each(|screen| screen.on = on);
    }

    /// Whether something of this session can be seen on a display, if only an old picture.
    pub fn shows(&self, id: OutputId) -> bool {
        let shows = self.pipes().any(|screen| screen.id == id && screen.light != Light::Off);
        shows && !self.paused && !self.foreign
    }

    /// The known displays that went on or off since the last call.
    pub fn take_powered(&mut self) -> Vec<(OutputId, bool)> {
        let news = |screen: &mut Screen<S>| {
            let on = match screen.light {
                Light::Lit => true,
                Light::Off if !screen.on => false,
                _ => return None,
            };
            (screen.told_on.replace(on) != Some(on)).then_some((screen.id, on))
        };
        self.pipes_mut().filter(|screen| screen.known).filter_map(news).collect()
    }

    /// Whether [`known`](Self::known) says something else since the last call.
    pub fn has_changed(&mut self) -> bool {
        // Nothing will be seen on one that stays dark, and it is known all the same.
        let dark = self.pipes_mut().filter(|screen| !screen.known && screen.light == Light::Off && !screen.on);
        let new = dark.map(|screen| screen.known = true).count();
        self.changed |= new > 0;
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
        let leaving = self.leaving.iter_mut().find(|(other, _)| *other == crtc).map(|(_, own)| own);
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
        self.leaving.push((screen.crtc, screen.own));
        screen.id
    }

    /// What the `display` thread is to do, or nothing if it is at work, has nothing to do, or may not reach the card.
    pub fn next(&mut self) -> Option<Step<S>> {
        if self.at_work.is_some() || self.paused {
            return None;
        }
        if self.foreign {
            if !self.screens().chain(self.leaving.iter().map(|(_, screen)| screen)).all(S::at_home) {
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
        if !self.look {
            return None;
        }
        (self.look, self.looked, self.at_work) = (false, true, Some(AtWork::Look));
        let monitors = self.entries.values().map(|entry| entry.connector);
        Some(Step::Look { known: monitors.chain(self.others.iter().copied()).collect(), asked: self.asked.clone() })
    }

    fn change(&mut self) -> Option<Step<S>> {
        // One that is away comes back first.
        if let Some(at) = self.leaving.iter().position(|(_, screen)| screen.at_home()) {
            let (_, screen) = self.leaving.remove(at);
            self.at_work = Some(AtWork::PutOut);
            return Some(Step::PutOut(screen));
        }
        for entry in self.entries.values_mut() {
            if let Place::Screen(screen) = &mut entry.place
                && screen.own.at_home()
            {
                let connector = entry.connector;
                let work = match (screen.light, screen.on) {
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
            // It may be one that has moved here, and has not been missed yet where it was. Two that say the same of themselves
            // are looked at together once, and are two then.
            if self.is_used(&entry.monitor.identity) && (self.look || !entry.compared) {
                if !self.look {
                    self.stirred();
                    self.entries.entry(key).and_modify(|entry| entry.compared = true);
                }
                continue;
            }
            let taken = |crtc: &&crtc::Handle| self.pipes().any(|screen| screen.crtc == **crtc);
            let gone = |crtc: &&crtc::Handle| self.leaving.iter().any(|(other, _)| other == *crtc);
            let Some(crtc) = entry.monitor.crtcs.iter().find(|crtc| !taken(crtc) && !gone(crtc)).copied() else {
                if !entry.told && !entry.monitor.crtcs.iter().any(|crtc| gone(&crtc)) {
                    tracing::error!(name = entry.monitor.name, "a display stays dark while others have all pipes");
                    self.entries.entry(key).and_modify(|entry| entry.told = true);
                }
                continue;
            };
            let Some(id) = self.number(&entry.monitor.identity) else { continue };
            let prepare = Prepare {
                connector: entry.connector,
                crtc,
                id,
                monitor: entry.monitor.clone(),
                first: entry.mode,
                crowded: !self.plain() && overlaid,
            };
            self.numbers.retain(|(other, _)| *other != id);
            self.numbers.push((id, prepare.monitor.identity.clone()));
            self.entries.entry(key).and_modify(|entry| entry.place = Place::Preparing);
            self.at_work = Some(AtWork::Prepare(id, crtc));
            return Some(Step::Prepare(Box::new(prepare)));
        }
        None
    }

    /// Whether the number a monitor had before is that of another display.
    fn is_used(&self, identity: &Identity) -> bool {
        let had = recognise(&self.numbers, std::slice::from_ref(identity)).into_iter().flatten().next();
        had.is_some_and(|id| self.pipes().any(|screen| screen.id == id))
    }

    /// The number a monitor had before in this session, or a new one.
    fn number(&self, identity: &Identity) -> Option<OutputId> {
        let free = self.numbers.iter().filter(|(id, _)| !self.pipes().any(|screen| screen.id == *id));
        let had = recognise(&free.cloned().collect::<Vec<_>>(), std::slice::from_ref(identity));
        let new = || (1..).filter_map(OutputId::new).find(|id| !self.numbers.iter().any(|(known, _)| known == id));
        had.into_iter().flatten().next().or_else(new)
    }

    /// The displays are cleared of what another session had left, or are not ours again after all.
    pub fn cleared(&mut self, result: &Result<(), Refusal>) {
        self.at_work = None;
        if let Err(Refusal::Taken) = result {
            self.foreign = true;
        }
        if self.foreign {
            return;
        }
        self.pipes_mut().for_each(|screen| screen.light = Light::Off);
        self.entries.values_mut().for_each(|entry| entry.relight = false);
        self.retry();
        self.stirred();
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
        for (connector, new) in found {
            if let Found::Monitor(monitor) = new {
                self.entries.entry(connector.into()).or_insert_with(|| {
                    changes.push(Change::Came(connector));
                    Entry {
                        connector,
                        monitor: *monitor,
                        mode: 0,
                        failed: 0,
                        relight: false,
                        compared: false,
                        told: false,
                        place: Place::Waits,
                    }
                });
            }
        }
        changes
    }

    /// The same monitor is where it was.
    fn stays(&mut self, key: u32, new: &Monitor) {
        let Some(entry) = self.entries.get_mut(&key) else { return };
        let old = std::mem::replace(&mut entry.monitor, new.clone());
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
            self.leaving.extend(result.ok().map(|(own, _)| (crtc, own)));
            return;
        };
        if !matches!(result, Err(Refusal::Taken)) {
            self.plain.take_if(|other| *other == key);
        }
        entry.place = match result {
            Ok((own, mode)) => {
                entry.mode = mode;
                let (on, told_on) = (self.lights_new, Some(true));
                Place::Screen(Screen { id, crtc, light: Light::Off, known: false, on, told_on, own })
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
            Ok(()) => Light::Off,
            Err(Refusal::Driver(_)) if !self.foreign => {
                (screen.on, screen.told_on) = (true, None);
                Light::Dark
            }
            Err(_) => Light::Dark,
        };
    }

    /// The first picture of a display was seen.
    pub fn seen(&mut self, connector: connector::Handle) {
        let Some(entry) = self.entries.get_mut(&connector.into()) else { return };
        let Place::Screen(screen) = &mut entry.place else { return };
        if screen.light != Light::Coming {
            return;
        }
        self.changed |= !std::mem::replace(&mut screen.known, true);
        screen.light = Light::Lit;
        // Whether the link holds this time is only known when it is asked for.
        if std::mem::take(&mut entry.relight) || entry.failed > 0 {
            self.stirred();
        }
    }

    /// A display that is gone is off.
    pub fn off(&mut self) {
        self.at_work = None;
    }
}

#[cfg(test)]
mod tests;
