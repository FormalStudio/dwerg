//! Draw the display before the next gesture update, without waiting for the shell or reading back on key-down.
use std::time::Duration;

use dwerg_layout::{View, WindowId};
use smithay::wayland::image_capture_source::ImageCaptureSource;

use super::{
    Begun, DeviceId, Of, Offscreen, OutputId, Owner, Pixels, Rect, Rectangle, Resource, Size, State, Stream, Time,
    complain,
};

/// How long the shell has to put its picker over the overview, and to ask where the windows are in the frozen picture.
const OPENS: Duration = Duration::from_secs(1);

pub(super) struct Snapshot {
    serial: u32,
    /// Those of earlier presses that the shell may still ask with.
    replaced: Vec<u32>,
    /// Whether the shell reads it.
    asked: bool,
    windows: Vec<(u32, Rect)>,
    pub(super) output: OutputId,
    local: bool,
    device: DeviceId,
    size: Size<i32, Pixels>,
    at: Time,
    picture: Offscreen,
}

impl Snapshot {
    fn answers(&self, serial: u32) -> bool {
        self.serial == serial || self.replaced.contains(&serial)
    }
}

struct Serial(u32);

impl State {
    pub(crate) fn take_snapshot(&mut self, name: &str) {
        if self.is_locked() || self.ready.at_login() {
            return;
        }
        // Quick Settings must finish closing before the shell takes that picture.
        let quick = self.popup_visible("quick-settings");
        if quick || !self.shell_desktops().any(|to| to.version() >= 6) {
            return self.tell_action(name);
        }
        let Some(output) = self.swiped().or_else(|| self.output_with_keys()) else { return };
        let (is_modal, opens) = (self.is_modal(), self.now() + OPENS);
        let captures = &mut self.protocols.captures;
        // The tool of the last press is on its way.
        if captures.frozen.as_ref().is_some_and(|shot| shot.asked) {
            return;
        }
        // The shell does not ask for the one of a press that ends a recording, and that must not cost the next press.
        let mut replaced = Vec::new();
        if let Some(before) = captures.frozen.take().filter(|before| before.output == output) {
            replaced = before.replaced;
            replaced.push(before.serial);
        }
        let serial = captures.next;
        captures.next = serial.saturating_sub(1);
        captures.picker = (name != "screenshot-screen" && !is_modal).then_some(opens);
        let frozen = self.draw_snapshot(output, serial);
        self.protocols.captures.frozen = frozen.map(|shot| Snapshot { replaced, ..shot });
        self.after(Duration::from_secs(3), move |state| {
            state.protocols.captures.frozen.take_if(|shot| shot.serial == serial);
        });
        for to in self.shell_desktops().filter(|to| to.version() >= 6) {
            to.frozen(name.to_owned(), output.raw(), serial);
        }
    }

    fn draw_snapshot(&mut self, output: OutputId, serial: u32) -> Option<Snapshot> {
        self.lay_committed();
        let device = self.outputs.info(output)?.device;
        let local = self.can_print_locally();
        let at = self.now();
        let windows = self.windows_seen(output);
        let mut frame = self.scene.sample(output, at)?;
        if !local {
            frame = self.shared_frame(&frame, true)?.into_owned();
        }
        if let Some(cursor) = self.cursor_node(output) {
            let nodes = self.family(cursor);
            frame.quads.retain(|quad| !nodes.contains(&quad.node));
        }
        // The tool of the press before may still fade.
        for node in self.dialog_nodes("screenshot") {
            let nodes = self.family(node);
            frame.quads.retain(|quad| !nodes.contains(&quad.node));
        }
        frame.fullscreen = None;
        frame.output = OutputId::new(serial)?;
        self.bring_for_reading(device, &frame);
        let renderer = self.backend.renderer(device)?;
        let result = renderer.offscreen(frame.size).and_then(|mut picture| {
            renderer.draw(&frame, &mut picture)?;
            let (replaced, size) = (Vec::new(), frame.size.into());
            Ok(Snapshot { serial, replaced, asked: false, windows, output, local, device, size, at, picture })
        });
        renderer.forget_output(frame.output);
        self.keep_read(device, &frame);
        result.inspect_err(complain).ok()
    }

