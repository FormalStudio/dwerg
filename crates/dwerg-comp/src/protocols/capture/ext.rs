//! `ext-image-copy-capture-v1`: a stream of a display, of a window, or of the pointer on one of them by itself.

use std::sync::Arc;

use dwerg_anim::Time;
use dwerg_layout::OutputId;
use smithay::{
    backend::drm::DrmNode,
    output::Output,
    reexports::wayland_server::{Client, DisplayHandle, Resource, protocol::wl_pointer::WlPointer},
    utils::{Buffer as Pixels, Rectangle, Size, Transform},
    wayland::{
        foreign_toplevel_list::ForeignToplevelHandle,
        image_capture_source::{
            ImageCaptureSource, ImageCaptureSourceHandler, OutputCaptureSourceHandler, OutputCaptureSourceState,
            ToplevelCaptureSourceHandler, ToplevelCaptureSourceState,
        },
        image_copy_capture::{
            BufferConstraints, CaptureFailureReason, CursorSession, CursorSessionRef, DmabufConstraints, Frame,
            FrameRef, ImageCopyCaptureHandler, ImageCopyCaptureState, SessionRef,
        },
    },
};

pub(super) use smithay::wayland::image_copy_capture::{CursorSession as PointerSession, Session};

use super::{Answer, Dmabufs, ORDERS, Of, Owner, Shows, Stream, Wanted, pixels};
use crate::{
    State,
    access::{Access, Restricted},
    protocols::share::From,
};

pub(super) struct Globals {
    outputs: OutputCaptureSourceState,
    windows: ToplevelCaptureSourceState,
    copies: ImageCopyCaptureState,
}

impl Globals {
    pub fn new(display: &DisplayHandle, access: &Access) -> Self {
        let filter = |global| {
            let may = Arc::new(access.filter(global));
            move |client: &Client| may(client)
        };
        Self {
            outputs: OutputCaptureSourceState::new_with_filter::<State, _>(display, filter(Restricted::ScreenCapture)),
            windows: ToplevelCaptureSourceState::new_with_filter::<State, _>(
                display,
                filter(Restricted::ScreenCapture),
            ),
            copies: ImageCopyCaptureState::new_with_filter::<State, _>(display, filter(Restricted::Copies)),
        }
    }
}

pub(super) fn constraints(size: Size<i32, Pixels>, into: Option<Dmabufs>) -> BufferConstraints {
    let dma = into
        .filter(|(_, formats)| !formats.is_empty())
        .and_then(|(node, formats)| Some(DmabufConstraints { node: DrmNode::from_dev_id(node).ok()?, formats }));
    BufferConstraints { size, shm: ORDERS.to_vec(), dma }
}

/// A frame that a client waits for.
pub(super) struct Asked(Frame);

impl Asked {
    pub fn give(self, changed: Rectangle<i32, Pixels>, at: Time) {
        self.0.success(Transform::Normal, vec![changed], at.since_start());
    }

    pub fn refuse(self) {
        self.0.fail(CaptureFailureReason::BufferConstraints);
    }

    pub fn fail(self) {
        self.0.fail(CaptureFailureReason::Unknown);
    }
}

/// What a frame is to be, or none when its buffer is gone.
fn wanted(frame: Frame, size: Size<i32, Pixels>) -> Option<Wanted> {
    // The numbers are the client's, so nothing is added to them before they are cut off at the edge.
    let inside = |part: Rectangle<i32, Pixels>| {
        let (left, top) = (part.loc.x.clamp(0, size.w), part.loc.y.clamp(0, size.h));
        let (right, bottom) = (part.loc.x.saturating_add(part.size.w), part.loc.y.saturating_add(part.size.h));
        Rectangle::from_extremities((left, top), (right.clamp(left, size.w), bottom.clamp(top, size.h)))
    };
    let old = frame.damage().into_iter().map(inside).filter(|part| !part.is_empty()).reduce(Rectangle::merge);
    let buffer = frame.buffer();
    let client = buffer.client()?.id();
    Some(Wanted { client, buffer, answer: Answer::Ext(Asked(frame)), part: None, old, waits: true })
}

impl State {
    fn is_of(&self, source: &ImageCaptureSource) -> Option<Of> {
        if source.user_data().get::<From>().is_some() {
            return self.shared(source);
        }
        source.user_data().get::<Of>().copied()
    }

