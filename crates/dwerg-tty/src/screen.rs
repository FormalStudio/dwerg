//! One display that is lit, or about to be: its frames, when they are begun and when they were seen.

use std::{os::fd::OwnedFd, sync::Arc, time::Duration};

use dwerg_comp::{
    backend::{BackendError, Begins, OutputInfo, Wanted, Way},
    color::Colour,
    latch::{self, Costs, Job, Kind, Pace, Pending},
};
use dwerg_render::{Counters, Frame, Renderer, Time};
use smithay::{
    backend::{
        allocator::format::FormatSet,
        drm::{
            DrmDeviceFd,
            compositor::{FrameFlags, PrimaryPlaneElement},
        },
        renderer::{
            element::{Element as _, Id, RenderElement as _, RenderElementPresentationState, UnderlyingStorage},
            utils::{Buffer, CommitCounter},
        },
    },
    reexports::drm::control::{Mode, connector, crtc},
    utils::Transform,
};

use crate::{
    clock::FlipClock,
    ctm::Tint,
    displays::Pipe,
    monitor,
    planes::{Piece, Planes},
    repeat::Repeat,
    report,
    steps::Steps,
    sunlight::Sunlight,
    vrr::{Display, Vrr},
    work::{self, Compositor, Picture, now},
};

/// A frame that the kernel has, or that is on its way there.
#[derive(Debug)]
pub struct Flight {
    /// When it was to be seen.
    pub shown_at: Time,
    pub began: Time,
    kind: Kind,
    /// What it cost the thread.
    thread: Duration,
    /// The GPU still draws it.
    drawing: bool,
    /// When it was drawn, once it is.
    done: Time,
    /// It waits for no refresh.
    pub tears: bool,
    /// Whether the compositor waits to hear of it. It knows nothing of the one that sets the mode.
    pub asked_for: bool,
    /// Whether something of it is on an overlay plane.
    pub overlaid: bool,
    /// It was drawn for a lock that no frame was seen of.
    locks: bool,
    /// It was planned as one that can be of a video.
    plays: bool,
    /// It has a game that fills the display.
    game: bool,
}

impl Flight {
    /// Whether its picture can be shown again until the next one. A film is slow as well, and has [`Steps`] for its even times.
    fn is_repeatable(&self, varies: bool) -> bool {
        self.asked_for && self.game && !self.tears && varies
    }

    /// When it was handed over and when it was drawn, of a frame that was seen at a moment.
    pub fn made(&self, seen: Time) -> (Time, Time) {
        // The flip can be heard of before the fence.
        let done = if self.drawing { seen } else { self.done.min(seen) };
        ((self.began + self.thread).min(done), done)
    }

    /// The GPU is done with it, by what its fence says.
    fn finished(&mut self, at: Time) {
        // A driver that was done at once gives a fence that the kernel has ready, with a time from when the machine started.
        self.done = if at < self.began { self.began + self.thread } else { at };
        self.drawing = false;
    }
}

/// What came of drawing a frame.
pub struct Drawn {
    /// Whether there is something to hand over.
    pub different: bool,
    /// Whether the GPU has drawn into the display's own buffer for it.
    pub drew: bool,
    pub counters: Counters,
    /// Reached when the GPU is done with it, or `None` when it is.
    pub fence: Option<OwnedFd>,
    /// After each of these there is a newer picture for an overlay plane.
    pub later: Vec<OwnedFd>,
    pub way: Way,
    /// The window wants it to be seen at once, and not at the next refresh.
    pub tears: bool,
    /// Only the pointer is elsewhere, which waits for the window's next picture until then.
    pub held: Option<Time>,
    /// Whether something is on an overlay plane.
    pub overlaid: bool,
}

/// How long the pointer waits for the next picture of a game on a display with a variable rate, since the last one.
const HELD: Duration = Duration::from_millis(25);

/// How long a display that was just lit gives way to the others. Its frames are not cheap yet and nobody knows what they cost,
/// and one of them a refresh later is seen by nobody. Not longer, for it would come last for good on a GPU without room.
const NEW: Duration = Duration::from_millis(500);

