//! Pictures of a display or of one window, for the shell, the portal and the programs that the user has allowed. The two
//! protocols are in [`ext`] and [`wlr`], and what both need is here.
//!
//! What is captured is drawn once more from the scene, into a picture that belongs to the stream, and from there copied
//! into the client's buffer. So the pointer can be left out, a window needs to be on no screen, and one that nothing
//! changed on costs nothing. It happens after the frame of the display it belongs to and never holds that up.

mod ext;
mod shortcut;
mod wlr;

use std::{borrow::Cow, cell::Cell, os::fd::OwnedFd, rc::Rc};

use dwerg_anim::Time;
use dwerg_layout::{OutputId, Point, Rect, WindowId};
use dwerg_render::{Counters, DeviceId, Offscreen, Reading};
use dwerg_scene::{Audience, Color, Corners, Frame, NodeId, Paint, Quad, Replacement};
use rustix::fs::Dev;
use smithay::{
    backend::{
        allocator::{Buffer as _, Fourcc, Modifier, dmabuf::Dmabuf},
        renderer::sync::SyncPoint,
    },
    reexports::{
        calloop::{Interest, LoopHandle, Mode, PostAction, generic::Generic},
        wayland_protocols_wlr::screencopy::v1::server::zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
        wayland_server::{
            DisplayHandle, Resource,
            backend::ClientId,
            protocol::{wl_buffer::WlBuffer, wl_shm::Format, wl_surface::WlSurface},
        },
    },
    utils::{Buffer as Pixels, Rectangle, Size, Transform},
    wayland::{
        dmabuf::get_dmabuf,
        shm::{shm_format_to_fourcc, with_buffer_contents, with_buffer_contents_mut},
    },
};

use super::share::From;
use crate::{State, access::Access, backend::Gpu, seat::Below, state::ClientState, surface::mapped::can_reach};

/// How many streams there can be. Each has a picture of its own.
const MOST: usize = 64;

/// How many pictures a client can wait for at once. Each is a copy of its own, and all of them are begun in one turn.
const MOST_WANTED: usize = 16;

/// The orders of colours that a buffer in shared memory can have.
const ORDERS: [Format; 2] = [Format::Xrgb8888, Format::Argb8888];

pub(super) struct Captures {
    ext: ext::Globals,
    frozen: Option<shortcut::Snapshot>,
    /// Until when the picker of a shortcut is waited for.
    picker: Option<Time>,
    streams: Vec<Stream>,
    /// Counts down, since the renderer keeps what it drew for a stream apart by the number of an output.
    next: u32,
    /// The number of the last copy.
    copies: u64,
    /// Copies that a test keeps from being done.
    #[cfg(feature = "test-control")]
    held: Option<Vec<Begun>>,
}

impl Captures {
    pub fn new(display: &DisplayHandle, access: &Access) -> Self {
        wlr::offer(display, access);
        Self {
            ext: ext::Globals::new(display, access),
            frozen: None,
            picker: None,
            streams: Vec::new(),
            next: u32::MAX,
            copies: 0,
            #[cfg(feature = "test-control")]
            held: None,
        }
    }
}

/// What a stream is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Of {
    Output(OutputId),
    Window(WindowId),
}

/// Video always uses privacy filtering, including captures by the shell itself.
pub(crate) struct Recording;

/// What of it is shown.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shows {
    All,
    WithoutPointer,
    PointerOnly,
}

struct Stream {
    /// What the renderer knows it by, which is no output's number.
    number: OutputId,
    of: Of,
    /// Whose share it is a part of. It ends with that.
    share: Option<From>,
    shows: Shows,
    owner: Owner,
    /// Who asked for its last picture.
    client: Option<ClientId>,
    /// How its picture is turned, and the size of that.
    transform: Transform,
    size: Size<i32, Pixels>,
    picture: Option<(DeviceId, Offscreen)>,
    changes: Changes,
    wanted: Vec<Wanted>,
    /// What the GPU is at.
    copies: Vec<Copying>,
}

/// What is different since the client was last given a picture.
#[derive(Default)]
struct Changes {
    new: Option<Rectangle<i32, Pixels>>,
    /// What copies have that the client was not given yet, by their numbers.
    sent: Vec<(u64, Rectangle<i32, Pixels>)>,
}

impl Changes {
    fn add(&mut self, part: Rectangle<i32, Pixels>) {
        self.new = Some(self.new.map_or(part, |new| new.merge(part)));
    }

    fn send(&mut self, copy: u64) {
        self.sent.extend(self.new.take().map(|new| (copy, new)));
    }

    /// The client has the picture, or never gets it and what was different in it still is.
    fn end(&mut self, copy: u64, given: bool) {
        let ended = self.sent.extract_if(.., |(sent, _)| *sent == copy).collect::<Vec<_>>();
        if !given {
            ended.into_iter().for_each(|(_, part)| self.add(part));
        }
    }
}

/// Whose stream it is. It ends with that.
enum Owner {
    Session(ext::Session),
    Pointer(ext::PointerSession),
    Manager(ZwlrScreencopyManagerV1),
}

/// A picture that a client waits for.
struct Wanted {
    client: ClientId,
    answer: Answer,
    buffer: WlBuffer,
    /// The piece, for one that does not want the whole.
    part: Option<Rectangle<i32, Pixels>>,
    /// What the client says is old in its buffer beside what changed, or none when all of it is.
    old: Option<Rectangle<i32, Pixels>>,
    /// It wants none before something is different.
    waits: bool,
}

