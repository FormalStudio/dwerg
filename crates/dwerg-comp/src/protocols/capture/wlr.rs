//! `wlr-screencopy-unstable-v1`: one picture of a display at a time. It is deprecated, but the only one that `wf-recorder`
//! and older versions of `grim` know. A program that asks again through the same manager follows a stream.

use std::sync::atomic::{AtomicBool, Ordering};

use dwerg_anim::Time;
use dwerg_layout::OutputId;
use smithay::{
    backend::allocator::Fourcc,
    reexports::{
        wayland_protocols_wlr::screencopy::v1::server::{
            zwlr_screencopy_frame_v1::{self, Flags, ZwlrScreencopyFrameV1},
            zwlr_screencopy_manager_v1::{self, ZwlrScreencopyManagerV1},
        },
        wayland_server::{
            Client, DataInit, DisplayHandle, New, Resource,
            backend::ClientId,
            protocol::{wl_output::WlOutput, wl_shm::Format},
        },
    },
    utils::{Buffer as Pixels, Rectangle},
    wayland::{Dispatch2, GlobalDispatch2},
};

use super::{Answer, Of, Owner, Shows, Stream, Wanted, kind, on_panel};
use crate::{
    State,
    access::{Access, Restricted},
};

struct Global(Box<dyn Fn(&Client) -> bool + Send + Sync>);

pub(super) fn offer(display: &DisplayHandle, access: &Access) {
    let filter = Box::new(access.filter(Restricted::ScreenCapture));
    display.create_global::<State, ZwlrScreencopyManagerV1, _>(3, Global(filter));
}

/// A frame that a client waits for, and whether it is to be told what changed.
pub(super) struct Asked(ZwlrScreencopyFrameV1, bool);

impl Asked {
    pub fn give(self, changed: Rectangle<i32, Pixels>, at: Time) {
        let Self(frame, damage) = self;
        frame.flags(Flags::empty());
        if damage {
            let (x, y, width, height) = (changed.loc.x, changed.loc.y, changed.size.w, changed.size.h);
            frame.damage(x as u32, y as u32, width as u32, height as u32);
        }
        let (at, seconds) = (at.since_start(), at.since_start().as_secs());
        frame.ready((seconds >> 32) as u32, seconds as u32, at.subsec_nanos());
    }

    pub fn fail(self) {
        self.0.failed();
    }
}

/// What a frame is of.
struct Piece {
    manager: ZwlrScreencopyManagerV1,
    output: OutputId,
    shows: Shows,
    part: Rectangle<i32, Pixels>,
    used: AtomicBool,
}

impl State {
    /// The part of an output's panel that a client means, all of it unless it names a piece in logical pixels.
    fn piece(&self, output: OutputId, named: Option<[i32; 4]>) -> Option<Rectangle<i32, Pixels>> {
        let info = self.outputs.info(output)?;
        let Some([x, y, width, height]) = named else { return Some(Rectangle::from_size(info.mode().into())) };
        let edge = |at: f64, most: i32| (at * info.scale).round().clamp(0., f64::from(most)) as i32;
        let (x, y, width, height) = (f64::from(x), f64::from(y), f64::from(width), f64::from(height));
        let (left, right) = (edge(x, info.size.0), edge(x + width, info.size.0));
        let (top, bottom) = (edge(y, info.size.1), edge(y + height, info.size.1));
        let part = || Rectangle::new((left, top).into(), (right - left, bottom - top).into());
        (left < right && top < bottom).then(|| on_panel(info.transform, part(), info.size.into()))
    }

