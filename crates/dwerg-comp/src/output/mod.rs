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

struct Entry {
    info: OutputInfo,
    /// Logical.
    rect: Rect,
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
        self.offer_buffers();
        self.add_output_nodes(id, info.size, info.scale);
        self.outputs.entries.insert(id, Entry { info, rect, output, global });
        self.apply(Command::SetOutput(LayoutOutput { id, rect, reserved: Insets::default(), notch }));
        self.redraw(id);
    }

    /// A display is gone. For the backend.
    pub fn remove_output(&mut self, id: OutputId) {
        let Some(entry) = self.outputs.entries.remove(&id) else { return };
        self.apply(Command::RemoveOutput(id));
        self.finish_surfaces(id);
        self.scene.remove_output(id);
        self.frames.remove(id);
        self.display.remove_global::<Self>(entry.global);
    }
}