/// A picture on its way into a client's buffer.
struct Copying {
    /// This picture can contain private pixels. Sharing may start while the GPU reads it.
    local: bool,
    /// It is video with what plays in it. That may be hidden while the GPU reads it.
    has_song: bool,
    /// The windows that were not private when it was drawn. One of them may have become that while the GPU reads it.
    open: Rc<[WindowId]>,
    number: u64,
    client: ClientId,
    answer: Answer,
    buffer: WlBuffer,
    part: Option<Rectangle<i32, Pixels>>,
    waits: bool,
    /// What the client is told of it.
    changed: Rectangle<i32, Pixels>,
    at: Time,
}

/// What ends a copy: the GPU has come so far, and the pixels are written where they go.
struct Begun {
    stream: OutputId,
    number: u64,
    ready: SyncPoint,
    reads: Option<Reads>,
}

enum Answer {
    Ext(ext::Asked),
    Wlr(wlr::Asked),
}

/// Pixels that a GPU reads back, and the place in shared memory that they go to.
struct Reads {
    device: DeviceId,
    reading: Reading,
    to: Rectangle<i32, Pixels>,
    buffer: WlBuffer,
}

impl Answer {
    fn give(self, changed: Rectangle<i32, Pixels>, at: Time) {
        match self {
            Self::Ext(asked) => asked.give(changed, at),
            Self::Wlr(asked) => asked.give(changed, at),
        }
    }

    /// The buffer is not one for this picture.
    fn refuse(self) {
        match self {
            Self::Ext(asked) => asked.refuse(),
            Self::Wlr(asked) => asked.fail(),
        }
    }

    fn fail(self) {
        match self {
            Self::Ext(asked) => asked.fail(),
            Self::Wlr(asked) => asked.fail(),
        }
    }
}

/// Where the pixels go.
enum Place {
    Dmabuf(Dmabuf),
    /// Shared memory, with colours in this order.
    Memory(Fourcc),
}

/// What a buffer is, if it has the size of a picture and one of the formats there are.
fn kind(buffer: &WlBuffer, size: Size<i32, Pixels>) -> Option<Place> {
    if let Ok(dmabuf) = get_dmabuf(buffer) {
        return (dmabuf.size() == size).then(|| Place::Dmabuf(dmabuf.clone()));
    }
    let order = with_buffer_contents(buffer, |_, _, data| {
        let fits = (data.width, data.height) == (size.w, size.h) && data.stride >= size.w.saturating_mul(4);
        (fits && ORDERS.contains(&data.format)).then(|| shm_format_to_fourcc(data.format))
    });
    order.ok()??.map(Place::Memory)
}

/// Writes rows of pixels to a place in a buffer.
fn write(buffer: &WlBuffer, to: Rectangle<i32, Pixels>, pixels: &[u8]) -> bool {
    let written = with_buffer_contents_mut(buffer, |start, len, data| {
        let row = to.size.w as usize * 4;
        for (y, pixels) in pixels.chunks_exact(row).take(to.size.h as usize).enumerate() {
            let at = data.offset as usize + (to.loc.y as usize + y) * data.stride as usize + to.loc.x as usize * 4;
            if at + row > len {
                return false;
            }
            // SAFETY: the row is inside the pool, which was just looked at, and nothing of ours is in there. That the client
            // can write to it at the same time costs only its own picture.
            unsafe { start.add(at).copy_from_nonoverlapping(pixels.as_ptr(), row) };
        }
        true
    });
    written.unwrap_or(false)
}

/// Where a part of what a display shows is on its panel. The size is that of the display as it is turned.
fn on_panel(transform: Transform, part: Rectangle<i32, Pixels>, size: Size<i32, Pixels>) -> Rectangle<i32, Pixels> {
    transform.invert().transform_rect_in(part, &size)
}

fn pixels(size: f64) -> i32 {
    size.round().max(1.) as i32
}

impl State {
    /// Nothing of the session is given to anybody while it is locked. Copies that are under way fail. Who asks waits for the
    /// end of the lock: a recorder that is refused asks again at once, or ends. A program that the user has named for it is
    /// given what a display shows of the lock. For the lock, when it begins and when it ends.
    pub(crate) fn lock_captures(&mut self) {
        if self.is_locked() {
            self.protocols.captures.frozen = None;
            for stream in &mut self.protocols.captures.streams {
                stream.owner.point(None);
                stream.fail_copies();
            }
        }
        self.lock_sight_changed();
        self.redraw_all();
    }

    /// Whether who follows this may have a picture of it now. Of a locked session there is none before every display shows
    /// the lock.
    fn is_given(&self, stream: &Stream) -> bool {
        let is_lit = || matches!(stream.of, Of::Output(output) if !self.is_off(output));
        !self.is_locked() || self.shows_lock() && is_lit() && self.is_of_lock(stream)
    }

    /// Whether this goes on while the session is locked. That is a whole display alone, and never a share: those are for other
    /// apps.
    fn is_of_lock(&self, stream: &Stream) -> bool {
        let is_whole = matches!((&stream.owner, stream.of), (Owner::Session(_), Of::Output(_)));
        is_whole && stream.share.is_none() && stream.client.as_ref().is_some_and(|client| self.sees_lock(client))
    }

    fn sees_lock(&self, client: &ClientId) -> bool {
        let data = self.display.backend_handle().get_client_data(client.clone()).ok();
        let kind = data.as_ref().and_then(|data| data.downcast_ref::<ClientState>()).map(|data| &data.kind);
        kind.is_some_and(|kind| self.access.sees_lock(kind))
    }

    /// Whether somebody follows the lock, which it says then.
    pub(crate) fn is_lock_seen(&self) -> bool {
        self.is_locked() && self.protocols.captures.streams.iter().any(|stream| self.is_of_lock(stream))
    }