    fn offer_piece(
        &mut self,
        manager: &ZwlrScreencopyManagerV1,
        frame: New<ZwlrScreencopyFrameV1>,
        output: &WlOutput,
        overlay: i32,
        named: Option<[i32; 4]>,
        init: &mut DataInit<'_, Self>,
    ) {
        let output = self.outputs.from_resource(output);
        let part = output.and_then(|output| Some((output, self.piece(output, named)?)));
        let Some((output, part)) = part else { return init.init(frame, Nothing).failed() };
        let shows = if overlay == 0 { Shows::WithoutPointer } else { Shows::All };
        let (width, height) = (part.size.w as u32, part.size.h as u32);
        let used = AtomicBool::new(false);
        let frame = init.init(frame, Piece { manager: manager.clone(), output, shows, part, used });
        frame.buffer(Format::Xrgb8888, width, height, width * 4);
        if frame.version() >= zwlr_screencopy_frame_v1::EVT_BUFFER_DONE_SINCE {
            let into = self.captured_into(Of::Output(output), None);
            if into.is_some_and(|(_, formats)| formats.iter().any(|(code, _)| *code == Fourcc::Xrgb8888)) {
                frame.linux_dmabuf(Fourcc::Xrgb8888 as u32, width, height);
            }
            frame.buffer_done();
        }
    }
}

impl GlobalDispatch2<ZwlrScreencopyManagerV1, State> for Global {
    fn bind(
        &self,
        _: &mut State,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwlrScreencopyManagerV1>,
        init: &mut DataInit<'_, State>,
    ) {
        init.init(resource, Making);
    }

    fn can_view(&self, client: &Client) -> bool {
        (self.0)(client)
    }
}

struct Making;

impl Dispatch2<ZwlrScreencopyManagerV1, State> for Making {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        manager: &ZwlrScreencopyManagerV1,
        request: zwlr_screencopy_manager_v1::Request,
        _: &DisplayHandle,
        init: &mut DataInit<'_, State>,
    ) {
        use zwlr_screencopy_manager_v1::Request;
        match request {
            Request::CaptureOutput { frame, overlay_cursor, output } => {
                state.offer_piece(manager, frame, &output, overlay_cursor, None, init);
            }
            Request::CaptureOutputRegion { frame, overlay_cursor, output, x, y, width, height } => {
                state.offer_piece(manager, frame, &output, overlay_cursor, Some([x, y, width, height]), init);
            }
            _ => {}
        }
    }

    fn destroyed(&self, state: &mut State, _: ClientId, _: &ZwlrScreencopyManagerV1) {
        state.end_streams(Stream::is_over);
    }
}

/// Of a frame that failed before it was anything.
struct Nothing;

impl Dispatch2<ZwlrScreencopyFrameV1, State> for Nothing {
    fn request(
        &self,
        _: &mut State,
        _: &Client,
        _: &ZwlrScreencopyFrameV1,
        _: zwlr_screencopy_frame_v1::Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, State>,
    ) {
    }
}

impl Dispatch2<ZwlrScreencopyFrameV1, State> for Piece {
    fn request(
        &self,
        state: &mut State,
        client: &Client,
        frame: &ZwlrScreencopyFrameV1,
        request: zwlr_screencopy_frame_v1::Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, State>,
    ) {
        use zwlr_screencopy_frame_v1::{Error, Request};
        let (buffer, waits) = match request {
            Request::Copy { buffer } => (buffer, false),
            Request::CopyWithDamage { buffer } => (buffer, true),
            _ => return,
        };
        if self.used.swap(true, Ordering::Relaxed) {
            return frame.post_error(Error::AlreadyUsed, "the frame was copied before");
        }
        if kind(&buffer, self.part.size).is_none() {
            return frame.post_error(Error::InvalidBuffer, "the buffer is not as the frame said");
        }
        let of = Of::Output(self.output);
        let is = |stream: &Stream| {
            let own = matches!(&stream.owner, Owner::Manager(manager) if *manager == self.manager);
            own && (stream.of, stream.shows) == (of, self.shows)
        };
        if !state.protocols.captures.streams.iter().any(is) {
            let Some(size) = state.captured_size(of).filter(|_| state.has_room()) else { return frame.failed() };
            state.add_stream(of, self.shows, size, Owner::Manager(self.manager.clone()), None);
        }
        let (client, answer) = (client.id(), Answer::Wlr(Asked(frame.clone(), waits)));
        state.want(is, Wanted { client, answer, buffer, part: Some(self.part), old: None, waits });
    }

    fn destroyed(&self, state: &mut State, _: ClientId, frame: &ZwlrScreencopyFrameV1) {
        state.forget_wanted(|answer| matches!(answer, Answer::Wlr(Asked(own, _)) if own == frame));
        state.end_streams(Stream::is_over);
    }
}
