//! Displays as clients see them: `wl_output`, `xdg_output`, scale and place.

mod coming;
mod held;
mod identity;
mod mirror;
mod place;
mod tried;

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use dwerg_layout::{Command, Insets, Output as LayoutOutput, OutputId, Rect};
use dwerg_settings::Display;
use smithay::reexports::wayland_server::DisplayHandle;
use smithay::{
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::wayland_server::{Client, backend::GlobalId, protocol::wl_output::WlOutput},
    wayland::output::{OutputHandler, OutputManagerState},
};

pub(crate) use self::place::{STEPS, same_place};
use self::{coming::Coming, held::Held, mirror::Mirror, tried::Trial};
pub use self::{
    identity::{Identity, recognise},
    tried::{NotTried, Shown},
};
use crate::{
    State,
    access::Kind,
    backend::{Offer, OutputInfo},
    protocols::Of,
    state::ClientState,
};

/// Who keeps windows away from an output's edges. Each knows its own part only, and [`State::reserve`] adds them up.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reserver {
    /// The shell's top bar.
    Panel,
    /// The on-screen keyboard, only while it is in use.
    Keyboard,
    /// The exclusive zones of all layer-shell surfaces, which begin where the top bar ends.
    Layers,
}

/// What each of them reserves on one output.
#[derive(Default)]
struct Reserved(BTreeMap<Reserver, Insets>);

impl Reserved {
    /// Puts one part in place of what it was, and gives the sum of all.
    fn set(&mut self, by: Reserver, insets: Insets) -> Insets {
        self.0.insert(by, insets);
        self.sum()
    }

    fn sum(&self) -> Insets {
        self.0.values().fold(Insets::default(), |sum, more| Insets {
            top: sum.top + more.top,
            right: sum.right + more.right,
            bottom: sum.bottom + more.bottom,
            left: sum.left + more.left,
        })
    }
}

struct Entry {
    info: OutputInfo,
    /// Logical.
    rect: Rect,
    reserved: Reserved,
    /// What the bar covers, whether or not windows are kept out of there.
    bar: Insets,
    output: Output,
    globals: Globals,
    /// It is not lit yet, or again if it is held.
    coming: Option<Coming>,
    /// It is lit and the layout does not have it yet, for a [hand](State::hand_on) holds something.
    apart: bool,
}

impl Entry {
    /// What the layout has to know of it.
    fn as_laid_out(&self) -> LayoutOutput {
        let scale = self.info.scale;
        let notch = self.info.notch.map(|n| Rect::new(n.x / scale, n.y / scale, n.width / scale, n.height / scale));
        LayoutOutput { id: self.info.id, rect: self.rect, reserved: self.reserved.sum(), bar: self.bar, notch }
    }
}

/// What clients see an output through.
#[derive(Clone)]
struct Globals {
    /// For the shell and the lock, which draw for it before it is lit.
    own: GlobalId,
    /// For everybody else.
    others: Option<GlobalId>,
}

impl Globals {
    fn all(self) -> impl Iterator<Item = GlobalId> {
        self.others.into_iter().chain([self.own])
    }
}

/// Whether it is the shell or the lock.
fn is_own(client: &Client) -> bool {
    client.get_data::<ClientState>().is_some_and(|data| matches!(data.kind, Kind::Shell | Kind::Lock))
}

/// How long a client may still bind the global of an output that is gone. It has not read that the global is gone when it
/// asks for it, and would be ended for a mistake it did not make.
const GLOBAL_STAYS: Duration = Duration::from_secs(10);

/// How long the last output is still there when the next has come. A surface enters that one only once its client has bound
/// it.
const LAST_STAYS: Duration = Duration::from_secs(1);