    /// Those with a stream who may see the lock.
    pub(crate) fn captures_of_lock(&self) -> Vec<ClientId> {
        let clients = self.protocols.captures.streams.iter().filter_map(|stream| stream.client.clone());
        clients.filter(|client| self.sees_lock(client)).collect()
    }

    /// Ends all streams of those who may not any more, whether the session is locked or not.
    pub(crate) fn end_captures_of_lock(&mut self, mut saw: Vec<ClientId>) {
        saw.retain(|client| !self.sees_lock(client));
        self.end_streams(|stream| stream.client.as_ref().is_some_and(|client| saw.contains(client)));
        self.lock_sight_changed();
    }

    /// Has no copy be done from now on, or lets them.
    #[cfg(feature = "test-control")]
    pub(crate) fn hold_copies(&mut self, hold: bool) {
        let held = std::mem::replace(&mut self.protocols.captures.held, hold.then(Vec::new));
        for Begun { stream, number, reads, .. } in held.into_iter().flatten() {
            self.copied(stream, number, reads);
        }
    }

    /// The size of what is captured, or none when it is not there.
    fn captured_size(&self, of: Of) -> Option<Size<i32, Pixels>> {
        match of {
            Of::Output(output) => self.outputs.info(output).map(|info| info.size.into()),
            Of::Window(window) => {
                let part = self.window_geometry(window)?;
                let scale = self.outputs.info(self.window_output(window)?)?.scale;
                Some((pixels(part.width * scale), pixels(part.height * scale)).into())
            }
        }
    }

    /// How a stream's picture is turned. Clients of `wlr-screencopy` are not told that, and take it for the panel's own
    /// pixels.
    fn stream_transform(&self, stream: &Stream) -> Transform {
        match (&stream.owner, stream.of) {
            (Owner::Manager(_), Of::Output(output)) => self.outputs.info(output).map(|info| info.transform),
            _ => None,
        }
        .unwrap_or_default()
    }

    /// The display that a stream is drawn after.
    fn captured_with(&self, of: Of) -> Option<OutputId> {
        match of {
            Of::Output(output) => Some(output),
            Of::Window(window) => self.window_output(window),
        }
    }

    /// The formats and layouts of a dmabuf that something can be copied into, and the GPU to make it on.
    fn captured_into(&mut self, of: Of, share: Option<From>) -> Option<Dmabufs> {
        if self.must_be_read(share) {
            return None;
        }
        let output = self.captured_with(of)?;
        let device = self.outputs.info(output)?.device;
        // A client can hand over only what it may show with as well, or it is ended for a kind of pixels nobody named.
        let Gpu { node, formats: read, .. } = self.backend.gpus().into_iter().find(|gpu| gpu.device == device)?;
        let drawn = self.backend.renderer(device)?.gles().egl_context().dmabuf_render_formats().clone();
        let layouts = |code: Fourcc| {
            let both = drawn.iter().filter(|format| format.code == code && read.contains(format));
            (code, offered(both.map(|format| format.modifier)))
        };
        let formats = [Fourcc::Xrgb8888, Fourcc::Argb8888].map(layouts);
        Some((node, formats.into_iter().filter(|(_, modifiers)| !modifiers.is_empty()).collect()))
    }

    /// Whether a picture goes through shared memory only. What the GPU writes is with the client before anybody knows, and of
    /// a share that gives one picture there must be no second.
    fn must_be_read(&self, share: Option<From>) -> bool {
        share.is_some_and(|share| self.gives_one(share))
    }

    /// Whether there is room for another one.
    fn has_room(&self) -> bool {
        self.protocols.captures.streams.len() < MOST
    }

    fn add_stream(&mut self, of: Of, shows: Shows, size: Size<i32, Pixels>, owner: Owner, share: Option<From>) {
        let captures = &mut self.protocols.captures;
        let Some(number) = OutputId::new(captures.next) else { return };
        captures.next -= 1;
        let changes = Changes { new: Some(Rectangle::from_size(size)), ..Changes::default() };
        let (wanted, copies) = (Vec::new(), Vec::new());
        let (transform, picture) = (Transform::Normal, None);
        captures.streams.push(Stream {
            number,
            of,
            share,
            shows,
            owner,
            client: None,
            transform,
            size,
            picture,
            changes,
            wanted,
            copies,
        });
        // A pointer has a place to tell before anybody asks for its picture.
        if let Some(output) = self.captured_with(of) {
            self.redraw(output);
        }
    }

    /// Notes that a client wants a picture. Its display is drawn again: something may have changed since the last one.
    fn want(&mut self, is: impl Fn(&Stream) -> bool, wanted: Wanted) {
        let captures = &mut self.protocols.captures;
        let waits = captures.streams.iter().map(|stream| stream.waits(&wanted.client)).sum::<usize>();
        let has_room = waits < MOST_WANTED;
        let Some(stream) = captures.streams.iter_mut().find(|stream| has_room && is(stream)) else {
            return wanted.answer.fail();
        };
        stream.client = Some(wanted.client.clone());
        stream.wanted.push(wanted);
        let (of, number) = (stream.of, stream.number);
        self.lock_sight_changed();
        let is_given = self.protocols.captures.streams.iter().any(|own| own.number == number && self.is_given(own));
        if is_given && let Some(output) = self.captured_with(of) {
            self.redraw(output);
        }
    }

    /// A client does not want a picture any more.
    fn forget_wanted(&mut self, which: impl Fn(&Answer) -> bool) {
        for stream in &mut self.protocols.captures.streams {
            stream.wanted.retain(|wanted| !which(&wanted.answer));
            for copy in stream.copies.extract_if(.., |copy| which(&copy.answer)) {
                stream.changes.end(copy.number, false);
            }
        }
    }