    fn new_stream(&mut self, source: &ImageCaptureSource, shows: Shows, size: Size<i32, Pixels>, owner: Owner) {
        if let Some(of) = self.is_of(source) {
            self.add_stream(of, shows, size, owner, source.user_data().get::<From>().copied());
        }
    }
}

impl ImageCaptureSourceHandler for State {}

impl OutputCaptureSourceHandler for State {
    fn output_capture_source_state(&mut self) -> &mut OutputCaptureSourceState {
        &mut self.protocols.captures.ext.outputs
    }

    fn output_source_created(&mut self, source: ImageCaptureSource, output: &Output) {
        let is = |id: &OutputId| self.outputs.output(*id) == Some(output);
        if let Some(id) = self.outputs.ids().into_iter().find(is) {
            source.user_data().insert_if_missing_threadsafe(|| Of::Output(id));
        }
    }
}

impl ToplevelCaptureSourceHandler for State {
    fn toplevel_capture_source_state(&mut self) -> &mut ToplevelCaptureSourceState {
        &mut self.protocols.captures.ext.windows
    }

    fn toplevel_source_created(&mut self, source: ImageCaptureSource, toplevel: ForeignToplevelHandle) {
        if let Some(id) = self.listed_window(&toplevel) {
            source.user_data().insert_if_missing_threadsafe(|| Of::Window(id));
        }
    }
}

impl ImageCopyCaptureHandler for State {
    fn image_copy_capture_state(&mut self) -> &mut ImageCopyCaptureState {
        &mut self.protocols.captures.ext.copies
    }

    fn capture_constraints(&mut self, source: &ImageCaptureSource) -> Option<BufferConstraints> {
        let of = self.is_of(source).filter(|_| self.has_room())?;
        Some(constraints(self.captured_size(of)?, self.captured_into(of, source.user_data().get::<From>().copied())))
    }

    /// The size that a shape of the theme has. What the pointer looks like is told with its first frame.
    fn cursor_capture_constraints(&mut self, source: &ImageCaptureSource, _: &WlPointer) -> Option<BufferConstraints> {
        let of = self.is_of(source).filter(|of| self.has_room() && self.captured_size(*of).is_some())?;
        let scale = self.outputs.info(self.captured_with(of)?)?.scale;
        let side = pixels(self.cursor_size() * scale);
        Some(constraints((side, side).into(), self.captured_into(of, source.user_data().get::<From>().copied())))
    }

    fn new_session(&mut self, session: Session) {
        let shows = if session.draw_cursor() { Shows::All } else { Shows::WithoutPointer };
        let Some(size) = session.current_constraints().map(|constraints| constraints.size) else { return };
        self.new_stream(&session.source(), shows, size, Owner::Session(session));
    }

    fn new_cursor_session(&mut self, session: CursorSession) {
        let Some(size) = session.current_constraints().map(|constraints| constraints.size) else { return };
        self.new_stream(&session.source(), Shows::PointerOnly, size, Owner::Pointer(session));
    }

    fn frame(&mut self, session: &SessionRef, frame: Frame) {
        let is = |stream: &Stream| matches!(&stream.owner, Owner::Session(own) if **own == *session);
        let size = session.current_constraints().map(|constraints| constraints.size).unwrap_or_default();
        if let Some(wanted) = wanted(frame, size) {
            self.want(is, wanted);
        }
    }

    fn cursor_frame(&mut self, session: &CursorSessionRef, frame: Frame) {
        let is = |stream: &Stream| matches!(&stream.owner, Owner::Pointer(own) if **own == *session);
        let size = session.current_constraints().map(|constraints| constraints.size).unwrap_or_default();
        if let Some(wanted) = wanted(frame, size) {
            self.want(is, wanted);
        }
    }

    fn frame_aborted(&mut self, frame: FrameRef) {
        self.forget_wanted(|answer| matches!(answer, Answer::Ext(Asked(own)) if *own == frame));
    }

    fn session_destroyed(&mut self, session: SessionRef) {
        self.end_streams(|stream| matches!(&stream.owner, Owner::Session(own) if **own == session));
        self.protocols.captures.ext.copies.cleanup();
    }

    fn cursor_session_destroyed(&mut self, session: CursorSessionRef) {
        self.end_streams(|stream| matches!(&stream.owner, Owner::Pointer(own) if **own == session));
        self.protocols.captures.ext.copies.cleanup();
    }
}