/// How long after a frame the next one counts as the first after a rest, in refreshes.
const REST: u32 = 4;

/// How long after a frame the next one is still of the same video or motion, in refreshes. A film's are five apart at 120 Hz.
const PLAYS: u32 = 6;

/// A surface commit asks every display to redraw. An idle monitor can reserve several milliseconds on the
/// compositor thread for a picture that has not changed. Give the live scanout its turn first, for at most
/// one refresh of the idle monitor so that a real change there cannot be deferred indefinitely.
fn yields_to_scanout(kind: Kind, pace: Pace, since: Time, now: Time) -> bool {
    kind == Kind::Rested && matches!(pace, Pace::Fixed { period, .. } if now < since + period)
}

/// A display with a mode.
pub struct Screen {
    pub info: OutputInfo,
    pub connector: connector::Handle,
    pub crtc: crtc::Handle,
    pub mode: Mode,
    /// Away while another thread hands a frame over.
    pub compositor: Option<Box<Compositor>>,
    pub clock: FlipClock,
    steps: Steps,
    pub costs: Costs,
    /// The frame that was not seen yet. There is one at most: the kernel takes no second one.
    pub flight: Option<Flight>,
    /// A flip that was heard of before the compositor came back from the thread that asked for it.
    pub early: Option<(Time, u64)>,
    /// The time the last frame shows.
    pub shown_at: Time,
    /// When a picture that was different was seen last. A display with a variable rate counts from there.
    flipped_at: Time,
    /// When the picture was seen that its mode was set with.
    lit_at: Time,
    /// What the next frame is, by the last plan, and whether it can be one of a video.
    kind: Kind,
    plays: bool,
    /// Whether the frame that was drawn last has a game that fills the display.
    game: bool,
    /// The picture its mode was set with, until another one is seen.
    pub picture: Option<Picture>,
    /// What its mode is to be set with, if it comes.
    pub first: Option<work::Drawn>,
    /// The number of the last frame.
    pub number: u64,
    /// The last picture that was drawn into the display's own buffers.
    drawn: Option<CommitCounter>,
    planes: Planes,
    apple: bool,
    /// What its lowest plane takes.
    pub scanout: FormatSet,
    pub vrr: Vrr,
    pub sunlight: Sunlight,
    pub tint: Tint,
    pub repeat: Repeat,
    /// A frame was to be drawn while the kernel had a commit without one and took no other.
    pub owes: bool,
    /// This frame carries a change of colour space in a separate buffer, outside Smithay's swapchain.
    pub switching: bool,
    /// This frame leaves the overlay planes alone so that the next one can switch the rate.
    pub clears: bool,
    /// The picture of a fullscreen window that was scanned out last, and since when.
    window: Option<((Id, CommitCounter), Time)>,
    /// Whether the last frame waited for no refresh.
    pub(crate) tore: bool,
    /// The last frame, for [`Backend::capture`](dwerg_comp::backend::Backend::capture).
    pub last: Option<Frame>,
    /// Until when the pointer waits, for which there is a timer.
    pub held: Option<Time>,
    /// Whether something that is seen is on an overlay plane.
    overlaid: bool,
    /// How long the last call took that handed a frame over from another thread.
    pub call: Duration,
    /// The next frame is drawn whole and tries no plane, since the last one was not shown.
    whole: bool,
    /// The session was locked, and no frame that was drawn since was seen. The next is handed over also when it looks like
    /// the last, since only a frame that is seen says what the display shows.
    pub locks: bool,
    /// Clients' buffers on its planes, by the number of the frame. The compositor has them as well, and lets go of them on
    /// whatever thread it is. With these the last one is always let go of here, and only then is the client told.
    buffers: Vec<(u64, Vec<Buffer>)>,
    /// What it showed.
    pub did: report::Display,
}

impl Pipe for Screen {
    fn at_home(&self) -> bool {
        self.compositor.is_some()
    }

    fn overlaid(&self) -> bool {
        self.overlaid || self.flight.as_ref().is_some_and(|flight| flight.overlaid)
    }