    /// Ends the streams of something that is gone.
    pub(crate) fn end_captures(&mut self, of: Of) {
        self.protocols.captures.frozen.take_if(|shot| Of::Output(shot.output) == of);
        self.end_streams(|stream| stream.of == of);
        self.share_lost(of);
    }

    /// Ends the streams of a share.
    pub(super) fn end_shared(&mut self, share: From) {
        self.end_streams(|stream| stream.share == Some(share));
    }

    fn end_streams(&mut self, ends: impl Fn(&Stream) -> bool) {
        let ended: Vec<_> = self.protocols.captures.streams.extract_if(.., |stream| ends(stream)).collect();
        if !ended.is_empty() {
            self.lock_sight_changed();
        }
        for mut stream in ended {
            stream.fail_all();
            for device in self.backend.devices() {
                if let Some(renderer) = self.backend.renderer(device) {
                    renderer.forget_output(stream.number);
                }
            }
        }
    }

    /// Whether somebody follows a window, which then goes on drawing when no screen shows it.
    pub(crate) fn is_captured(&self, root: &WlSurface) -> bool {
        let captures = &self.protocols.captures;
        !captures.streams.is_empty()
            && self.xdg.window(root).is_some_and(|id| captures.streams.iter().any(|stream| stream.of == Of::Window(id)))
    }

    /// Whether somebody waits for a picture of an output or of a window on it, and may have it.
    pub(crate) fn wants_capture(&self, output: OutputId) -> bool {
        let captures = &self.protocols.captures;
        let waits = |stream: &Stream| !stream.wanted.is_empty() && self.captured_with(stream.of) == Some(output);
        captures.streams.iter().any(|stream| waits(stream) && self.is_given(stream))
    }

    /// There is no picture of an output that is off.
    pub(crate) fn fail_captures(&mut self, output: OutputId) {
        if !self.is_locked() {
            let streams = self.protocols.captures.streams.iter_mut();
            streams.filter(|stream| stream.of == Of::Output(output)).for_each(Stream::fail_all);
        }
    }

    /// Draws what is asked for of an output and of the windows on it, after a frame of that output, and says what that
    /// cost. `of_lock` is whether the frame has nothing in it but the lock.
    pub(crate) fn capture(&mut self, output: OutputId, frame: &Frame, of_lock: bool) -> Counters {
        let locked = self.is_locked();
        if locked && !of_lock || self.protocols.captures.streams.is_empty() {
            return Counters::default();
        }
        let before = self.drawn_for(output);
        let mut begun = Vec::new();
        let mut streams = std::mem::take(&mut self.protocols.captures.streams);
        let mut shared = [None, None];
        let windows = self.desktop.layout().all_windows().map(|window| window.id);
        let open: Rc<[_]> = windows.filter(|window| !self.private_window(*window)).collect();
        for stream in &mut streams {
            if self.captured_with(stream.of) != Some(output) || locked && !self.is_given(stream) {
                continue;
            }
            // Print uses the shell's own ext session. A portal source is always for others.
            let prints = stream.share.is_none()
                && matches!(&stream.owner, Owner::Session(session) if session.source().user_data().get::<Recording>().is_none())
                && stream.wanted.first().is_some_and(|ask| self.is_shell(&ask.client));
            let local = prints && self.can_print_locally();
            if self.copy_snapshot(stream, local, &mut begun) {
                continue;
            }
            let mut has_song = false;
            // What others see is sampled from the whole scene, which still has the windows under the lock.
            let picture = if !locked
                && !local
                && stream.of == Of::Output(output)
                && stream.shows != Shows::PointerOnly
                && !stream.wanted.is_empty()
            {
                // A client of wlr-screencopy does not say whether it makes one picture or a film.
                let is_still = prints || stream.share.is_some_and(|share| self.gives_one(share));
                has_song = !is_still && !self.settings.privacy.hide_now_playing;
                let picture = shared[usize::from(is_still)].get_or_insert_with(|| self.shared_frame(frame, is_still));
                let Some(other) = picture.as_deref() else {
                    stream.fail_all();
                    continue;
                };
                other
            } else {
                frame
            };
            self.draw_stream(stream, picture, (local, has_song), &open, &mut begun);
        }
        self.protocols.captures.streams = streams;
        #[cfg(feature = "test-control")]
        if let Some(held) = &mut self.protocols.captures.held {
            held.append(&mut begun);
        }
        for Begun { stream, number, ready, reads } in begun {
            when_reached(&self.handle.clone(), self, &ready, move |state| state.copied(stream, number, reads));
        }
        self.end_streams(Stream::is_over);
        self.drawn_for(output) - before
    }