/// The outputs there are.
pub struct Outputs {
    entries: BTreeMap<OutputId, Entry>,
    /// The one that went last when none of the others stayed. Clients keep it until [`LAST_STAYS`] after the next came, since
    /// some toolkits cannot do without any.
    last: Option<(Output, Globals)>,
    held: Held,
    /// The displays that show what this output does.
    mirrors: BTreeMap<OutputId, Mirror>,
    mirrored: Option<OutputId>,
    /// What was tried and is in force. It counts before what the settings say of the same display.
    tried: Vec<Display>,
    trial: Option<Trial>,
    /// What was tried of displays, and after it what the settings say.
    records: Vec<Display>,
    /// Which of the records each display has.
    said: BTreeMap<OutputId, usize>,
    /// What became of the sets that a test has tried.
    #[cfg(feature = "test-control")]
    pub(crate) decided: Vec<Result<(), NotTried>>,
    /// What the monitors offered when that was looked at last.
    offers: Vec<(Offer, Option<Shown>)>,
    /// Those that no app has heard of yet.
    fresh: BTreeSet<OutputId>,
    /// The screens are to be off.
    pub(crate) dark: bool,
    _manager: OutputManagerState,
}

impl Outputs {
    pub(crate) fn new(display: &DisplayHandle) -> Self {
        Self {
            entries: BTreeMap::new(),
            last: None,
            held: Held::default(),
            mirrors: BTreeMap::new(),
            mirrored: None,
            tried: Vec::new(),
            trial: None,
            records: Vec::new(),
            said: BTreeMap::new(),
            #[cfg(feature = "test-control")]
            decided: Vec::new(),
            offers: Vec::new(),
            fresh: BTreeSet::new(),
            dark: false,
            _manager: OutputManagerState::new_with_xdg_output::<State>(display),
        }
    }

    /// The numbers of all outputs that the layout has.
    pub fn ids(&self) -> Vec<OutputId> {
        let there = self.entries.iter().filter(|(id, entry)| {
            let is_whole = entry.coming.is_none() && !entry.apart;
            is_whole || self.held.holds(**id)
        });
        there.map(|(id, _)| *id).collect()
    }

    /// The clients hear now of all there are.
    pub(crate) fn are_told(&mut self) {
        self.fresh.clear();
    }

    /// All that show something, the mirrors among them.
    pub(crate) fn lit(&self) -> Vec<OutputId> {
        let lit = self.entries.iter().filter(|(id, entry)| entry.coming.is_none() || self.held.holds(**id));
        lit.map(|(id, _)| *id).chain(self.lit_mirrors()).collect()
    }

    /// The same with those that are on their way.
    pub(crate) fn with_coming(&self) -> Vec<OutputId> {
        self.entries.keys().copied().collect()
    }

    /// Whether the display of an output is gone and waited for, so that nothing on it can be seen.
    pub(crate) fn is_held(&self, id: OutputId) -> bool {
        self.held.holds(id)
    }

    /// Whether a display that no lid covers is on its way.
    pub(crate) fn a_monitor_comes(&self) -> bool {
        self.a_mirror_comes() || self.entries.values().any(|entry| entry.coming.is_some() && !entry.info.builtin)
    }

    /// Whether an output is on its way and not in the layout.
    pub(crate) fn is_new(&self, id: OutputId) -> bool {
        self.entries.get(&id).is_some_and(|entry| entry.coming.is_some()) && !self.held.holds(id)
    }

    /// Whether an output is on its way and has no first picture.
    pub(crate) fn is_waiting(&self, id: OutputId) -> bool {
        self.entries.get(&id).and_then(|entry| entry.coming.as_ref()).is_some_and(|coming| !coming.told)
    }

    /// Whether the first picture of an output on its way is made, and shows nothing that comes after it.
    pub(crate) fn has_first(&self, id: OutputId) -> bool {
        self.entries.get(&id).and_then(|entry| entry.coming.as_ref()).is_some_and(|coming| coming.told)
    }

    /// What the backend said of an output, or of a mirror.
    pub fn info(&self, id: OutputId) -> Option<&OutputInfo> {
        self.entries.get(&id).map(|entry| &entry.info).or_else(|| self.mirror(id))
    }

    /// Where it is on the desktop.
    pub fn rect(&self, id: OutputId) -> Option<Rect> {
        self.entries.get(&id).map(|entry| entry.rect)
    }

    /// Smithay's object for it.
    pub fn output(&self, id: OutputId) -> Option<&Output> {
        self.entries.get(&id).map(|entry| &entry.output)
    }