    fn lose_frame(&mut self) -> bool {
        if let Some(compositor) = &mut self.compositor {
            let _ = compositor.frame_submitted();
            compositor.reset_buffer_ages();
        }
        self.early = None;
        self.switching = false;
        self.tint.lost();
        self.repeat.lost();
        self.owes = false;
        self.flight.take().is_some_and(|flight| flight.asked_for)
    }

    fn goes_dark(&mut self) {
        (self.early, self.picture, self.window, self.held) = (None, None, None, None);
        (self.tore, self.overlaid) = (false, false);
        self.buffers.clear();
        if let Some(compositor) = &mut self.compositor {
            compositor.reset_buffers();
        }
    }

    fn forget_first(&mut self) {
        self.first = None;
    }
}

/// Keep the cursor on its own plane when we can draw the desktop with explicit alpha.
/// If only an XRGB swapchain is available, draw the cursor into it too.
fn apple_planes(mut flags: FrameFlags, primary: smithay::backend::allocator::Fourcc, client_xrgb: bool) -> FrameFlags {
    if work::needs_alpha(primary) {
        flags.remove(FrameFlags::ALLOW_OVERLAY_PLANE_SCANOUT | FrameFlags::ALLOW_CURSOR_PLANE_SCANOUT);
        // Smithay checks ALLOW_SCANOUT before it considers the ANY modifier.
        if flags.contains(FrameFlags::ALLOW_PRIMARY_PLANE_SCANOUT_ANY) {
            flags.insert(FrameFlags::ALLOW_PRIMARY_PLANE_SCANOUT);
        }
    } else if client_xrgb {
        flags.remove(FrameFlags::ALLOW_PRIMARY_PLANE_SCANOUT_ANY | FrameFlags::ALLOW_PRIMARY_PLANE_SCANOUT);
    }
    flags
}

impl Screen {
    pub fn new(
        info: OutputInfo,
        mode: Mode,
        compositor: Compositor,
        planes: Planes,
        vrr: Vrr,
        connector: connector::Handle,
        driver: &str,
    ) -> Self {
        let period = Duration::from_nanos(1_000_000_000_000 / monitor::rate(&mode).max(1));
        let ((width, height), hertz) = (mode.size(), monitor::rate(&mode) as f64 / 1000.);
        let scanout = compositor.surface().plane_info().formats.clone();
        let steps = Steps::new(driver, &info.identity);
        Self {
            info,
            connector,
            crtc: compositor.surface().crtc(),
            mode,
            compositor: Some(Box::new(compositor)),
            clock: FlipClock::new(period),
            steps,
            costs: Costs::new(period),
            flight: None,
            early: None,
            shown_at: Time::ZERO,
            flipped_at: Time::ZERO,
            lit_at: Time::ZERO,
            kind: Kind::Follows,
            plays: false,
            game: false,
            picture: None,
            first: None,
            number: 0,
            drawn: None,
            planes,
            apple: driver == "apple",
            scanout,
            vrr,
            sunlight: Sunlight::default(),
            tint: Tint::default(),
            repeat: Repeat::default(),
            owes: false,
            switching: false,
            clears: false,
            window: None,
            tore: false,
            last: None,
            held: None,
            overlaid: false,
            call: Duration::ZERO,
            whole: false,
            locks: false,
            buffers: Vec::new(),
            did: report::Display { mode: format!("{width}x{height}@{hertz:.3}"), ..Default::default() },
        }
    }

    /// The frames from now on are for it turned like this.
    pub fn turn(&mut self, transform: Transform) {
        if self.info.transform != transform {
            self.info = self.info.clone().turned(transform);
        }
    }

    /// Shows its frames in this colour, once the last one was seen. In the brightness for sunlight they are written in another
    /// way, which none of it is made for.
    pub fn colour(&mut self, card: &DrmDeviceFd, colour: &Arc<Colour>) {
        if self.flight.is_some() || self.repeat.is_on_way() || self.compositor.is_none() {
            return;
        }
        let is_bright = self.sunlight.wanted.is_some() || self.sunlight.active.is_some();
        let colour = if is_bright { &Arc::default() } else { colour };
        self.tint.show(card, self.crtc, &self.info.name, colour);
    }