    /// Sample at the display's exact time, once for stills and once for video even if several clients ask for this frame.
    fn shared_frame<'a>(&self, frame: &'a Frame, is_still: bool) -> Option<Cow<'a, Frame>> {
        // The login frame contains only the wallpaper, even when apps are already mapped.
        if self.ready.at_login() {
            return Some(Cow::Borrowed(frame));
        }
        let mut changes = self.replacements();
        let mut button = Vec::new();
        if !is_still && self.settings.privacy.hide_now_playing {
            changes.extend(self.now_playing_nodes().map(|node| (node, Replacement::Omit)));
            button = self.now_playing_button(frame.output);
        }
        if changes.is_empty() && button.is_empty() {
            return Some(Cow::Borrowed(frame));
        }
        let mut other = self.scene.sample_for(frame.output, frame.time, Audience::Others(&changes))?;
        other.cursor = frame.cursor;
        for quad in &mut other.quads {
            if let Some((_, [from, to])) = button.iter().find(|(node, _)| *node == quad.node) {
                let Rect { x, width, .. } = quad.rect;
                let ends = [(x, width * from), (x + width * to, width * (1. - to))];
                let parts = ends.into_iter().filter(|(_, wide)| *wide > 0.);
                quad.region = Some(parts.map(|(x, width)| Rect { x, width, ..quad.rect }).collect());
            }
        }
        Some(Cow::Owned(other))
    }

    /// What everything cost so far that was drawn with the GPU of an output.
    fn drawn_for(&mut self, output: OutputId) -> Counters {
        let device = self.outputs.info(output).map(|info| info.device);
        let renderer = device.and_then(|device| self.backend.renderer(device));
        renderer.map(|renderer| renderer.counters()).unwrap_or_default()
    }

    /// Keeps the clients' buffers in a picture until the GPU has read them. The display can be done with them before.
    pub(crate) fn keep_read(&mut self, device: DeviceId, picture: &Frame) {
        let Some(renderer) = self.backend.renderer(device) else { return };
        let buffers = picture.quads.iter().filter_map(|quad| match quad.paint {
            Paint::Picture { id, .. } => renderer.picture(id)?.buffer.clone(),
            _ => None,
        });
        let buffers: Vec<_> = buffers.filter(|buffer| get_dmabuf(buffer).is_ok()).collect();
        if !buffers.is_empty() {
            match renderer.done() {
                Ok(done) => keep(&self.handle.clone(), self, &done, buffers),
                Err(error) => complain(&error),
            }
        }
    }

    /// Draws a stream and begins its copies, which are marked as [`Copying::local`] and [`Copying::has_song`] say.
    /// The windows are those of [`Copying::open`].
    fn draw_stream(
        &mut self,
        stream: &mut Stream,
        frame: &Frame,
        (local, has_song): (bool, bool),
        open: &Rc<[WindowId]>,
        begun: &mut Vec<Begun>,
    ) {
        let Some(mut picture) = self.stream_frame(stream, frame, local) else { return };
        picture.output = stream.number;
        let upright = Size::from(picture.size);
        let transform = self.stream_transform(stream);
        let size = transform.transform_size(upright);
        let whole = Rectangle::from_size(size);
        if (stream.transform, stream.size) != (transform, size) {
            (stream.transform, stream.size, stream.picture) = (transform, size, None);
            let into = self.captured_into(stream.of, stream.share);
            stream.owner.resize(size, into);
        }
        if stream.wanted.is_empty() {
            return;
        }
        let device = self.captured_with(stream.of).and_then(|output| self.outputs.info(output)).map(|info| info.device);
        let Some(device) = device else { return };
        self.bring_for_reading(device, &picture);
        let Some(renderer) = self.backend.renderer(device) else { return };
        if stream.picture.as_ref().is_none_or(|(on, _)| *on != device) {
            let new = renderer.offscreen_turned(picture.size, transform);
            stream.picture = new.map(|new| (device, new)).inspect_err(complain).ok();
            stream.changes.add(whole);
        }
        let drawn = stream.picture.as_mut().and_then(|(_, target)| {
            let drawn = renderer.draw(&picture, target).inspect_err(complain).ok()?;
            Some((drawn, target))
        });
        let Some((drawn, target)) = drawn else {
            stream.picture = None;
            return stream.fail_all();
        };
        let new = drawn
            .damage
            .iter()
            .map(|part| Rectangle::new((part.loc.x, part.loc.y).into(), (part.size.w, part.size.h).into()));
        new.for_each(|part| stream.changes.add(on_panel(transform, part, upright)));
        let changed = stream.changes.new;
        let due = |wanted: &mut Wanted| {
            !wanted.waits || changed.is_some_and(|changed| changed.overlaps(wanted.part.unwrap_or(whole)))
        };
        for wanted in stream.wanted.extract_if(.., due).collect::<Vec<_>>() {
            if self.must_be_read(stream.share) && get_dmabuf(&wanted.buffer).is_ok() {
                wanted.answer.refuse();
                continue;
            }
            let waits = wanted.waits;
            let Some((mut copy, ready, reads)) = self.copy(device, target, whole, changed, wanted, picture.time) else {
                continue;
            };
            (copy.local, copy.has_song) = (local, has_song);
            if !local {
                copy.open = open.clone();
            }
            if waits {
                stream.changes.send(copy.number);
            }
            begun.push(Begun { stream: stream.number, number: copy.number, ready, reads });
            stream.copies.push(copy);
        }
        self.keep_read(device, &picture);
    }

    /// Begins to copy what a client wants into its buffer, when it is one for that.
    fn copy(
        &mut self,
        device: DeviceId,
        from: &mut Offscreen,
        whole: Rectangle<i32, Pixels>,
        changed: Option<Rectangle<i32, Pixels>>,
        Wanted { client, answer, buffer, part: asked, old, waits }: Wanted,
        at: Time,
    ) -> Option<(Copying, SyncPoint, Option<Reads>)> {
        let part = asked.unwrap_or(whole);
        let Some(kind) = kind(&buffer, part.size).filter(|_| whole.contains_rect(part)) else {
            answer.refuse();
            return None;
        };
        let changed = changed.filter(|_| waits).and_then(|changed| changed.intersection(part)).unwrap_or(part);
        let piece = old.and_then(|old| old.merge(changed).intersection(part)).unwrap_or(part);
        let to = Rectangle::new(piece.loc - part.loc, piece.size);
        let changed = Rectangle::new(changed.loc - part.loc, changed.size);
        let Some(renderer) = self.backend.renderer(device) else {
            answer.fail();
            return None;
        };
        let begun = match kind {
            Place::Dmabuf(dmabuf) if !can_reach(renderer.gles(), &dmabuf) => {
                answer.fail();
                return None;
            }
            Place::Dmabuf(mut dmabuf) => {
                renderer.copy_into(from, piece, &mut dmabuf, (to.loc.x, to.loc.y).into()).map(|ready| (ready, None))
            }
            Place::Memory(order) => renderer
                .begin_read(from, piece, order)
                .map(|reading| (reading.ready.clone(), Some(Reads { device, reading, to, buffer: buffer.clone() }))),
        };
        match begun {
            Ok((ready, reads)) => {
                let captures = &mut self.protocols.captures;
                captures.copies += 1;
                let copy = Copying {
                    local: false,
                    has_song: false,
                    open: Rc::default(),
                    number: captures.copies,
                    client,
                    answer,
                    buffer,
                    part: asked,
                    waits,
                    changed,
                    at,
                };
                Some((copy, ready, reads))
            }
            Err(error) => {
                complain(&error);
                answer.fail();
                None
            }
        }
    }

    fn can_print_locally(&self) -> bool {
        !self.casting() && self.outputs.lit_mirrors().next().is_none()
    }

    /// The GPU has done a copy. The client may have thrown its frame away meanwhile.
    fn copied(&mut self, stream: OutputId, number: u64, reads: Option<Reads>) {
        let Some(i) = self.protocols.captures.streams.iter().position(|other| other.number == stream) else { return };
        let copies = &mut self.protocols.captures.streams[i].copies;
        let Some(at) = copies.iter().position(|copy| copy.number == number) else { return };
        let copy = copies.swap_remove(at);
        let Stream { of, share, .. } = self.protocols.captures.streams[i];
        // Who films would stop at a failure, so the same ask is drawn again. All of the buffer is old: the GPU may have
        // written into it what is hidden now.
        let has_hidden = copy.has_song && self.settings.privacy.hide_now_playing
            || copy.open.iter().any(|window| self.private_window(*window));
        if has_hidden {
            let Copying { client, answer, buffer, part, waits, .. } = copy;
            let stream = &mut self.protocols.captures.streams[i];
            stream.changes.end(number, false);
            stream.wanted.push(Wanted { client, answer, buffer, part, old: None, waits });
            if let Some(output) = self.captured_with(of) {
                self.redraw(output);
            }
            return;
        }
        let given = (!copy.local || self.can_print_locally())
            && share.is_none_or(|share| self.may_give(share, of))
            && reads.is_none_or(|reads| self.finish(&reads));
        self.protocols.captures.streams[i].changes.end(number, given);
        if given {
            copy.answer.give(copy.changed, copy.at);
        } else {
            copy.answer.fail();
        }
        if let Some(share) = share.filter(|share| given && self.gives_one(*share)) {
            self.given(share, of);
            self.end_streams(|stream| stream.share == Some(share) && stream.of == of);
        }
        self.end_streams(Stream::is_over);
    }

    /// Hands the pixels that were read back to the client.
    fn finish(&mut self, Reads { device, reading, to, buffer }: &Reads) -> bool {
        let Some(renderer) = self.backend.renderer(*device) else { return false };
        renderer.pixels(reading).inspect_err(complain).is_ok_and(|pixels| write(buffer, *to, pixels))
    }

    /// What a stream shows at the time of a frame of its display, or none when that is nothing. Tells where the pointer is
    /// in it.
    fn stream_frame(&self, stream: &Stream, frame: &Frame, local: bool) -> Option<Frame> {
        let pointer = self.pointer_picture(frame).filter(|_| local || !self.private_pointer());
        let at = pointer.as_ref().and_then(|_| self.pointer_in(stream.of));
        let mut picture = match stream.of {
            _ if stream.shows == Shows::PointerOnly => {
                stream.owner.point(at.zip(pointer.as_ref().map(|pointer| pointer.hotspot)));
                let Pointer { quads, size, .. } = pointer.filter(|_| at.is_some())?;
                return Some(Frame {
                    quads,
                    size,
                    background: Color::default(),
                    groups: Vec::new(),
                    fullscreen: None,
                    ..frame.clone()
                });
            }
            Of::Output(_) if stream.shows == Shows::All => return Some(frame.clone()),
            Of::Output(_) => {
                let nodes = frame.cursor.map(|root| self.family(root)).unwrap_or_default();
                let mut picture = Frame { fullscreen: None, ..frame.clone() };
                picture.quads.retain(|quad| !nodes.contains(&quad.node));
                return Some(picture);
            }
            Of::Window(window) if !local && self.private_window(window) => {
                let size = self.captured_size(stream.of)?;
                return Some(Frame {
                    size: (size.w, size.h),
                    background: self.private_cover(),
                    quads: Vec::new(),
                    groups: Vec::new(),
                    fullscreen: None,
                    cursor: None,
                    ..*frame
                });
            }
            Of::Window(window) => self.window_frame(window, frame)?,
        };
        if stream.shows == Shows::All
            && let Some((Pointer { quads, hotspot, .. }, at)) = pointer.zip(at)
        {
            let by = Point::new((at.x - hotspot.x).round(), (at.y - hotspot.y).round());
            let before = std::mem::take(&mut picture.quads);
            picture.quads = quads.into_iter().map(|quad| moved(quad, by)).chain(before).collect();
        }
        Some(picture)
    }

    /// A window by itself, with its menus as far as they are over it, whatever is in front of it or wherever it is.
    fn window_frame(&self, window: WindowId, frame: &Frame) -> Option<Frame> {
        let root = self.xdg.surface(window)?;
        let size = self.captured_size(Of::Window(window))?;
        let scale = self.outputs.info(self.window_output(window)?)?.scale;
        let corner = self.captured_corner(window)?;
        let (size, background) = ((size.w, size.h), Color::default());
        let alone =
            Frame { size, scale, background, quads: Vec::new(), groups: Vec::new(), fullscreen: None, ..*frame };
        let bar = self.bar_frame(window, alone.clone());
        let mut quads = Vec::new();
        let trees = self.surfaces.trees().map(|(tree, _)| tree);
        for tree in trees.filter(|tree| !self.is_cursor(tree) && self.xdg.base(tree) == *root) {
            let Some(origin) = self.tree_origin(tree) else { continue };
            for laid in self.surfaces.laid(tree).0 {
                let edge = |at: f64| (at * scale).round();
                let (x, y) = (origin.x - corner.x + laid.rect.x, origin.y - corner.y + laid.rect.y);
                let (left, top) = (edge(x), edge(y));
                let (right, bottom) = (edge(x + laid.rect.width), edge(y + laid.rect.height));
                quads.push(Quad {
                    node: laid.node,
                    part: 0,
                    group: None,
                    rect: Rect::new(left, top, right - left, bottom - top),
                    zoom: 1.,
                    radius: Corners::default(),
                    fade: (0., 0.),
                    opacity: 1.,
                    shade: 0.,
                    clips: Vec::new(),
                    region: None,
                    paint: Paint::Picture { id: laid.content, source: laid.source },
                });
            }
            // Over what the app draws and under its menus.
            if tree == root {
                quads.extend(bar.iter().flat_map(|bar| bar.quads.iter().rev().cloned()));
            }
        }
        quads.reverse();
        Some(Frame { quads, groups: bar.map(|bar| bar.groups).unwrap_or_default(), ..alone })
    }

    /// The upper left corner of a window with its title bar, on the desktop at rest.
    fn captured_corner(&self, window: WindowId) -> Option<Point> {
        let own = self.geometry_corner(self.xdg.surface(window)?)?;
        Some(Point::new(own.x, own.y - self.bar_height(window)))
    }

    /// Where the pointer is in what is captured, in its pixels, or none while it is somewhere else.
    fn pointer_in(&self, of: Of) -> Option<Point> {
        let at = self.pointer();
        let scaled = |x: f64, y: f64, scale: f64| Point::new(x * scale, y * scale);
        match of {
            Of::Output(output) => {
                let rect = self.outputs.rect(output).filter(|rect| rect.contains(at))?;
                Some(scaled(at.x - rect.x, at.y - rect.y, self.outputs.info(output)?.scale))
            }
            Of::Window(window) => {
                let root = self.xdg.surface(window)?;
                let corner = self.captured_corner(window)?;
                let scale = self.outputs.info(self.window_output(window)?)?.scale;
                let (surface, point) = match self.found_at(at)? {
                    Below::Bar(id, _) if id == window => return Some(scaled(at.x - corner.x, at.y - corner.y, scale)),
                    Below::Surface(surface, point) => (surface, point),
                    _ => return None,
                };
                let (tree, point) = self.surfaces.in_root(&surface, point)?;
                if self.xdg.base(&tree) != *root {
                    return None;
                }
                let origin = self.tree_origin(&tree)?;
                Some(scaled(origin.x + point.x - corner.x, origin.y + point.y - corner.y, scale))
            }
        }
    }

    /// Where a tree of surfaces is on the desktop at rest: the point that its surfaces are placed from.
    fn tree_origin(&self, root: &WlSurface) -> Option<Point> {
        let corner = self.surface_corner(root)?;
        let (laid, own) = self.surfaces.laid(root);
        let own = laid.get(own?)?.rect;
        Some(Point::new(corner.x - own.x, corner.y - own.y))
    }

    /// The pointer of a frame by itself, with its corner at zero.
    fn pointer_picture(&self, frame: &Frame) -> Option<Pointer> {
        let root = frame.cursor?;
        let own = frame.quads.iter().find(|quad| quad.node == root)?.rect;
        let (at, origin) = (self.pointer(), self.outputs.rect(frame.output)?);
        let hotspot = Point::new((at.x - origin.x) * frame.scale - own.x, (at.y - origin.y) * frame.scale - own.y);
        let (nodes, by) = (self.family(root), Point::new(-own.x, -own.y));
        let quads = frame.quads.iter().filter(|quad| nodes.contains(&quad.node));
        let quads = quads.map(|quad| moved(Quad { clips: Vec::new(), ..quad.clone() }, by)).collect();
        Some(Pointer { quads, size: (pixels(own.width), pixels(own.height)), hotspot })
    }

    /// A node and all below it.
    fn family(&self, root: NodeId) -> Vec<NodeId> {
        let mut all = vec![root];
        let mut next = 0;
        while let Some(node) = all.get(next) {
            all.extend_from_slice(self.scene.children(*node));
            next += 1;
        }
        all
    }
}