    /// The one that went last, while clients still have it.
    pub(crate) fn last(&self) -> Option<&Output> {
        self.last.as_ref().map(|(last, _)| last)
    }

    /// Whether it is the one that stays for clients while there is no other.
    pub(crate) fn is_last(&self, output: &Output) -> bool {
        self.last.as_ref().is_some_and(|(last, _)| last == output)
    }

    /// What one of them keeps free on an output.
    pub(crate) fn reserved(&self, id: OutputId, by: Reserver) -> Insets {
        self.entries.get(&id).and_then(|entry| entry.reserved.0.get(&by)).copied().unwrap_or_default()
    }

    /// The output behind a client's object.
    pub fn from_resource(&self, resource: &WlOutput) -> Option<OutputId> {
        let output = Output::from_resource(resource)?;
        self.entries.iter().find(|(_, entry)| entry.output == output).map(|(id, _)| *id)
    }
}

impl OutputHandler for State {
    fn output_bound(&mut self, output: Output, resource: WlOutput) {
        self.tell_lists_of_output(&output, &resource);
    }
}

impl State {
    /// These are the displays there are from now on, the primary one first while the settings name none. For the backend.
    /// All changes are one step, so a window goes to its new place at once, and a display that stays is not touched.
    ///
    /// One that is missing is held for a while, as if it was still there. If it is known why it went,
    /// [`give_up_lost`](Self::give_up_lost) comes after this.
    pub fn set_outputs(&mut self, all: Vec<OutputInfo>) {
        self.note_lost(&all);
        self.restore.displays_come(all.iter().map(|info| (info.id, &info.identity)));
        self.settle_outputs(all);
        self.look_at_colours();
        self.wait_for_lost();
        if self.is_put_out() {
            self.give_up_lost();
        }
    }

    /// Gives the layout and the clients these outputs and the held ones, and takes all others away but those on their way.
    fn settle_outputs(&mut self, all: Vec<OutputInfo>) {
        let mut all = self.beside_lid(all);
        let held =
            self.outputs.entries.values().map(|entry| &entry.info).filter(|info| self.outputs.held.holds(info.id));
        let held: Vec<_> = held.cloned().collect();
        // Before they are there, so that no window gets a size of another scale or layout first.
        self.say_of(&mut all);
        let mirrors = self.take_mirrors(&mut all, !held.is_empty());
        self.set_apart(&mut all);
        all.extend(held);
        self.outputs.held.sort(&mut all);
        let stays = |id: OutputId| all.iter().any(|info| info.id == id);
        let goes: Vec<_> = self.outputs.ids().into_iter().filter(|id| !stays(*id)).collect();
        self.end_strokes(&goes);
        // A preview in the hand stays there for as long as only a wait begins or ends.
        let is_same = |info: &OutputInfo| self.outputs.info(info.id).is_some_and(|before| before.is_like(info));
        if !goes.is_empty() || !all.iter().all(is_same) {
            self.set_preview_down(false);
        }
        let hand = self.outputs_change();
        let gone = self.outputs.ids().into_iter().filter(|id| !all.iter().any(|info| info.id == *id));
        let mut gone: Vec<_> = gone.filter_map(|id| Some((id, self.outputs.entries.remove(&id)?))).collect();
        let ids: Vec<_> = gone.iter().map(|(id, _)| *id).collect();
        let mut left: Vec<_> = Vec::new();
        // No app can have bound the others yet.
        if self.outputs.ids().iter().all(|id| self.outputs.fresh.contains(id))
            && let Some((_, last)) = gone.pop()
        {
            left.extend(self.outputs.last.replace((last.output, last.globals)));
        }
        left.extend(gone.into_iter().map(|(_, entry)| (entry.output, entry.globals)));

        let mut order: Vec<_> = all.iter().map(|info| info.id).collect();
        let new: Vec<_> = order
            .iter()
            .copied()
            .filter(|id| self.desktop.layout().output(*id).is_none() || ids.contains(id))
            .collect();
        for info in all {
            let id = info.id;
            self.put_output(info);
            let Some(entry) = self.outputs.entries.get_mut(&id) else { continue };
            entry.apart = false;
            if entry.globals.others.is_none() {
                let others = entry.output.create_global_with_filter::<Self, _>(&self.display, |client| {
                    // Xwayland has outputs of its own.
                    !is_own(client) && !crate::x11::is_xwayland(client)
                });
                entry.globals.others = Some(others);
                self.outputs.fresh.insert(id);
            }
            // One that is held is lit only when it is not that any more.
            if !self.outputs.held.holds(id)
                && let Some(coming) = entry.coming.take()
            {
                self.is_lit(id, coming);
            }
        }
        self.look_at_start();
        self.place_outputs(&order);
        self.primary_first(&mut order);
        self.offer_buffers();
        let set = order.iter().filter_map(|id| Some(self.outputs.entries.get(id)?.as_laid_out()));
        self.apply(Command::SetOutputs(set.collect()));
        for id in ids {
            self.take_apart(id);
        }
        self.follow_bars();
        // An open dialog darkens the new ones as well.
        self.dim();
        self.outputs_changed(hand);
        // One that goes over all of them is another one now.
        self.want_wallpaper();
        self.place_cursor();
        left.into_iter().for_each(|(output, globals)| self.retire(output, globals.all()));
        if !self.outputs.ids().is_empty() {
            self.retire_last();
        }
        new.into_iter().for_each(|id| self.redraw(id));
        self.set_mirrors(mirrors);
        self.note_power();
        self.look_at_offers();
        self.share_lid();
        self.look_at_idle();
    }