    /// Whether the kernel has a commit without a frame, and takes no frame before that is seen.
    pub fn is_taken(&self) -> bool {
        self.tint.is_on_way() || self.repeat.is_on_way()
    }

    /// Shows its picture once more, if that is still of use and no frame does it.
    pub fn show_again(&mut self, card: &DrmDeviceFd, due: Time, is_frame_coming: bool) {
        let Some(compositor) = self.compositor.as_ref().filter(|compositor| compositor.vrr_enabled()) else { return };
        let is_busy = self.flight.is_some() || self.is_taken() || self.tore;
        let now = now();
        if is_busy || !self.repeat.goes(due, now, is_frame_coming, self.held) {
            return;
        }
        let plane = compositor.surface().plane();
        self.repeat.send(&self.info.name, now, |repeat| repeat.commit(card, plane));
    }

    /// It was seen once more.
    pub fn repeated(&mut self, at: Time) {
        self.did.repeated += 1;
        self.clock.restarted(at);
        // The next frame is a whole number of steps after this one, and not after the one before.
        self.steps.interrupted();
    }

    /// Whether its rate is variable at the moment.
    pub fn varies(&self) -> bool {
        self.compositor.as_ref().is_some_and(|compositor| compositor.vrr_enabled())
    }

    /// A variable display taking its pictures straight from a fullscreen window.
    pub fn scanning_out(&self) -> bool {
        self.window.is_some() && self.varies() && self.flight.is_none()
    }

    /// Its next frame for the plan.
    pub fn job(&mut self, now: Time, wanted: &Wanted, scanout: bool) -> Option<Job> {
        let rested = now > self.flipped_at + self.clock.period() * REST;
        self.kind = if wanted.kind == Kind::Follows && rested { Kind::Rested } else { wanted.kind };
        let pending = self.flight.as_ref().map(|last| if last.drawing { Pending::Drawing } else { Pending::Drawn });
        let period = self.clock.period();
        self.plays = wanted.video && now <= self.flipped_at + period * PLAYS;
        let (steps, ahead) = self.steps.next(period, self.plays);
        let pace = |free: Time| {
            if self.tore {
                return Some(Pace::Variable { from: free, steps: None });
            }
            if self.varies() {
                let last = if pending.is_some() { free } else { self.flipped_at.max(self.repeat.last()) };
                return Some(Pace::Variable { from: last + period, steps });
            }
            Some(Pace::Fixed { next: self.clock.next(now.max(free))?, period })
        };
        // One that is late is seen at the next refresh, and the one after it is free then.
        let free = if pending.is_some() && !self.tore && !self.varies() {
            self.clock.next(now).map_or(self.shown_at, |at| at.max(self.shown_at))
        } else {
            self.shown_at
        };
        let latch::Cost { thread, gpu, usual } = self.costs.expected(self.kind);
        let pace = pace(free)?;
        let needs = self.steps.needs(period);
        let ahead = (wanted.begins == Begins::Ahead && self.varies()).then_some(ahead);
        Some(Job {
            output: self.info.id,
            device: self.info.device,
            pace,
            since: wanted.since,
            pending,
            free,
            thread,
            gpu,
            usual,
            needs,
            margin: self.costs.margin().max(needs).max(ahead.unwrap_or_default()),
            at_once: wanted.begins == Begins::AtOnce,
            gives_way: now < self.lit_at + NEW || (scanout && yields_to_scanout(self.kind, pace, wanted.since, now)),
        })
    }

    /// When the GPU will be done with the frame it draws, as far as is known.
    pub fn busy_until(&self) -> Option<Time> {
        let last = self.flight.as_ref().filter(|last| last.drawing)?;
        Some(last.began + last.thread + self.costs.expected(last.kind).gpu)
    }