/// Goes on when the GPU has come so far, without waiting for it. At once on one that cannot tell.
pub(crate) fn when_reached<D>(
    handle: &LoopHandle<'static, D>,
    state: &mut D,
    point: &SyncPoint,
    action: impl FnOnce(&mut D) + 'static,
) {
    let fd = if point.is_reached() { None } else { point.export() };
    let Some(fd) = fd else { return action(state) };
    let action = Rc::new(Cell::new(Some(action)));
    let later = action.clone();
    let source = Generic::<OwnedFd>::new(fd, Interest::READ, Mode::Level);
    let added = handle.insert_source(source, move |_, _, state| {
        if let Some(action) = later.take() {
            action(state);
        }
        Ok(PostAction::Remove)
    });
    if let Err(error) = added {
        tracing::warn!(%error, "it is not known when the GPU is done, so it is taken to be");
        if let Some(action) = action.take() {
            action(state);
        }
    }
}

/// Holds on to something until the GPU has come so far.
fn keep<D>(handle: &LoopHandle<'static, D>, state: &mut D, until: &SyncPoint, what: impl Sized + 'static) {
    when_reached(handle, state, until, move |_| drop(what));
}

/// What the pointer looks like in a frame.
struct Pointer {
    quads: Vec<Quad>,
    size: (i32, i32),
    hotspot: Point,
}