    /// Nothing moves under a hand, so a display that is lit while one holds something is only for the shell until it has let go.
    fn set_apart(&mut self, all: &mut Vec<OutputInfo>) {
        let apart = self.outputs.entries.iter().filter(|(_, entry)| entry.apart).map(|(id, _)| *id);
        for id in apart.collect::<Vec<_>>() {
            if !all.iter().any(|info| info.id == id)
                && let Some(entry) = self.outputs.entries.remove(&id)
            {
                self.take_apart(id);
                self.retire(entry.output, entry.globals.all());
            }
        }
        if !self.is_held_up() {
            return;
        }
        all.retain(|info| {
            // One that was held never left the layout.
            if self.desktop.layout().output(info.id).is_some() {
                return true;
            }
            self.put_output(info.clone());
            let Some(entry) = self.outputs.entries.get_mut(&info.id) else { return true };
            entry.apart = true;
            match entry.coming.take() {
                Some(coming) => self.is_lit(info.id, coming),
                None => self.want_wallpaper(),
            }
            self.redraw(info.id);
            false
        });
        self.outputs.held.waits_for_hand |= self.outputs.entries.values().any(|entry| entry.apart);
    }

    /// Takes away what was made for a display that is gone.
    fn take_apart(&mut self, id: OutputId) {
        self.finish_surfaces(id);
        self.finish_layers(id);
        self.scene.remove_output(id);
        self.forget_left();
        self.end_captures(Of::Output(id));
        self.forget_pictures(id);
        self.drop_papers();
    }

    fn forget_pictures(&mut self, id: OutputId) {
        self.guests_leave(id);
        self.remove_frames(id);
        for device in self.backend.devices() {
            if let Some(renderer) = self.backend.renderer(device) {
                renderer.forget_output(id);
            }
        }
    }