    /// Draws a frame, or finds planes for it, and leaves it with the display's compositor. While another display is given a
    /// mode, the kernel would only answer afterwards if something can be on a plane, so it is asked nothing then, and what was
    /// not on its plane before is drawn. While one is asked what it is, its rate stays as it is: some drivers wait for that as
    /// well. It is plain, without overlay planes, when another display needs what those take.
    pub fn draw(
        &mut self,
        renderer: &mut Renderer,
        frame: &Frame,
        busy: bool,
        asking: bool,
        plain: bool,
    ) -> Result<Drawn, BackendError> {
        let failed = |error: &dyn std::fmt::Display| BackendError::Unavailable(error.to_string());
        let overlaid = self.overlaid();
        let Some(compositor) = &mut self.compositor else {
            return Err(failed(&"the last frame is still being handed over"));
        };
        compositor.set_output_mode_source(work::mode_source(self.info.mode(), self.info.transform));
        let game = frame.fullscreen.as_ref().is_some_and(|window| window.game);
        self.game = game;
        self.vrr.saw(game, false);
        self.vrr.override_game(frame.fullscreen.as_ref().and_then(|window| window.variable));
        let mut plain = plain || frame.fullscreen.as_ref().is_some_and(|window| !window.overlays);
        self.clears = !busy
            && !asking
            && self.vrr.sync(&self.info.name, frame.time, &mut Display(compositor, self.connector, overlaid));
        plain |= self.clears;
        if self.locks {
            compositor.reset_buffer_ages();
        }
        let before = renderer.counters();
        let white = self.sunlight.wanted;
        let arranged = self.planes.arrange(renderer, frame, white)?;
        let picture = arranged.picture();
        if let Some((last, at)) = &self.window
            && compositor.vrr_enabled()
            && picture.as_ref() == Some(last)
            && let until = self.repeat.holds(*at + HELD)
            && frame.time < until
        {
            let counters = renderer.counters() - before;
            let held = Some(until);
            let (fence, later) = (None, arranged.fences);
            return Ok(Drawn {
                different: false,
                drew: false,
                counters,
                fence,
                later,
                way: Way::Scanout,
                tears: false,
                held,
                overlaid: false,
            });
        }
        let few = FrameFlags::ALLOW_PRIMARY_PLANE_SCANOUT_ANY | FrameFlags::ALLOW_CURSOR_PLANE_SCANOUT;
        let composite = self.whole || white.is_some();
        let tries = !plain && !composite;
        let mut flags = match (composite, plain) {
            (true, _) => FrameFlags::empty(),
            (false, true) => few,
            (false, false) => few | FrameFlags::ALLOW_OVERLAY_PLANE_SCANOUT,
        };
        if self.apple {
            flags = apple_planes(flags, compositor.format(), arranged.xrgb_under_overlay(renderer, frame.size));
        }
        flags.set(FrameFlags::SKIP_TESTS, busy);
        #[expect(clippy::disallowed_methods, reason = "counted below")]
        let result = compositor
            .render_frame(renderer.gles(), &arranged.pieces, Renderer::clear_color(frame), flags)
            .map_err(|error| failed(&error))?;
        let (mut passes, mut damaged) = (0, 0);
        let mut fence = None;
        let scanned_out = match &result.primary_element {
            PrimaryPlaneElement::Element(piece) => piece.node(),
            PrimaryPlaneElement::Swapchain(own) => {
                // The bag of damage says whether anything was drawn into the buffer, which is also there when nothing was.
                let commit = own.damage.current_commit();
                if self.drawn.replace(commit) != Some(commit) {
                    passes = 1;
                    let damage = own.damage.raw().next().map(|last| last.map(|r| (r.size.w * r.size.h) as u64).sum());
                    damaged = damage.unwrap_or(0);
                    if result.needs_sync() {
                        own.sync.wait().map_err(|_| failed(&"the wait for the GPU was interrupted"))?;
                    } else {
                        fence = own.sync.export();
                    }
                }
                None
            }
        };
        let (different, overlaid) = (!result.is_empty, !result.overlay_elements.is_empty());
        let states = result.states;
        if different {
            let is_shown = |piece: &&Piece| {
                let state = states.element_render_state(piece.id().clone());
                state.is_some_and(|state| state.presentation_state == RenderElementPresentationState::ZeroCopy)
            };
            let buffers = arranged.pieces.iter().filter(is_shown).filter_map(|piece| {
                match piece.underlying_storage(renderer.gles())? {
                    UnderlyingStorage::Wayland(buffer) => Some(buffer.clone()),
                    _ => None,
                }
            });
            self.buffers.push((self.number + 1, buffers.collect()));
        }
        if !different {
            self.overlaid = overlaid;
        } else if let Some(pointer) = arranged.pointer(&states) {
            *self.did.pointer.entry(pointer).or_default() += 1;
        }
        let way = if white.is_some() {
            Way::without_planes(frame)
        } else if tries {
            self.planes.judge(renderer, frame.size, &arranged, scanned_out, &states, !busy)
        } else {
            Way::Busy
        };
        let mut counters = renderer.counters() - before;
        counters.passes += passes;
        counters.damaged += damaged;
        let shown = way == Way::Scanout;
        self.vrr.saw(game, shown);
        if game && !shown {
            self.vrr.drew(arranged.pictures(), frame.time);
        }
        let since = |picture: &_| match &self.window {
            Some((last, at)) if last == picture => *at,
            _ => frame.time,
        };
        self.window = picture.filter(|_| shown).map(|picture| (since(&picture), picture)).map(|(at, it)| (it, at));
        let tears = shown && frame.fullscreen.as_ref().is_some_and(|window| window.tears);
        let drew = passes > 0;
        Ok(Drawn { different, drew, counters, fence, later: arranged.fences, way, tears, held: None, overlaid })
    }