fn moved(mut quad: Quad, by: Point) -> Quad {
    (quad.rect.x, quad.rect.y) = (quad.rect.x + by.x, quad.rect.y + by.y);
    quad
}

fn complain(error: &dwerg_render::Error) {
    tracing::warn!(%error, "a picture that a program wants was not made");
}

impl Stream {
    /// Nobody waits for more of it. Its frames can outlast the object that a client made them with.
    fn is_over(&self) -> bool {
        let gone = matches!(&self.owner, Owner::Manager(manager) if !manager.is_alive());
        gone && self.wanted.is_empty() && self.copies.is_empty()
    }

    /// How many pictures a client waits for.
    fn waits(&self, client: &ClientId) -> usize {
        let wanted = self.wanted.iter().map(|wanted| &wanted.client);
        wanted.chain(self.copies.iter().map(|copy| &copy.client)).filter(|of| *of == client).count()
    }

    /// Whoever waits for a picture gets none.
    fn fail_all(&mut self) {
        self.wanted.drain(..).for_each(|wanted| wanted.answer.fail());
        self.fail_copies();
    }

    fn fail_copies(&mut self) {
        for copy in self.copies.drain(..) {
            self.changes.end(copy.number, false);
            copy.answer.fail();
        }
    }
}

/// The GPU that such a buffer has to be on, and its formats with the layouts of each.
type Dmabufs = (Dev, Vec<(Fourcc, Vec<Modifier>)>);