    /// The listed windows that an output shows, from the front to the back, and where on it they are drawn.
    pub(crate) fn capture_targets(&self, output: OutputId) -> Vec<(u32, Rect)> {
        let recent = |shot: &&Snapshot| shot.output == output && self.now() < shot.at + OPENS;
        match self.protocols.captures.frozen.as_ref().filter(recent) {
            Some(shot) => shot.windows.clone(),
            None => self.windows_seen(output),
        }
    }

    fn windows_seen(&self, output: OutputId) -> Vec<(u32, Rect)> {
        let Some(area) = self.outputs.rect(output) else { return Vec::new() };
        let (layout, is_overview) = (self.desktop.layout(), self.desktop.view() != View::Desktop);
        let visible = |w: &dwerg_layout::Window| {
            let is_on = if is_overview { self.window_output(w.id) == Some(output) } else { w.rect.meets(area) };
            w.standing.is_listed() && layout.is_visible(w.id) && is_on
        };
        let place = |id: WindowId| {
            let rect = layout.window(id)?.rect;
            if !is_overview {
                return Some((id.raw(), Rect { x: rect.x - area.x, y: rect.y - area.y, ..rect }));
            }
            let (at, scale) = self.desktop.preview_at(&self.scene, id, self.now())?;
            Some((id.raw(), Rect::new(at.x, at.y, rect.width * scale, rect.height * scale)))
        };
        layout.stacked_among(visible).into_iter().rev().filter_map(place).collect()
    }

    /// Whether the picker of a shortcut opens at any moment. A press on the overview until then is meant for it.
    pub(crate) fn awaits_picker(&self) -> bool {
        self.protocols.captures.picker.is_some_and(|until| self.now() < until)
    }

    pub(crate) fn forget_picker(&mut self) {
        self.protocols.captures.picker = None;
    }

    pub(crate) fn frozen_source(&mut self, serial: u32, image: &ImageCaptureSource) {
        if let Some(shot) = self.protocols.captures.frozen.as_mut().filter(|shot| shot.answers(serial)) {
            shot.asked = true;
            image.user_data().insert_if_missing_threadsafe(|| Of::Output(shot.output));
            image.user_data().insert_if_missing_threadsafe(|| Serial(serial));
        }
    }

    pub(super) fn copy_snapshot(&mut self, stream: &mut Stream, local: bool, begun: &mut Vec<Begun>) -> bool {
        let Owner::Session(session) = &stream.owner else { return false };
        let source = session.source();
        let Some(Serial(serial)) = source.user_data().get::<Serial>() else { return false };
        if stream.wanted.is_empty() {
            return true;
        }
        let frozen = self.protocols.captures.frozen.take_if(|shot| shot.answers(*serial));
        let Some(mut shot) = frozen.filter(|shot| {
            (!shot.local || local)
                && self.captured_size(stream.of) == Some(shot.size)
                && self.outputs.info(shot.output).is_some_and(|info| info.device == shot.device)
        }) else {
            stream.fail_all();
            return true;
        };
        let whole = Rectangle::from_size(shot.size);
        for wanted in stream.wanted.drain(..) {
            // Direct GPU writes could disclose local pixels before the delivery check.
            if shot.local && super::get_dmabuf(&wanted.buffer).is_ok() {
                wanted.answer.refuse();
                continue;
            }
            if let Some((mut copy, ready, reads)) =
                self.copy(shot.device, &mut shot.picture, whole, Some(whole), wanted, shot.at)
            {
                copy.local = shot.local;
                begun.push(Begun { stream: stream.number, number: copy.number, ready, reads });
                stream.copies.push(copy);
            }
        }
        true
    }
}