    /// Hands over the frame that was drawn last.
    pub fn queue(&mut self, tears: bool) -> Result<(), BackendError> {
        #[cfg(feature = "test-control")]
        if let Err(error) = crate::work::trouble::frame() {
            self.refused();
            return Err(BackendError::Unavailable(error));
        }
        let Some(compositor) = &mut self.compositor else { return Ok(()) };
        let tears = tears && compositor.supports_async_page_flip();
        let result = compositor.queue_frame_tearing(self.number, tears);
        // The pointer has moved as well, for example. It went out as an ordinary frame.
        let refused = compositor.take_async_rejection();
        self.rate_refused();
        self.tore = tears && refused.is_none() && result.is_ok();
        if result.is_err() {
            self.refused();
        } else if let Some(flight) = &mut self.flight {
            flight.tears = self.tore;
        }
        result.map_err(|error| BackendError::Unavailable(error.to_string()))
    }

    /// Notes a frame that the driver took only with a fixed rate. Smithay keeps that until it is asked, so this is for wherever
    /// it may have handed over a frame.
    pub fn rate_refused(&mut self) {
        if let Some(error) = self.compositor.as_mut().and_then(|compositor| compositor.take_vrr_rejection()) {
            self.vrr.rejected(&self.info.name, now(), &error.to_string());
        }
    }

    /// The last frame will not be seen. Smithay counts its buffer as shown all the same, so what is different in the next one
    /// would be worked out from a picture that is not there.
    pub fn refused(&mut self) {
        self.flight = None;
        self.switching = false;
        self.whole = true;
        if let Some(compositor) = &mut self.compositor {
            compositor.reset_buffer_ages();
        }
    }

    /// The mode is about to be set with a picture that is not the compositor's.
    pub fn lights(&mut self) {
        self.sunlight.wanted = None;
        self.switching = false;
        self.clock.forget();
        self.steps.interrupted();
        self.whole = true;
        self.takes_off(now(), now(), false, None);
    }

