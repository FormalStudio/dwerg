//! Draw the display before the next gesture update, without waiting for the shell or reading back on key-down.
use std::time::Duration;

use smithay::wayland::image_capture_source::ImageCaptureSource;

use super::{
    Begun, DeviceId, Of, Offscreen, OutputId, Owner, Pixels, Rectangle, Resource, Size, State, Stream, Time, complain,
};

pub(super) struct Snapshot {
    serial: u32,
    pub(super) output: OutputId,
    local: bool,
    device: DeviceId,
    size: Size<i32, Pixels>,
    at: Time,
    picture: Offscreen,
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
        let captures = &mut self.protocols.captures;
        if captures.frozen.is_some() {
            return;
        }
        let serial = captures.next;
        captures.next = serial.saturating_sub(1);
        let frozen = self.draw_snapshot(output, serial);
        self.protocols.captures.frozen = frozen;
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
        let mut frame = self.scene.sample(output, at)?;
        if !local {
            frame = self.shared_frame(&frame)?.into_owned();
        }
        if let Some(cursor) = self.cursor_node(output) {
            let nodes = self.family(cursor);
            frame.quads.retain(|quad| !nodes.contains(&quad.node));
        }
        frame.fullscreen = None;
        frame.output = OutputId::new(serial)?;
        self.bring_for_reading(device, &frame);
        let renderer = self.backend.renderer(device)?;
        let result = renderer.offscreen(frame.size).and_then(|mut picture| {
            renderer.draw(&frame, &mut picture)?;
            Ok(Snapshot { serial, output, local, device, size: frame.size.into(), at, picture })
        });
        renderer.forget_output(frame.output);
        self.keep_read(device, &frame);
        result.inspect_err(complain).ok()
    }

    pub(crate) fn frozen_source(&self, serial: u32, image: &ImageCaptureSource) {
        if let Some(shot) = self.protocols.captures.frozen.as_ref().filter(|shot| shot.serial == serial) {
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
        let frozen = self.protocols.captures.frozen.take_if(|shot| shot.serial == *serial);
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
