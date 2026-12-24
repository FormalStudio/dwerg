//! Displays as clients see them: `wl_output`, `xdg_output`, scale and place.

use std::collections::BTreeMap;

use dwerg_layout::{Command, Insets, Output as LayoutOutput, OutputId, Rect};
use smithay::reexports::wayland_server::DisplayHandle;
use smithay::{
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::wayland_server::{backend::GlobalId, protocol::wl_output::WlOutput},
    utils::Transform,
    wayland::output::{OutputHandler, OutputManagerState},
};

use crate::{State, backend::OutputInfo};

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

/// The outputs there are.
pub struct Outputs {
    entries: BTreeMap<OutputId, Entry>,
    _manager: OutputManagerState,
}

impl Outputs {
    pub(crate) fn new(display: &DisplayHandle) -> Self {
        Self { entries: BTreeMap::new(), _manager: OutputManagerState::new_with_xdg_output::<State>(display) }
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

    /// The output behind a client's object.
    pub fn from_resource(&self, resource: &WlOutput) -> Option<OutputId> {
        let output = Output::from_resource(resource)?;
        self.entries.iter().find(|(_, entry)| entry.output == output).map(|(id, _)| *id)
    }
}

impl OutputHandler for State {}

impl State {
    /// A display is there. For the backend.
    pub fn add_output(&mut self, info: OutputInfo) {
        let id = info.id;
        let x = self.outputs.entries.values().map(|entry| entry.rect.x + entry.rect.width).fold(0., f64::max);
        let logical = |pixels: i32| (f64::from(pixels) / info.scale).round();
        let rect = Rect::new(x, 0., logical(info.size.0), logical(info.size.1));
        let output = Output::new(
            info.name.clone(),
            PhysicalProperties {
                size: info.millimetres.into(),
                subpixel: Subpixel::Unknown,
                make: "Unknown".into(),
                model: info.description.clone(),
                serial_number: String::new(),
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
        let new = LayoutOutput { id, rect, reserved: Insets::default(), notch };
        let all = self.desktop.layout().outputs().filter(|output| output.id != id).cloned().chain([new]);
        self.apply(Command::SetOutputs(all.collect()));
        self.redraw(id);
    }

    /// Keeps windows this far from the edges of an output, in place of what the same one asked for before.
    pub(crate) fn reserve(&mut self, id: OutputId, by: Reserver, insets: Insets) {
        let Some(entry) = self.outputs.entries.get_mut(&id) else { return };
        let reserved = entry.reserved.set(by, insets);
        let Some(mut output) = self.desktop.layout().output(id).cloned() else { return };
        if output.reserved != reserved {
            output.reserved = reserved;
            self.apply(Command::SetOutput(output));
        }
    }

    /// A display is gone. For the backend.
    pub fn remove_output(&mut self, id: OutputId) {
        let Some(entry) = self.outputs.entries.remove(&id) else { return };
        let left = self.desktop.layout().outputs().filter(|output| output.id != id).cloned();
        self.apply(Command::SetOutputs(left.collect()));
        self.finish_surfaces(id);
        self.scene.remove_output(id);
        self.remove_frames(id);
        for device in self.backend.devices() {
            if let Some(renderer) = self.backend.renderer(device) {
                renderer.forget_output(id);
            }
        }
        self.display.remove_global::<Self>(entry.global);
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