    /// A frame is about to be handed over. The GPU may still draw it, which [`Screen::finished`] says the end of. `drew` is
    /// whether it drew anything at all, or nothing for a picture that the compositor does not know.
    pub fn takes_off(&mut self, began: Time, shown_at: Time, drawing: bool, drew: Option<bool>) -> u64 {
        self.number += 1;
        self.tore = false;
        let done = now();
        let thread = done - began;
        let flight = Flight {
            shown_at,
            began,
            kind: self.kind,
            thread,
            drawing,
            done,
            tears: false,
            asked_for: drew.is_some(),
            overlaid: false,
            locks: self.locks && drew.is_some(),
            plays: self.plays,
            game: self.game,
        };
        if !drawing {
            self.costs.note(flight.kind, flight.thread, drew.filter(|drew| *drew).map(|_| Duration::ZERO));
        }
        self.flight = Some(flight);
        self.shown_at = shown_at;
        self.number
    }

    /// The GPU is done with a frame, which it could begin at `from` at the earliest, for another one before it.
    pub fn finished(&mut self, number: u64, from: Time, at: Time) {
        let Some(flight) = self.flight.as_mut().filter(|_| number == self.number) else { return };
        flight.finished(at);
        let gpu = flight.done - from.max(flight.began + flight.thread);
        tracing::trace!(output = self.info.name, number, ?gpu, "a frame was drawn");
        self.costs.note(flight.kind, flight.thread, Some(gpu));
    }