impl Owner {
    /// Tells of another size. One that takes a picture at a time hears it with the next one.
    fn resize(&self, size: Size<i32, Pixels>, into: Option<Dmabufs>) {
        match self {
            Self::Session(session) => session.update_constraints(ext::constraints(size, into)),
            Self::Pointer(session) => session.update_constraints(ext::constraints(size, into)),
            Self::Manager(_) => {}
        }
    }

    /// Tells where the pointer is and where in its picture that is, or that it left.
    fn point(&self, at: Option<(Point, Point)>) {
        let Self::Pointer(session) = self else { return };
        let pixel = |at: Point| (at.x.round() as i32, at.y.round() as i32);
        if let Some((_, hotspot)) = at {
            session.set_cursor_hotspot(pixel(hotspot));
        }
        session.set_cursor_pos(at.map(|(at, _)| pixel(at).into()));
    }
}

/// The layouts that a client is told of. One without a name is another on every GPU: a client on another one could agree on
/// nothing else, and what it makes then cannot be drawn into. So that is only there where no layout has a name.
fn offered(all: impl Iterator<Item = Modifier>) -> Vec<Modifier> {
    let (unnamed, named): (Vec<_>, Vec<_>) = all.partition(|layout| *layout == Modifier::Invalid);
    if named.is_empty() { unnamed } else { named }
}

#[cfg(test)]
mod tests {
    use std::{os::fd::AsFd, sync::Arc};

    use rustix::event::{EventfdFlags, eventfd};
    use smithay::{
        backend::renderer::sync::{Fence, Interrupted},
        reexports::calloop::EventLoop,
    };

    use super::*;

    #[test]
    fn a_layout_without_a_name_is_offered_only_alone() {
        let named = [Modifier::Linear, Modifier::I915_y_tiled];
        assert_eq!(offered([Modifier::Invalid].into_iter().chain(named)), named);
        assert_eq!(offered([Modifier::Invalid].into_iter()), [Modifier::Invalid]);
    }

    fn part(x: i32) -> Rectangle<i32, Pixels> {
        Rectangle::new((x, 0).into(), (10, 10).into())
    }

    #[test]
    fn what_changed_is_new_again_when_its_picture_was_not_given() {
        let mut changes = Changes::default();
        changes.add(part(0));
        changes.send(1);
        assert_eq!(changes.new, None);
        changes.add(part(40));
        changes.end(1, false);
        assert_eq!(changes.new, Some(part(0).merge(part(40))));
        changes.send(2);
        changes.end(2, true);
        changes.end(2, false);
        assert_eq!(changes.new, None);
    }

    /// A GPU that is done when the test says so.
    #[derive(Debug)]
    struct Pretended(OwnedFd);

    impl Fence for Pretended {
        fn is_signaled(&self) -> bool {
            false
        }

        fn wait(&self) -> Result<(), Interrupted> {
            panic!("the compositor waits for a GPU")
        }

        fn is_exportable(&self) -> bool {
            true
        }

        fn export(&self) -> Option<OwnedFd> {
            self.0.try_clone().ok()
        }
    }

    #[test]
    fn a_buffer_is_held_until_the_gpu_has_read_it() {
        let mut events = EventLoop::<()>::try_new().unwrap();
        let done = eventfd(0, EventfdFlags::CLOEXEC).unwrap();
        let point = SyncPoint::from(Pretended(done.as_fd().try_clone_to_owned().unwrap()));
        let buffer = Arc::new(());
        keep(&events.handle(), &mut (), &point, buffer.clone());
        let mut turn = || events.dispatch(Some(std::time::Duration::ZERO), &mut ()).unwrap();
        turn();
        assert_eq!(Arc::strong_count(&buffer), 2);
        rustix::io::write(&done, &1u64.to_ne_bytes()).unwrap();
        turn();
        turn();
        assert_eq!(Arc::strong_count(&buffer), 1);
    }
}