    /// Makes what the shell and the scene know of a display, or brings it up to another mode.
    fn put_output(&mut self, info: OutputInfo) {
        let OutputInfo { id, size, transform, scale, refresh, .. } = info;
        let logical = |pixels: i32| (f64::from(pixels) / scale).round();
        let (width, height) = (logical(size.0), logical(size.1));
        let (mode, by) = (Mode { size: info.mode().into(), refresh }, Scale::Fractional(scale));
        if let Some(entry) = self.outputs.entries.get_mut(&id) {
            let same = entry.info.is_like(&info);
            // It can hang on another connector now.
            let before = std::mem::replace(&mut entry.info, info);
            if same {
                return;
            }
            (entry.rect.width, entry.rect.height) = (width, height);
            entry.output.delete_mode(Mode { size: before.mode().into(), refresh: before.refresh });
            entry.output.change_current_state(Some(mode), Some(transform), Some(by), None);
            entry.output.set_preferred(mode);
            // What moves behind the lock or back is on its way over the old size.
            self.cut_passage();
            self.resize_output_nodes(id, size, scale);
            self.want_wallpaper();
            self.surfaces_resized(id);
            self.arrange_layers(id);
            self.redraw(id);
            return;
        }
        let or_unknown = |text: &str| if text.is_empty() { "Unknown".into() } else { text.into() };
        let output = Output::new(
            info.name.clone(),
            PhysicalProperties {
                size: info.millimetres.into(),
                subpixel: Subpixel::Unknown,
                make: or_unknown(&info.identity.maker),
                model: or_unknown(&info.identity.model),
                serial_number: info.identity.serial.clone(),
            },
        );
        // Where it is follows with all others.
        let x = self.outputs.entries.values().map(|entry| entry.rect.x + entry.rect.width).fold(0., f64::max);
        let rect = Rect::new(x, 0., width, height);
        output.change_current_state(Some(mode), Some(transform), Some(by), Some((x as i32, 0).into()));
        output.set_preferred(mode);
        let own = output.create_global_with_filter::<Self, _>(&self.display, is_own);
        self.add_output_nodes(id, size, scale);
        let globals = Globals { own, others: None };
        let entry = Entry {
            info,
            rect,
            reserved: Reserved::default(),
            bar: Insets::default(),
            output,
            globals,
            coming: None,
            apart: false,
        };
        self.outputs.entries.insert(id, entry);
        self.measure_renderers();
        self.offer_sync();
        self.share_found(id);
    }

    /// Keeps windows this far from the edges of an output, in place of what the same one asked for before.
    pub(crate) fn reserve(&mut self, id: OutputId, by: Reserver, insets: Insets) {
        let Some(entry) = self.outputs.entries.get_mut(&id) else { return };
        let reserved = entry.reserved.set(by, insets);
        let Some(mut output) = self.desktop.layout().output(id).cloned() else { return };
        if output.reserved != reserved {
            output.reserved = reserved;
            self.apply(Command::SetOutput(output));
            if by == Reserver::Panel {
                self.arrange_layers(id);
            }
        }
    }

    /// Says what the bar of an output covers, for all that keeps clear of one that windows go under.
    pub(crate) fn cover_with_bar(&mut self, id: OutputId, bar: Insets) {
        let Some(entry) = self.outputs.entries.get_mut(&id) else { return };
        entry.bar = bar;
        let Some(output) = self.desktop.layout().output(id).filter(|output| output.bar != bar) else { return };
        self.apply(Command::SetOutput(LayoutOutput { bar, ..output.clone() }));
    }

    /// Has the last output go some time after the next has come.
    fn retire_last(&mut self) {
        let Some((last, _)) = self.outputs.last.clone() else { return };
        self.after(LAST_STAYS, move |state| {
            if let Some((output, globals)) = state.outputs.last.take_if(|(output, _)| *output == last) {
                state.retire(output, globals.all());
            }
        });
    }

    /// Tells the clients that an output is gone, once everything on it is on another.
    pub(crate) fn retire(&mut self, output: Output, globals: impl IntoIterator<Item = GlobalId>) {
        output.leave_all();
        for global in globals {
            self.display.disable_global::<Self>(global.clone());
            self.after(GLOBAL_STAYS, move |state| state.display.remove_global::<Self>(global));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_height_of_the_panel_keeps_what_layer_shell_reserved() {
        let top = |top| Insets { top, ..Insets::default() };
        let mut reserved = Reserved::default();
        reserved.set(Reserver::Panel, top(32.));
        assert_eq!(reserved.set(Reserver::Layers, Insets { left: 60., ..top(40.) }), Insets { left: 60., ..top(72.) });
        assert_eq!(reserved.set(Reserver::Panel, top(64.)).top, 104.);
        assert_eq!(reserved.set(Reserver::Layers, Insets::default()), top(64.));
    }
}
