//! Displays as clients see them: `wl_output`, `xdg_output`, scale and place.

mod identity;

use std::{collections::BTreeMap, time::Duration};

use dwerg_anim::Time;
use dwerg_layout::{Command, Insets, Output as LayoutOutput, OutputId, Rect};
use smithay::reexports::wayland_server::DisplayHandle;
use smithay::{
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::wayland_server::{backend::GlobalId, protocol::wl_output::WlOutput},
    utils::Transform,
    wayland::output::{OutputHandler, OutputManagerState},
};

pub use self::identity::{Identity, recognise};
use crate::{State, backend::OutputInfo, protocols::Of};

/// Who keeps windows away from an output's edges. Each knows its own part only, and [`State::reserve`] adds them up.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reserver {
    /// The shell's top bar.
    Panel,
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
    output: Output,
    global: GlobalId,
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
    last: Option<(Output, GlobalId)>,
    _manager: OutputManagerState,
}

impl Outputs {
    pub(crate) fn new(display: &DisplayHandle) -> Self {
        Self {
            entries: BTreeMap::new(),
            last: None,
            _manager: OutputManagerState::new_with_xdg_output::<State>(display),
        }
    }

    /// The numbers of all outputs.
    pub fn ids(&self) -> Vec<OutputId> {
        self.entries.keys().copied().collect()
    }

    /// What the backend said of an output.
    pub fn info(&self, id: OutputId) -> Option<&OutputInfo> {
        self.entries.get(&id).map(|entry| &entry.info)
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
    pub fn set_outputs(&mut self, all: Vec<OutputInfo>) {
        let held = self.outputs_change();
        let gone = self.outputs.ids().into_iter().filter(|id| !all.iter().any(|info| info.id == *id));
        let mut gone: Vec<_> = gone.filter_map(|id| Some((id, self.outputs.entries.remove(&id)?))).collect();
        let ids: Vec<_> = gone.iter().map(|(id, _)| *id).collect();
        let mut left: Vec<_> = Vec::new();
        if self.outputs.entries.is_empty()
            && let Some((_, last)) = gone.pop()
        {
            left.extend(self.outputs.last.replace((last.output, last.global)));
        }
        left.extend(gone.into_iter().map(|(_, entry)| (entry.output, entry.global)));

        let mut new = Vec::new();
        let mut set = Vec::with_capacity(all.len());
        for info in all {
            let known = self.desktop.layout().output(info.id).filter(|output| self.outputs.info(output.id).is_some());
            set.push(known.cloned().unwrap_or_else(|| {
                new.push(info.id);
                self.new_output(info)
            }));
        }
        if !new.is_empty() {
            self.measure_renderers();
            self.offer_sync();
        }
        self.offer_buffers();
        self.apply(Command::SetOutputs(set));
        for id in ids {
            self.finish_surfaces(id);
            self.finish_layers(id);
            self.scene.remove_output(id);
            self.forget_left();
            self.end_captures(Of::Output(id));
            self.remove_frames(id);
            for device in self.backend.devices() {
                if let Some(renderer) = self.backend.renderer(device) {
                    renderer.forget_output(id);
                }
            }
        }
        // An open dialog darkens the new ones as well.
        self.dim();
        self.outputs_changed(held);
        self.place_cursor();
        left.into_iter().for_each(|(output, global)| self.retire(output, global));
        if !self.outputs.entries.is_empty() {
            self.retire_last();
        }
        new.into_iter().for_each(|id| self.redraw(id));
        self.note_power();
    }

    /// A display is ready to be lit in this mode, and waits for its first picture. For the backend, before the display is one of
    /// [`Backend::outputs`](crate::backend::Backend::outputs), and again when it gets another mode, which makes void what was
    /// drawn for the last one. The answer is [`Backend::light`](crate::backend::Backend::light), at once or later.
    ///
    /// `since` is when the monitor was found, also after another mode. It ends with [`set_outputs`](Self::set_outputs), where
    /// the display is lit, or with [`output_stays_away`](Self::output_stays_away).
    pub fn output_comes(&mut self, info: OutputInfo, _since: Time) {
        self.backend.light(info.id, None);
    }

    /// A display that was to come does not: it takes no mode, its cable was pulled, or another session has the card. For the
    /// backend. Nothing is left of what was made for it, and nothing is owed to it.
    pub fn output_stays_away(&mut self, _output: OutputId) {}

    /// Makes what clients and the scene know of a display, and gives what the layout is to know.
    fn new_output(&mut self, info: OutputInfo) -> LayoutOutput {
        let id = info.id;
        let x = self.outputs.entries.values().map(|entry| entry.rect.x + entry.rect.width).fold(0., f64::max);
        let logical = |pixels: i32| (f64::from(pixels) / info.scale).round();
        let rect = Rect::new(x, 0., logical(info.size.0), logical(info.size.1));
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
        let mode = Mode { size: info.size.into(), refresh: info.refresh };
        let scale = Scale::Fractional(info.scale);
        output.change_current_state(Some(mode), Some(Transform::Normal), Some(scale), Some((x as i32, 0).into()));
        output.set_preferred(mode);
        let global = output.create_global::<Self>(&self.display);
        let notch = info
            .notch
            .map(|n| Rect::new(n.x / info.scale, n.y / info.scale, n.width / info.scale, n.height / info.scale));
        self.add_output_nodes(id, info.size, info.scale);
        self.outputs.entries.insert(id, Entry { info, rect, reserved: Reserved::default(), output, global });
        LayoutOutput { id, rect, reserved: Insets::default(), notch }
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

    /// Has the last output go some time after the next has come.
    fn retire_last(&mut self) {
        let Some((last, _)) = self.outputs.last.clone() else { return };
        self.after(LAST_STAYS, move |state| {
            if let Some((output, global)) = state.outputs.last.take_if(|(output, _)| *output == last) {
                state.retire(output, global);
            }
        });
    }

    /// Tells the clients that an output is gone, once everything on it is on another.
    fn retire(&mut self, output: Output, global: GlobalId) {
        output.leave_all();
        self.display.disable_global::<Self>(global.clone());
        self.after(GLOBAL_STAYS, move |state| state.display.remove_global::<Self>(global));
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