    /// The frame in flight was seen. Says when.
    pub fn landed(&mut self, at: Time) -> Option<(Flight, Time)> {
        if let Some(compositor) = &mut self.compositor
            && let Err(error) = compositor.frame_submitted()
        {
            tracing::warn!(%error, output = self.info.name, "the next frame was refused");
        }
        self.rate_refused();
        let flight = self.flight.take()?;
        // A pipe that was only just switched on stamps its first flip with a refresh of long ago, or with 0.
        let at = if at < flight.began { now() } else { at };
        let period = self.clock.period();
        let (mut late, mut refused) = (period / 2, false);
        if flight.tears || self.varies() {
            if flight.tears {
                self.steps.interrupted();
            } else {
                if let Some(steps) = self.steps.steps(period) {
                    late = steps.length / 2;
                }
                let early = flight.done + self.steps.needs(period).max(period / 4) <= flight.shown_at;
                refused = self.steps.seen(at, early.then_some(flight.shown_at), period, flight.plays);
            }
            self.clock.restarted(at);
            self.shown_at = at;
        } else {
            self.steps.interrupted();
            self.clock.flipped(at);
        }
        self.flipped_at = at;
        if flight.is_repeatable(self.varies()) {
            let picture = self.window.as_ref().map(|(picture, _)| picture);
            self.did.behind_repeat += u64::from(self.repeat.seen(flight.began, at, picture, period));
        } else {
            self.repeat.rests();
        }
        let ms = |time: Time| time.since_start().as_secs_f64() * 1000.;
        tracing::trace!(
            output = self.info.name,
            number = self.number,
            began = ms(flight.began),
            kind = ?flight.kind,
            thread = ?flight.thread,
            planned = ms(flight.shown_at),
            seen = ms(at),
            told = ms(now()),
            margin = ?self.costs.margin(),
            refused,
            "a frame was seen"
        );
        if flight.asked_for {
            self.whole = std::mem::take(&mut self.switching);
            if !self.whole {
                self.picture = None;
            }
            self.locks &= !flight.locks;
            self.buffers.retain(|(number, _)| *number >= self.number);
            self.overlaid = flight.overlaid;
            let in_time = at <= flight.shown_at + late;
            // What the display refuses was not late by us, and more room would not help.
            self.costs.seen(in_time || refused);
            self.did.frames += 1;
            self.did.missed += u64::from(!in_time);
            self.did.refused += u64::from(refused);
            self.did.variable += u64::from(self.varies());
            self.did.variable_refused = self.vrr.refusal();
        } else {
            self.lit_at = at;
        }
        Some((flight, at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_resting_monitor_does_not_hold_a_ready_scanout_to_its_refresh() {
        use dwerg_render::{DeviceId, OutputId};

        let us = Duration::from_micros;
        let now = Time::from_start(us(100_000));
        let period = us(16_672);
        let next = now + us(14_344);
        let fixed = Pace::Fixed { next, period };
        let variable = Pace::Variable { from: now, steps: None };
        let yields = |kind, pace, age| yields_to_scanout(kind, pace, now, now + age);
        assert!(!yields(Kind::Rested, fixed, period));
        assert!(!yields(Kind::Follows, fixed, us(10)));
        assert!(!yields(Kind::Rested, variable, us(10)));

        // Two GPUs share the compositor thread. The idle monitor expects a cold redraw, although a
        // new game buffer usually changes nothing there.
        let game = Job {
            output: OutputId::new(1).unwrap(),
            device: DeviceId(0),
            pace: variable,
            since: now,
            pending: None,
            free: now,
            thread: us(2083),
            gpu: us(147),
            usual: us(503),
            needs: latch::MARGIN,
            margin: latch::MARGIN,
            at_once: false,
            gives_way: false,
        };
        let monitor = Job {
            output: OutputId::new(2).unwrap(),
            device: DeviceId(1),
            pace: fixed,
            thread: us(5690),
            gpu: us(2611),
            usual: us(1265),
            margin: us(5510),
            gives_way: yields(Kind::Rested, fixed, us(12_957)),
            ..game
        };
        let plans = latch::plan(now, &latch::Busy::default(), &[game, monitor]);
        assert_eq!(plans[0].draw_at, now);
        assert_eq!(plans[1].shown_at, next);
    }

    #[test]
    fn only_a_single_plane_may_show_eight_bit_xrgb_on_apple() {
        use smithay::backend::allocator::Fourcc;
        let above = FrameFlags::ALLOW_OVERLAY_PLANE_SCANOUT | FrameFlags::ALLOW_CURSOR_PLANE_SCANOUT;
        let direct = FrameFlags::ALLOW_PRIMARY_PLANE_SCANOUT_ANY;
        let all = above | direct;
        for code in [Fourcc::Argb8888, Fourcc::Abgr8888, Fourcc::Xrgb2101010] {
            assert_eq!(apple_planes(all, code, false), all);
            assert_eq!(apple_planes(all, code, true), above);
            assert_eq!(apple_planes(FrameFlags::empty(), code, true), FrameFlags::empty());
        }
        for code in [Fourcc::Xrgb8888, Fourcc::Xbgr8888] {
            let primary = direct | FrameFlags::ALLOW_PRIMARY_PLANE_SCANOUT;
            assert!(primary.intersects(FrameFlags::ALLOW_SCANOUT));
            assert_eq!(apple_planes(all, code, true), primary);
            assert_eq!(apple_planes(all, code, false), primary);
            assert_eq!(apple_planes(FrameFlags::empty(), code, false), FrameFlags::empty());
        }
    }

    fn at(milliseconds: u64) -> Time {
        Time::from_start(Duration::from_millis(milliseconds))
    }

    fn flight() -> Flight {
        Flight {
            shown_at: at(1016),
            began: at(1000),
            kind: Kind::default(),
            thread: Duration::from_millis(2),
            drawing: true,
            done: at(1002),
            tears: false,
            asked_for: true,
            overlaid: false,
            locks: false,
            plays: false,
            game: false,
        }
    }

    #[test]
    fn a_slow_game_is_shown_again_and_a_film_is_not() {
        let game = || Flight { game: true, ..flight() };
        assert!(game().is_repeatable(true));
        assert!(
            !Flight { plays: true, ..flight() }.is_repeatable(true),
            "a film at 24 on a display that always varies"
        );
        assert!(!game().is_repeatable(false));
        assert!(!Flight { tears: true, ..game() }.is_repeatable(true));
        assert!(!Flight { asked_for: false, ..game() }.is_repeatable(true));
    }

    #[test]
    fn a_fence_from_before_the_frame_was_reached_when_it_was_handed_over() {
        let made = |fence| {
            let mut flight = flight();
            flight.finished(at(fence));
            flight.made(at(1016))
        };
        assert_eq!([made(1007), made(12)], [(at(1002), at(1007)), (at(1002), at(1002))]);
    }
}
