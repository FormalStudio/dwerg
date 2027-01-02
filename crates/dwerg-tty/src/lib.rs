//! The backend for real displays: DRM planes, variable refresh, the cursor plane, HDR metadata. Must never know a
//! protocol, a role or the layout; it gets a sampled frame and says when that was seen.
//!
//! The main thread draws and hands over the frames of the displays that are lit. Everything that can wait in the kernel is
//! [`work`] for another thread: asking a monitor what it is, setting a mode, switching off.
//!
//! Which display is lit, and what comes next, is decided in [`displays`]. [`Tty::begin`] has it done, after each thing that has
//! changed. Which cards are open is in [`gpus`], and there is a [`Card`] for each of them.
#![warn(missing_docs)]

mod clock;
mod ctm;
mod displays;
mod fence;
mod gpu;
mod gpus;
mod monitor;
mod planes;
mod priority;
mod repeat;
mod report;
mod screen;
mod signals;
mod steps;
mod sunlight;
mod takeover;
mod trial;
mod vrr;
mod work;

use std::{
    collections::BTreeMap,
    os::fd::{AsFd, OwnedFd},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use dwerg_comp::{
    Presented, State,
    backend::{Backend, BackendError, Gpu, Offer, OutputInfo, Plane, Schedule, Submission, Submitted, Wanted, Way},
    color::Colour,
    latch::{self, Busy},
    output::{Identity, NotTried},
    process,
    surface::Buffers,
};
use dwerg_render::{Counters, DeviceId, Frame, Image, OutputId, Renderer, Time};
use dwerg_settings::Display;
use rustix::fs::Dev;
use smithay::{
    backend::{
        allocator::{Format, dmabuf::Dmabuf, format::FormatSet, gbm::GbmDevice},
        drm::{DrmDevice, DrmDeviceFd, DrmDeviceNotifier, DrmEvent, DrmEventMetadata, DrmEventTime},
        libinput::LibinputSessionInterface,
        session::{Event as SessionEvent, Session, libseat::LibSeatSession},
        udev::{UdevBackend, UdevEvent},
    },
    reexports::{
        calloop::{
            self, Interest, LoopHandle, PostAction, Readiness, RegistrationToken,
            channel::{Event as Message, Sender, channel},
            generic::{Generic, NoIoDrop},
            timer::{TimeoutAction, Timer},
        },
        drm::{
            Device as _,
            control::{Mode, connector, crtc},
        },
        wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind,
    },
    utils::Transform,
    wayland::presentation::Refresh,
};

use crate::{
    displays::{Change, Displays, News as Coming, Step},
    gpus::{Closing, MAIN, Moved, Now, Opened, Place, Shows, Untaken},
    monitor::{Monitor, Wish},
    planes::Planes,
    repeat::Repeat,
    report::{Report, What},
    screen::{Drawn, Screen},
    work::{Done, Lock, Preparation, Refusal, Work, now, ours},
};

pub use crate::signals::{hold as hold_signals, listen_for_exit};
#[cfg(feature = "test-control")]
pub use crate::{priority::is_raised, work::would_light};

/// How long the session goes on without its first card. The apps draw with it as well, so nothing can be saved by more.
const WITHOUT_CARD: Duration = Duration::from_secs(10);

/// How long the session waits at its start for another program to let go of the first card.
const LETS_GO: Duration = Duration::from_secs(60);

/// How long after another program was found to have a card the seat is asked for it again. Nothing tells when it lets go.
const ASKS: Duration = Duration::from_millis(250);

/// So many times in a row a card is not this session's while the session is on the seat. The kernel says it once or twice more
/// than it is so when the session comes back.
const REFUSALS: u32 = 5;

/// How long after the session has let go of its displays the seat may take to give them to another one.
const LEAVES: Duration = Duration::from_secs(1);

/// Takes the seat, its GPUs and its displays. There is no output yet when it is back: each one comes with
/// [`State::set_outputs`] once it is lit.
///
/// `DWERG_GPU` names the only cards that are used, `/dev/dri/card1,/dev/dri/card2`, the first one for the apps. `DWERG_MODES` gives outputs another mode than their
/// best one, `DP-1=1920x1080@144,DP-2=1280x720@60`, also one the monitor does not list. Both are for tests.
pub fn open(handle: &LoopHandle<'static, State>) -> Result<Box<dyn Backend>, BackendError> {
    let failed = |what: &str, error: &dyn std::fmt::Display| BackendError::Unavailable(format!("{what}: {error}"));
    let (mut session, notifier) = LibSeatSession::new().map_err(|e| failed("no seat", &e))?;
    let seat = session.seat();
    let mut places = gpus::find(&seat);
    let main =
        places.first_mut().ok_or_else(|| failed("no GPU", &format!("{seat} has none that can show anything")))?;
    let (file, fd) = take_first(&mut session, &main.path).map_err(|e| failed(&main.path.display().to_string(), &e))?;
    main.seat = Some(file);
    let opened = gpus::open(fd).map_err(|e| failed(&main.path.display().to_string(), &e))?;
    main.now = Now::Open(MAIN);
    tracing::info!(path = %main.path.display(), "the GPU is open");
    let watch = UdevBackend::new(&seat).map_err(|e| failed("udev", &e))?;

    let (tell, done) = channel();
    let refused = |e: &dyn std::fmt::Display| failed("the event loop", e);
    handle
        .insert_source(notifier, |event, _, state| match event {
            SessionEvent::PauseSession => {
                state.close_devices();
                with(state, |tty, news| tty.pause(news));
                // The machine may wait for a display that nobody can draw on now.
                state.note_power();
            }
            SessionEvent::ActivateSession => {
                with(state, |tty, news| tty.resume(news));
                state.reopen_devices();
            }
        })
        .map_err(|e| refused(&e))?;
    let devices = session.clone();
    let turns = handle.clone();
    handle.insert_idle(move |state| {
        let switch = move |to| drop(turns.insert_idle(move |state| with(state, |tty, news| tty.switch(to, news))));
        if let Err(error) = state.open_devices(&seat, LibinputSessionInterface::from(devices), switch) {
            tracing::error!(%error, "there are no keyboards and mice");
            state.lid_began(false);
        }
    });
    handle
        .insert_source(watch, move |event, _, state| match event {
            UdevEvent::Added { path, .. } => with(state, |tty, _| tty.card_comes(path)),
            UdevEvent::Changed { device_id } => with(state, |tty, news| tty.stirred(device_id, news)),
            UdevEvent::Removed { device_id } => {
                let mut was_open = false;
                with(state, |tty, news| was_open = tty.card_goes(device_id, news));
                if was_open {
                    // Nothing comes back by itself.
                    state.give_up_lost();
                }
            }
        })
        .map_err(|e| refused(&e))?;
    handle
        .insert_source(done, |message, (), state| {
            let Message::Msg((device, done)) = message else { return };
            let finish = move |state: &mut State| with(state, |tty, news| tty.finished(device, done, news));
            // The kernel has told of every flip up to the one that set the mode before this came. They are read first, so
            // that one of a frame from before it is not taken for its own.
            if let Some(tty) = state.backend::<Tty>() {
                tty.handle.insert_idle(finish);
            }
        })
        .map_err(|e| refused(&e))?;
    signals::listen(handle, tell_report).map_err(|e| refused(&e))?;
    let card = Card::new(MAIN, opened, handle).map_err(|e| refused(&e))?;
    let report = Report::of(card.driver.clone());
    // After the shaders are compiled, which takes longer than the limit allows.
    priority::raise(handle);

    let wishes = std::env::var("DWERG_MODES").map(|text| wishes(&text)).unwrap_or_default();
    let mut displays = Displays::default();
    displays.add_card(MAIN);
    let is_active = session.is_active();
    if !is_active {
        tracing::info!("the session is not on the seat yet");
        displays.wait();
    }
    let mut tty = Tty {
        session,
        places,
        cards: BTreeMap::from([(MAIN, card)]),
        opened: MAIN,
        displays,
        wishes,
        tell,
        handle: handle.clone(),
        lock: Lock::default(),
        report,
        lost: BTreeMap::new(),
        colours: BTreeMap::new(),
        asks: false,
    };
    if !is_active {
        tty.let_go();
    }
    tty.open_cards();
    // Nothing is lit yet, so there is nothing to tell of it.
    tty.begin(&mut News::default());
    process::keep_files_from_programs();
    Ok(Box::new(tty))
}

/// Takes the card that nothing goes without. There is nothing else to do until another program lets go of it.
fn take_first(session: &mut LibSeatSession, path: &Path) -> Result<(OwnedFd, DrmDeviceFd), Untaken> {
    let until = now() + LETS_GO;
    loop {
        match gpus::take(session, path) {
            Err(Untaken::Busy) if now() < until => std::thread::sleep(ASKS),
            taken => return taken,
        }
    }
}

fn wishes(text: &str) -> Vec<(String, Wish)> {
    let wish = |part: &str| {
        let (name, mode) = part.split_once('=')?;
        let (size, rate) = mode.split_once('@')?;
        let (width, height) = size.split_once('x')?;
        Some((name.to_owned(), (width.parse().ok()?, height.parse().ok()?, rate.parse().ok()?)))
    };
    text.split(',').filter_map(wish).collect()
}

/// What the compositor is to be told once the backend is not borrowed any more.
#[derive(Default)]
struct News {
    /// Frames that were seen.
    presented: Vec<(OutputId, Presented)>,
    /// Frames can be planned again.
    replan: bool,
    /// Something of the monitors may be different.
    displays: bool,
    /// The GPUs that clients can draw with are others.
    gpus: bool,
    /// Those that are closed.
    closed: Vec<DeviceId>,
    /// Displays whose picture is not the last frame any more.
    redraw: Vec<OutputId>,
    /// Displays that did not take their last frame, and why.
    refused: Vec<(OutputId, String)>,
}

fn driver(card: &DrmDeviceFd) -> String {
    card.get_driver().map(|driver| driver.name().to_string_lossy().into_owned()).unwrap_or_default()
}

/// Writes down what the displays did so far.
fn tell_report(state: &mut State) {
    let scanouts: Vec<_> = state.scanouts().collect();
    let mut timings: BTreeMap<_, _> = state.timings().collect();
    let copies = state.copies_found();
    let Some(tty) = state.backend::<Tty>() else { return };
    let name = |place: &Place| match place.now {
        Now::Open(device) => Some((device.0, place.path.file_name()?.to_string_lossy().into_owned())),
        _ => None,
    };
    (tty.report.cards, tty.report.copies) = (tty.places.iter().filter_map(name).collect(), copies);
    tty.report.realtime = priority::is_raised();
    tty.report.displays.clear();
    for screen in tty.displays.screens() {
        let mut display = screen.did.clone();
        let own = scanouts.iter().filter(|(output, ..)| *output == screen.info.id);
        display.scanout = own.map(|(_, row, frames)| (format!("{row:?}"), *frames)).collect();
        display.timings = timings.remove(&screen.info.id).unwrap_or_default();
        tty.report.displays.insert(screen.info.name.clone(), display);
    }
    match tty.report.write() {
        Ok(path) => tracing::info!(path = %path.display(), "the report of the displays is written"),
        Err(error) => tracing::warn!(%error, "the report of the displays cannot be written"),
    }
}

fn with(state: &mut State, act: impl FnOnce(&mut Tty, &mut News)) {
    let mut news = News::default();
    let Some(tty) = state.backend::<Tty>() else { return };
    act(tty, &mut news);
    tty.tint();
    tty.close_unused(&mut news);
    let has_changed = tty.displays.has_changed();
    let outputs = (has_changed || news.gpus).then(|| tty.outputs());
    let coming = tty.coming();
    let answer = tty.displays.take_answer();
    if let Some(outputs) = outputs {
        state.set_outputs(outputs);
    }
    for device in news.closed {
        state.gpu_closed(device);
    }
    for (id, info) in coming {
        match info {
            Some(info) => state.output_comes(info),
            None => state.output_stays_away(id),
        }
    }
    state.note_power();
    if let Some(answer) = answer {
        state.displays_tested(answer);
    }
    if news.displays {
        state.displays_moved();
    }
    for (output, presented) in news.presented {
        state.presented(output, presented);
    }
    for (output, error) in news.refused {
        state.refused(output, &error);
    }
    for output in news.redraw {
        state.redraw(output);
    }
    if news.replan {
        state.replan();
    }
}

/// A GPU that is open.
struct Card {
    /// The file it is shown with, which can be another one later.
    fd: DrmDeviceFd,
    /// The one it is drawn with, for as long as the card is open. What clients have shared with it is known to no other.
    drawn: DrmDeviceFd,
    /// Away while the `display` thread makes a display ready, or takes the card back from another session.
    device: Option<Box<DrmDevice>>,
    /// Its place in the event loop.
    flips: RegistrationToken,
    driver: String,
    gbm: GbmDevice<DrmDeviceFd>,
    formats: Vec<Format>,
    /// What clients draw with: its render node, or the card where there is none.
    node: Dev,
    /// What the renderer reads.
    readable: FormatSet,
    renderer: Renderer,
    gpu: gpu::Gpu,
    /// The display that is being switched off, without the parts that the thread has.
    going: Option<Box<Screen>>,
    /// The display object is gone but the card may still be driving its panel in PQ.
    unrestored: Option<sunlight::Panel>,
    /// Since when nothing hangs on it.
    unused: Option<Time>,
    /// How often in a row it was another session's.
    refusals: u32,
    /// Its file will never show anything, and goes back to the seat for another one.
    is_unfit: bool,
}

/// The displays of this machine.
struct Tty {
    session: LibSeatSession,
    /// All cards there are, the first one for the apps.
    places: Vec<Place>,
    /// Those that are open.
    cards: BTreeMap<DeviceId, Card>,
    /// The last number that one was opened with.
    opened: DeviceId,
    displays: Displays<Box<Screen>>,
    wishes: Vec<(String, Wish)>,
    tell: Sender<(DeviceId, Done)>,
    handle: LoopHandle<'static, State>,
    lock: Lock,
    report: Report,
    /// Since when a display is gone.
    lost: BTreeMap<OutputId, Time>,
    /// The colour that each display is to have.
    colours: BTreeMap<OutputId, Arc<Colour>>,
    /// The seat is asked again soon for what another program has.
    asks: bool,
}

fn describe(device: DeviceId, monitor: &Monitor, id: OutputId, mode: &Mode) -> OutputInfo {
    let (width, height) = mode.size();
    OutputInfo {
        id,
        device,
        name: monitor.name.clone(),
        identity: monitor.identity.clone(),
        size: (width.into(), height.into()),
        transform: Transform::Normal,
        millimetres: monitor.millimetres,
        scale: monitor.scale(mode),
        refresh: monitor::rate(mode) as i32,
        builtin: monitor.builtin,
        notch: monitor.notch(mode),
    }
}

impl Card {
    fn new(device: DeviceId, opened: Opened, handle: &LoopHandle<'static, State>) -> Result<Self, calloop::Error> {
        let Opened { shows: Shows { fd, device: mut drm, flips, gbm, .. }, formats, node, readable, renderer } = opened;
        let flips = Self::listen(device, flips, handle);
        #[cfg(feature = "test-control")]
        let flips = flips.and_then(|flips| match work::trouble::gpu() {
            Ok(()) => Ok(flips),
            Err(error) => {
                handle.remove(flips);
                Err(calloop::Error::OtherError(error.into()))
            }
        });
        // One that is not paused sets what was on the card before the session.
        let flips = flips.inspect_err(|_| drm.pause())?;
        Ok(Self {
            driver: driver(&fd),
            drawn: fd.clone(),
            fd,
            device: Some(drm),
            flips,
            gbm,
            formats,
            node,
            readable,
            renderer: renderer.arrive(),
            gpu: gpu::Gpu::default(),
            going: None,
            unrestored: None,
            unused: None,
            refusals: 0,
            is_unfit: false,
        })
    }

    /// Listens to what the kernel says of the frames of a card.
    fn listen(
        device: DeviceId,
        flips: DrmDeviceNotifier,
        handle: &LoopHandle<'static, State>,
    ) -> Result<RegistrationToken, calloop::Error> {
        let flipped = move |event: DrmEvent, stamp: &mut Option<DrmEventMetadata>, state: &mut State| match event {
            DrmEvent::VBlank(crtc) => {
                let (at, sequence) = match stamp {
                    Some(stamp) => match stamp.time {
                        DrmEventTime::Monotonic(at) => (Time::from_start(at), stamp.sequence),
                        DrmEventTime::Realtime(_) => (now(), stamp.sequence),
                    },
                    None => (now(), 0),
                };
                with(state, |tty, news| tty.flipped(device, crtc, at, u64::from(sequence), news));
            }
            DrmEvent::Error(error) => tracing::error!(%error, "the GPU's events cannot be read"),
        };
        handle.insert_source(flips, flipped).map_err(|error| error.error)
    }

    /// Shows with another file from now on. What was made with the last one is gone already.
    fn show_with(
        &mut self,
        device: DeviceId,
        shows: Shows,
        handle: &LoopHandle<'static, State>,
    ) -> Result<(), calloop::Error> {
        let Shows { fd, device: mut drm, flips, gbm, .. } = shows;
        let flips = Self::listen(device, flips, handle).inspect_err(|_| drm.pause())?;
        handle.remove(std::mem::replace(&mut self.flips, flips));
        (self.fd, self.gbm, self.device) = (fd, gbm, Some(drm));
        (self.refusals, self.is_unfit) = (0, false);
        Ok(())
    }

    /// The buffers of a display that went off are freed. No frame may come that would do it.
    fn forget_buffers(&mut self) {
        if let Err(error) = self.renderer.forget_buffers() {
            tracing::warn!(%error, "the pictures of a display that is off stay in memory");
        }
    }
}

impl Tty {
    /// The displays that come, each with what it is in its mode, or without for one that does not after all.
    fn coming(&mut self) -> Vec<(OutputId, Option<OutputInfo>)> {
        let news = self.displays.take_news();
        let info = |id| self.displays.screens().map(|screen| &screen.info).find(|info| info.id == id).cloned();
        let one = |news| match news {
            Coming::Comes(id) => (id, info(id)),
            Coming::StaysAway(id) => (id, None),
        };
        news.into_iter().map(one).collect()
    }

    /// Has the `display` thread of each card do what comes next, if it is free. What one does can give another one something
    /// to do.
    fn begin(&mut self, news: &mut News) {
        news.replan = true;
        let all: Vec<_> = self.cards.keys().copied().collect();
        while all.iter().any(|device| self.begin_on(*device, news)) {}
    }

    /// Says whether there was something.
    fn begin_on(&mut self, on: DeviceId, news: &mut News) -> bool {
        let Some(card) = self.cards.get_mut(&on) else { return false };
        let Some(step) = self.displays.next(on) else { return false };
        let fd = card.fd.clone();
        let work = match step {
            Step::Clear { takes_over } => {
                let Some(device) = card.device.take() else {
                    self.displays.cleared(on, Err(Refusal::Taken));
                    return false;
                };
                Work::Clear { device, takes_over }
            }
            Step::Free(pipes) => Work::Free { card: fd, pipes },
            Step::Look { known, asked } => {
                let (short, wishes) = (self.displays.short(on), self.wishes.clone());
                Work::Look { card: fd, known, asked, short, wishes }
            }
            Step::Test(wants) => Work::Test { card: fd, wants },
            Step::Prepare(what) => {
                if let Some(since) = self.lost.remove(&what.id) {
                    self.report.step(now(), &what.monitor.name, What::Loss, now() - since, None);
                }
                let Some(device) = card.device.take() else {
                    self.displays.prepared(on, what.connector, Err(Refusal::Taken));
                    return false;
                };
                let (gbm, formats) = (card.gbm.clone(), card.formats.clone());
                Work::Prepare(Box::new(Preparation { what, device, gbm, formats }))
            }
            Step::Light { connector, unseen: id } => {
                news.presented.extend(id.map(|id| (id, unseen())));
                let screen = self.displays.on(on, connector);
                let Some((screen, compositor)) =
                    screen.and_then(|screen| screen.compositor.take().map(|it| (screen, it)))
                else {
                    self.displays.set(on, connector, &Err(Refusal::Taken));
                    return false;
                };
                card.renderer.forget_pq(screen.info.id);
                screen.lights();
                self.report.sets(on, &screen.info.name, now());
                let (crtc, first, lock) = (screen.crtc, screen.first.take(), self.lock.clone());
                Work::Light {
                    connector,
                    crtc,
                    compositor,
                    card: fd,
                    first,
                    lock,
                    panel: screen.sunlight.panel.is_some()
                        || card.unrestored.is_some_and(|panel| panel.connector == connector),
                }
            }
            Step::Darken { connector, unseen: id } => {
                news.presented.extend(id.map(|id| (id, unseen())));
                let screen = self.displays.on(on, connector);
                let Some((screen, compositor)) =
                    screen.and_then(|screen| screen.compositor.take().map(|it| (screen, it)))
                else {
                    self.displays.darkened(on, connector, &Err(Refusal::Taken));
                    return false;
                };
                self.report.sets(on, &screen.info.name, now());
                let restore = screen.sunlight.active.and(screen.sunlight.panel);
                Work::Darken { connector, crtc: screen.crtc, compositor, card: fd, restore }
            }
            Step::PutOut(mut screen) => {
                self.report.sets(on, &screen.info.name, now());
                let (crtc, compositor, picture) = (screen.crtc, screen.compositor.take(), screen.picture.take());
                let restore = screen.sunlight.active.and(screen.sunlight.panel);
                card.renderer.forget_pq(screen.info.id);
                let work = Work::PutOut { crtc, compositor, picture, card: fd, restore };
                card.going = Some(screen);
                work
            }
        };
        work.start(on, self.tell.clone());
        true
    }

    /// Something is different on the connectors of a card.
    fn stirred(&mut self, id: Dev, news: &mut News) {
        match self.places.iter().find(|place| place.id == id).map(|place| place.now) {
            Some(Now::Open(device)) => {
                self.displays.stirred(device);
                self.begin(news);
            }
            Some(Now::Closed) => self.open_cards(),
            Some(Now::Away(_)) | None => {}
        }
    }

    /// A card is new in the machine, or back.
    fn card_comes(&mut self, path: PathBuf) {
        if !gpus::may_use(&path) {
            return;
        }
        let Some(new) = Place::new(path) else { return };
        tracing::info!(path = %new.path.display(), "a GPU is there");
        match self.places.iter_mut().find(|place| place.path == new.path) {
            Some(place) => {
                *place = Place { now: place.now, lost: place.lost, seat: place.seat.take(), waits: place.waits, ..new };
            }
            None => self.places.push(new),
        }
        self.open_cards();
    }

    /// Opens each card that something hangs on. A thread does all of it that takes long.
    fn open_cards(&mut self) {
        if self.displays.paused() {
            return;
        }
        let closed = |place: &&mut Place| place.there && place.now == Now::Closed && place.has_display();
        let mut is_busy = false;
        for place in self.places.iter_mut().filter(closed) {
            match gpus::take(&mut self.session, &place.path) {
                Ok((file, fd)) => {
                    (place.seat, place.waits) = (Some(file), false);
                    self.opened.0 += 1;
                    self.displays.opens(self.opened);
                    place.now = Now::Away(self.opened);
                    process::gpu_opens();
                    Work::Open { fd }.start(self.opened, self.tell.clone());
                }
                Err(Untaken::Busy) => {
                    is_busy = true;
                    place.found_busy();
                }
                Err(error) => tracing::error!(path = %place.path.display(), %error, "a GPU cannot be opened"),
            }
        }
        if is_busy {
            self.ask_again();
        }
    }

    /// Asks the seat some time later for the cards that another program has.
    fn ask_again(&mut self) {
        let ask = |_, _: &mut (), state: &mut State| {
            with(state, |tty, news| {
                tty.asks = false;
                tty.open_cards();
                tty.take_main_again(news);
            });
            TimeoutAction::Drop
        };
        if !self.asks {
            let timer = self.handle.insert_source(Timer::from_duration(ASKS), ask);
            self.asks = timer.inspect_err(|error| tracing::error!(%error, "a GPU stays with another program")).is_ok();
        }
    }

    /// The session is on the seat, and a card is not this session's. The seat has not got the right to show something for that
    /// file and does not try again, so the card is closed, and opened anew once that can be had.
    fn is_not_ours(&mut self, device: DeviceId) {
        let Some(card) = self.cards.get_mut(&device) else { return };
        card.is_unfit = true;
        tracing::info!(?device, "another program shows something on a GPU, which is closed until that is over");
        let changes = self.displays.card_gone(device);
        self.note(device, changes, |_| Duration::ZERO);
    }

    /// The kernel has refused something that only the session with the card may do. The seat says nothing of it when another
    /// program had the card as the session got the seat, or when the terminal was away and back before libseat has looked.
    fn is_refused(&mut self, device: DeviceId) {
        let Some(card) = self.cards.get_mut(&device).filter(|card| !card.is_unfit) else { return };
        if !self.session.is_active() || !self.displays.ours(device) || ours(&card.fd) {
            return;
        }
        if let Some(drm) = card.device.as_mut().filter(|drm| drm.is_active()) {
            drm.pause();
        }
        self.displays.taken(device);
        self.handle.insert_idle(|state| with(state, Self::begin));
    }

    /// The first card is drawn with all the time, so only what shows something is made anew, with another file.
    fn take_main_again(&mut self, news: &mut News) {
        let Some(card) = self.cards.get_mut(&MAIN).filter(|card| card.is_unfit) else { return };
        let Some(place) = self.places.iter_mut().find(|place| place.there && place.now == Now::Open(MAIN)) else {
            return;
        };
        if let Some(file) = place.seat.take_if(|_| self.displays.is_empty(MAIN) && card.device.is_some()) {
            self.displays.drop_card(MAIN);
            // One that is not paused sets what was on the card before the session.
            card.device.iter_mut().for_each(|device| device.pause());
            gpus::give_back(&mut self.session, file);
        }
        if place.seat.is_some() || self.displays.paused() {
            return;
        }
        let taken = gpus::take(&mut self.session, &place.path).and_then(|(file, fd)| {
            let shown = gpus::shows(fd).map_err(|error| error.to_string());
            match shown.and_then(|it| card.show_with(MAIN, it, &self.handle).map_err(|error| error.to_string())) {
                Ok(()) => Ok(file),
                Err(error) => {
                    gpus::give_back(&mut self.session, file);
                    Err(Untaken::Failed(error))
                }
            }
        });
        match taken {
            Ok(file) => {
                tracing::info!(path = %place.path.display(), "the GPU is this session's");
                (place.seat, place.waits) = (Some(file), false);
                self.displays.add_card(MAIN);
                self.begin(news);
            }
            Err(Untaken::Busy) => {
                place.found_busy();
                self.ask_again();
            }
            Err(error) => {
                tracing::error!(path = %place.path.display(), %error, "a GPU cannot be opened");
                self.ask_again();
            }
        }
    }

    fn opened(&mut self, device: DeviceId, opened: Result<Box<Opened>, BackendError>, news: &mut News) {
        let card = opened.and_then(|opened| {
            Card::new(device, *opened, &self.handle).map_err(|error| BackendError::Unavailable(error.to_string()))
        });
        let card = match card {
            Ok(card) => card,
            Err(error) => {
                tracing::error!(%error, "a GPU cannot be used");
                self.displays.stays_closed(device);
                let is_another = self.places.iter().any(|place| place.lost == Some(device));
                self.closed(device);
                // The same one is not tried again before something is different on it.
                if is_another {
                    self.open_cards();
                }
                return;
            }
        };
        self.cards.insert(device, card);
        self.displays.add_card(device);
        news.gpus = true;
        if let Some(place) = self.places.iter_mut().find(|place| place.now == Now::Away(device)) {
            tracing::info!(path = %place.path.display(), ?device, "a GPU is open");
            place.now = Now::Open(device);
            if place.lost == Some(device) {
                self.displays.card_gone(device);
            }
        }
        self.begin(news);
    }

    /// Closes each card that nothing hangs on, some time after the last display has gone from it, and one that is gone itself at
    /// once.
    fn close_unused(&mut self, news: &mut News) {
        let now = now();
        for device in self.cards.keys().copied().filter(|device| *device != MAIN).collect::<Vec<_>>() {
            let is_empty = self.displays.is_empty(device);
            let is_lost = self.places.iter().any(|place| place.lost == Some(device));
            let Some(card) = self.cards.get_mut(&device) else { continue };
            let is_there = !is_lost && !card.is_unfit;
            if !is_empty || card.device.is_none() {
                card.unused = None;
                continue;
            }
            let since = *card.unused.get_or_insert_with(|| {
                let look = |_, _: &mut (), state: &mut State| {
                    with(state, |_, _| ());
                    TimeoutAction::Drop
                };
                if is_there && let Err(error) = self.handle.insert_source(Timer::from_duration(gpus::KEEP), look) {
                    tracing::warn!(%error, "a GPU without a display stays open");
                }
                now
            });
            if !is_there || now >= since + gpus::KEEP {
                self.close(device, news);
            }
        }
    }

    fn close(&mut self, device: DeviceId, news: &mut News) {
        let Some(card) = self.cards.remove(&device) else { return };
        tracing::info!(?device, "a GPU is closed");
        self.displays.drop_card(device);
        self.handle.remove(card.flips);
        for place in self.places.iter_mut().filter(|place| place.now == Now::Open(device)) {
            place.now = Now::Away(device);
        }
        news.gpus = true;
        news.closed.push(device);
        let Card { fd, drawn, device: drm, gbm, renderer, .. } = card;
        let renderer = Moved::new(renderer);
        #[cfg(feature = "test-control")]
        let renderer = renderer.and_then(|renderer| work::trouble::gpu().map(|()| renderer));
        let renderer = renderer.inspect_err(|error| tracing::warn!(%error, "a renderer was closed on the main thread"));
        let closing = Closing { fd, drawn, device: drm, gbm, renderer: renderer.ok() };
        Work::Close(Box::new(closing)).start(device, self.tell.clone());
    }

    /// Nothing is left of a card but the file of the seat, which has it open as well.
    fn closed(&mut self, device: DeviceId) {
        for place in self.places.iter_mut().filter(|place| place.now == Now::Away(device)) {
            place.now = Now::Closed;
            if let Some(file) = place.seat.take() {
                gpus::give_back(&mut self.session, file);
            }
        }
        self.places.retain(|place| place.there || place.now != Now::Closed);
    }

    fn note(&mut self, device: DeviceId, changes: Vec<Change>, took: impl Fn(connector::Handle) -> Duration) {
        for change in changes {
            match change {
                Change::Came(connector) => {
                    if let Some(new) = self.displays.monitor(device, connector) {
                        tracing::info!(name = new.name, identity = ?new.identity, "a display is there");
                        self.report.step(now(), &new.name, What::Probe, took(connector), None);
                    }
                }
                Change::Gone { name, id } => {
                    tracing::info!(name, "a display is gone");
                    self.lost.extend(id.map(|id| (id, now())));
                }
            }
        }
    }

    /// A thread has done its piece of work.
    fn finished(&mut self, on: DeviceId, done: Done, news: &mut News) {
        news.displays |= !matches!(done, Done::Flipped { .. });
        let is_refused = matches!(
            &done,
            Done::Prepared { result: Err(Refusal::Taken), .. }
                | Done::Lit { result: Err(Refusal::Taken), .. }
                | Done::Darkened { result: Err(Refusal::Taken), .. }
                | Done::PutOut { result: Err(Refusal::Taken), .. }
        );
        match done {
            Done::Opened(opened) => {
                process::gpu_is_open();
                self.opened(on, opened, news);
            }
            Done::Closed { is_free } => {
                if !is_free {
                    tracing::error!("something still has a GPU that is closed");
                }
                self.closed(on);
                // Something may have been connected meanwhile.
                self.open_cards();
            }
            Done::Cleared { device, result } => {
                self.home(on, device);
                if let Err(error @ Refusal::Driver(_)) = &result {
                    tracing::error!(%error, "what another session has left on the displays stays");
                }
                let is_taken = matches!(result, Err(Refusal::Taken)) && self.session.is_active();
                let lost = self.displays.cleared(on, result);
                let refusals = self.cards.get_mut(&on).map_or(0, |card| {
                    card.refusals = if is_taken { card.refusals + 1 } else { 0 };
                    card.refusals
                });
                if refusals >= REFUSALS && !self.displays.paused() {
                    self.is_not_ours(on);
                }
                news.presented.extend(lost.into_iter().map(|id| (id, unseen())));
            }
            Done::Freed { result } => {
                if let Err(error) = &result {
                    tracing::error!(%error, "the last picture of another session stays");
                }
                self.displays.freed(on);
            }
            Done::Looked { found, others } => {
                let took: Vec<_> = found.iter().map(|(connector, _, took)| (*connector, *took)).collect();
                let found = found.into_iter().map(|(connector, new, _)| (connector, new)).collect();
                let changes = self.displays.looked(on, found, others);
                self.note(on, changes, |connector| {
                    took.iter().find(|(other, _)| *other == connector).map(|(_, took)| *took).unwrap_or_default()
                });
            }
            Done::Tested { result } => {
                if let Err(error) = &result {
                    tracing::info!(%error, "the driver would not have these displays");
                }
                self.displays.tested(on, result.map_err(|error| error.to_string()));
            }
            Done::Prepared { from, result, took } => self.prepared(on, *from, result, took, news),
            Done::Lit { connector, crtc, compositor, result, took } => {
                self.report.has_set(on, now());
                tracing::info!(?connector, ?took, failed = ?result.as_ref().err(), "a mode was set");
                if let Some(screen) = self.displays.at(on, crtc) {
                    screen.compositor = Some(compositor);
                    let early = screen.early.take();
                    if let Err(error) = &result {
                        screen.flight = None;
                        let error = Some(format!("{}: {error}", screen.did.mode));
                        self.report.step(now(), &screen.info.name, What::Refusal, took, error);
                    }
                    let result = result.map(|picture| {
                        screen.picture = Some(picture);
                        // Only the worker knows whether resetting the connector worked.
                        screen.sunlight.active = None;
                        screen.tint.lit();
                        if let Some(card) = self.cards.get_mut(&on)
                            && card.unrestored.is_some_and(|panel| panel.connector == connector)
                        {
                            card.unrestored = None;
                        }
                    });
                    self.displays.set(on, connector, &result);
                    if let Some((at, sequence)) = early.filter(|_| result.is_ok()) {
                        self.flipped(on, crtc, at, sequence, news);
                    }
                }
            }
            Done::Darkened { connector, crtc, compositor, result, took } => {
                self.report.has_set(on, now());
                tracing::info!(?connector, ?took, failed = ?result.as_ref().err(), "a display was switched off");
                if let Some(screen) = self.displays.at(on, crtc) {
                    screen.compositor = Some(compositor);
                    self.displays.darkened(on, connector, &result);
                }
                self.cards.get_mut(&on).into_iter().for_each(Card::forget_buffers);
            }
            Done::PutOut { result, unrestored } => {
                self.report.has_set(on, now());
                let going = self.cards.get_mut(&on).and_then(|card| {
                    card.unrestored = unrestored.or(card.unrestored);
                    card.going.take()
                });
                let name = going.map(|screen| screen.info.name).unwrap_or_default();
                if let Err(error) = &result {
                    tracing::error!(%error, name, "the last picture of a display that is gone may still be seen");
                }
                self.displays.off(on, &result);
                self.cards.get_mut(&on).into_iter().for_each(Card::forget_buffers);
            }
            Done::Flipped { crtc, compositor, result, took } => {
                self.handed_over(on, crtc, compositor, result, took, news)
            }
        }
        if is_refused {
            self.is_refused(on);
        }
        // It was away when the session went.
        if self.displays.paused() {
            self.let_go();
        }
        self.begin(news);
        self.take_main_again(news);
    }

    /// A thread has given back what it had of a card.
    fn home(&mut self, on: DeviceId, device: Box<DrmDevice>) {
        if let Some(card) = self.cards.get_mut(&on) {
            card.device = Some(device);
        }
    }

    fn prepared(
        &mut self,
        on: DeviceId,
        from: Preparation,
        result: Result<Box<work::Ready>, Refusal>,
        took: Duration,
        news: &mut News,
    ) {
        let Preparation { what, device, .. } = from;
        let Some(card) = self.cards.get_mut(&on) else { return };
        card.device = Some(device);
        let (step, error) = match &result {
            Ok(_) => (What::Preparation, None),
            Err(Refusal::Room) => (What::Room, None),
            Err(error) => (What::Preparation, Some(error.to_string())),
        };
        self.report.step(now(), &what.monitor.name, step, took, error);
        if let Err(Refusal::Room) = result {
            let own = self.displays.lit().filter(|screen| screen.info.device == on);
            news.redraw.extend(own.map(|screen| screen.info.id));
        }
        let mode = result.as_ref().ok().and_then(|ready| what.monitor.modes.get(ready.mode)).copied();
        let result = result.map(|ready| *ready).and_then(|work::Ready { compositor, mode: place, vrr, panel }| {
            let mode = mode.ok_or(Refusal::Taken)?;
            let info = describe(on, &what.monitor, what.id, &mode);
            let planes = Planes::new(&card.gbm, compositor.surface().planes(), &card.formats);
            let mut screen = Screen::new(info, mode, compositor, planes, vrr, what.connector, &card.driver);
            screen.did.hdr = what.monitor.hdr;
            let monitor = &what.monitor;
            screen.repeat = Repeat::new(&card.driver, monitor.builtin, monitor.range, monitor::exact_rate(&mode));
            screen.sunlight.panel = panel;
            Ok((Box::new(screen), place))
        });
        self.displays.prepared(on, what.connector, result);
        self.as_said();
    }

    /// Tells each display when its rate varies, and turns it.
    fn as_said(&mut self) {
        for (screen, when, transform) in self.displays.as_said() {
            screen.vrr.set(when);
            screen.turn(transform);
        }
    }

    /// The compositor of a display is back from the thread that handed its frame over.
    fn handed_over(
        &mut self,
        on: DeviceId,
        crtc: crtc::Handle,
        compositor: Box<work::Compositor>,
        result: Result<Option<(work::Drawn, Option<f32>)>, Refusal>,
        took: Duration,
        news: &mut News,
    ) {
        let stays = self.displays.screens().any(|screen| screen.info.device == on && screen.crtc == crtc);
        let Some(screen) = self.displays.at(on, crtc) else { return };
        screen.compositor = Some(compositor);
        screen.rate_refused();
        screen.call = took;
        let early = screen.early.take();
        let Err(error) = result else {
            if let Ok(Some((picture, white))) = result {
                screen.picture = Some(work::Picture::Drawn(picture));
                screen.sunlight.active = white;
                if white.is_none()
                    && let Some(card) = self.cards.get_mut(&on)
                {
                    card.renderer.forget_pq(screen.info.id);
                }
            }
            if let Some((at, sequence)) = early {
                self.flipped(on, crtc, at, sequence, news);
            }
            return;
        };
        if screen.switching && !matches!(error, Refusal::Old) {
            screen.sunlight.refused();
            if screen.sunlight.active.is_none()
                && let Some(card) = self.cards.get_mut(&on)
            {
                card.renderer.forget_pq(screen.info.id);
            }
        }
        screen.refused();
        let id = screen.info.id;
        match error {
            _ if !stays => {}
            // What is drawn now is drawn under the lock.
            Refusal::Old => {
                news.presented.push((id, unseen()));
                news.redraw.push(id);
            }
            error => {
                let error = error.to_string();
                self.report.step(now(), &screen.info.name, What::Refusal, took, Some(error.clone()));
                news.refused.push((id, error));
                self.is_refused(on);
            }
        }
    }

    /// A GPU is done with a frame.
    fn drawn(&mut self, on: DeviceId, output: OutputId, number: u64, at: Time, news: &mut News) {
        let Some(card) = self.cards.get_mut(&on) else { return };
        let before = card.gpu.drew(at);
        if let Some(screen) = self.displays.screens_mut().find(|screen| screen.info.id == output) {
            screen.finished(number, before, at);
        }
        news.replan = true;
    }

    /// A frame was seen.
    fn flipped(&mut self, on: DeviceId, crtc: crtc::Handle, at: Time, sequence: u64, news: &mut News) {
        let stays = self.displays.screens().any(|screen| screen.info.device == on && screen.crtc == crtc);
        let Some(screen) = self.displays.at(on, crtc) else { return };
        let is_repeat = screen.repeat.landed(at);
        if screen.tint.landed() || is_repeat {
            let output = screen.info.id;
            if std::mem::take(&mut screen.owes) {
                news.redraw.push(output);
            }
            news.replan = true;
            if is_repeat {
                screen.repeated(at);
                self.repeat_soon(output);
            }
            return;
        }
        if screen.compositor.is_none() {
            screen.early = Some((at, sequence));
            return;
        }
        let (switching, clears) = (screen.switching, screen.clears);
        let Some((flight, at)) = screen.landed(at) else { return };
        if !stays {
            return;
        }
        let (output, connector) = (screen.info.id, screen.connector);
        let call = std::mem::take(&mut screen.call);
        if flight.asked_for {
            // Return to the swapchain, or switch the rate, even on a still desktop with animations turned off.
            if switching || clears {
                news.redraw.push(output);
            }
            let period = screen.clock.period();
            self.report.seen(&screen.info.name, flight.began, flight.shown_at, at, period, call);
            let clock = Kind::Vsync | Kind::HwClock | Kind::HwCompletion;
            let kind = if flight.tears { clock - Kind::Vsync } else { clock };
            let made = Some(flight.made(at));
            news.presented.push((output, Presented { at, sequence, kind, seen: true, made }));
            self.repeat_soon(output);
        } else {
            tracing::info!(output = screen.info.name, mode = ?screen.mode, "a display is lit");
            self.report.step(at, &screen.info.name, What::Link, at - flight.began, None);
            self.displays.seen(on, connector);
            news.displays = true;
            news.redraw.push(output);
        }
        self.begin(news);
    }

    /// Waits until the picture of a slow game is to be shown again, if it is.
    fn repeat_soon(&mut self, output: OutputId) {
        if let Some(due) = self.displays.lit_mut(output).and_then(|screen| screen.repeat.due()) {
            self.repeat_at(output, due);
        }
    }

    fn repeat_at(&mut self, output: OutputId, due: Time) {
        let timer = Timer::from_duration(due.since_start().saturating_sub(now().since_start()));
        let again = move |_, _: &mut (), state: &mut State| {
            let is_frame_coming = state.owes_frame(output);
            if let Some(tty) = state.backend::<Tty>() {
                tty.repeat(output, due, is_frame_coming);
            }
            TimeoutAction::Drop
        };
        if let Err(error) = self.handle.insert_source(timer, again) {
            tracing::warn!(%error, "a slow game is shown less evenly");
        }
    }

    fn repeat(&mut self, output: OutputId, due: Time, is_frame_coming: bool) {
        let Some(device) = self.displays.lit_mut(output).map(|screen| screen.info.device) else { return };
        // The kernel would only answer after a mode is set.
        if !self.displays.ours(device) || self.displays.sets_modes(device) {
            return;
        }
        if let (Some(screen), Some(card)) = (self.displays.lit_mut(output), self.cards.get(&device)) {
            screen.show_again(&card.fd, due, is_frame_coming);
        }
    }

    /// Gives each display its colour, where the kernel has nothing of it on its way.
    fn tint(&mut self) {
        let lit: Vec<_> = self.displays.lit().map(|screen| (screen.info.id, screen.info.device)).collect();
        for (output, device) in lit {
            let Some(colour) = self.colours.get(&output) else { continue };
            // The kernel would only answer after a mode is set.
            if !self.displays.ours(device) || self.displays.sets_modes(device) {
                continue;
            }
            if let (Some(screen), Some(card)) = (self.displays.lit_mut(output), self.cards.get(&device)) {
                screen.colour(&card.fd, colour);
            }
        }
    }

    /// A card is gone from the machine, and its displays with it. Says whether it was open, or about to be.
    fn card_goes(&mut self, id: Dev, news: &mut News) -> bool {
        let Some(place) = self.places.iter_mut().find(|place| place.there && place.id == id) else { return false };
        tracing::warn!(path = %place.path.display(), "a GPU is gone");
        place.there = false;
        let (Now::Open(device) | Now::Away(device)) = place.now else {
            self.places.retain(|place| place.there || place.now != Now::Closed);
            return false;
        };
        place.lost = Some(device);
        let changes = self.displays.card_gone(device);
        self.note(device, changes, |_| Duration::ZERO);
        if device == MAIN {
            self.end_soon();
        }
        self.begin(news);
        true
    }

    /// The apps cannot draw any more.
    fn end_soon(&mut self) {
        let end = |_, _: &mut (), state: &mut State| {
            tracing::error!("there was no GPU for {WITHOUT_CARD:?}, so the session ends");
            state.stop();
            TimeoutAction::Drop
        };
        if let Err(error) = self.handle.insert_source(Timer::from_duration(WITHOUT_CARD), end) {
            tracing::error!(%error, "the session goes on without a GPU");
        }
    }

    /// Another session gets the displays.
    fn pause(&mut self, news: &mut News) {
        tracing::info!("the session is not on the seat any more");
        self.displays.pause();
        self.let_go();
        news.replan = true;
    }

    fn let_go(&mut self) {
        for device in self.cards.values_mut().filter_map(|card| card.device.as_mut()).filter(|it| it.is_active()) {
            device.pause();
        }
    }

    /// The displays are this session's again.
    fn resume(&mut self, news: &mut News) {
        tracing::info!("the session is on the seat");
        self.displays.resume();
        self.open_cards();
        self.begin(news);
        self.take_main_again(news);
    }

    /// The user wants to see another terminal. The displays are let go of before the seat hears of it, for it takes them away
    /// first and tells afterwards.
    fn switch(&mut self, to: i32, news: &mut News) {
        if std::fs::read_to_string("/sys/class/tty/tty0/active").is_ok_and(|now| now.trim() == format!("tty{to}")) {
            return;
        }
        if self.go_dark() {
            self.pause(news);
            let look = |_, _: &mut (), state: &mut State| {
                with(state, |tty, news| {
                    if tty.session.is_active() && tty.displays.paused() {
                        tracing::warn!("the terminal was not switched");
                        tty.resume(news);
                    }
                });
                TimeoutAction::Drop
            };
            if let Err(error) = self.handle.insert_source(Timer::from_duration(LEAVES), look) {
                tracing::error!(%error, "nobody looks whether the terminal was switched");
            }
        }
        if let Err(error) = self.session.change_vt(to) {
            tracing::warn!(%error, to, "the terminal cannot be switched");
        }
    }

    /// Switches the displays off that no other session would draw on: those of each card without the text of the terminals.
    /// The last picture of this session would stay on them. A console also needs its panel back in SDR.
    fn go_dark(&mut self) -> bool {
        if self.displays.paused() {
            return false;
        }
        for screen in self.displays.screens_mut().filter(|screen| screen.compositor.is_some()) {
            if let Some(card) = self.cards.get(&screen.info.device) {
                screen.tint.clear(&card.fd, screen.crtc);
            }
        }
        let mut any = false;
        for place in &self.places {
            let Now::Open(device) = place.now else { continue };
            let Some(card) = self.cards.get(&device) else { continue };
            let mut screens = self
                .displays
                .screens()
                .chain(self.displays.departing())
                .chain(card.going.iter())
                .filter(|screen| screen.info.device == device)
                .peekable();
            if screens.peek().is_none() && card.unrestored.is_none() {
                continue;
            }
            let panel = screens
                .find_map(|screen| {
                    (screen.sunlight.active.is_some() || screen.switching).then_some(screen.sunlight.panel).flatten()
                })
                .or(card.unrestored);
            if panel.is_none() && place.has_console() {
                continue;
            }
            // Nothing that waits for another thread is handed over after this.
            if !any {
                self.lock.raise();
            }
            any = true;
            if let Err(error) = trial::go_dark(&card.fd, panel) {
                tracing::error!(%error, path = %place.path.display(), "the last picture of the session stays");
            }
        }
        any
    }
}

/// The seat was given back before this, and the cards are not ours any more. The kernel shows the console again by itself.
impl Drop for Tty {
    fn drop(&mut self) {
        self.let_go();
    }
}

/// Of a frame that nobody sees.
fn unseen() -> Presented {
    Presented { at: now(), sequence: 0, kind: Kind::empty(), seen: false, made: None }
}

impl Backend for Tty {
    fn recall(&mut self, known: &[(OutputId, Identity)]) -> Vec<(OutputId, OutputId)> {
        self.displays.recall(known)
    }

    fn outputs(&self) -> Vec<OutputInfo> {
        let mut lit: Vec<_> = self.displays.known().map(|screen| screen.info.clone()).collect();
        lit.sort_by_key(|info| (!info.builtin, info.id));
        lit
    }

    fn extra_brightness_output(&self) -> Option<OutputId> {
        self.displays.known().find(|screen| screen.sunlight.panel.is_some()).map(|screen| screen.info.id)
    }

    fn set_extra_brightness(&mut self, output: OutputId, nits: Option<f32>) -> bool {
        self.displays
            .screens_mut()
            .find(|screen| screen.info.id == output)
            .is_some_and(|screen| screen.sunlight.request(nits))
    }

    fn extra_brightness_failed(&mut self, output: OutputId) -> Option<bool> {
        let screen = self.displays.screens_mut().find(|screen| screen.info.id == output)?;
        std::mem::take(&mut screen.sunlight.failed).then_some(screen.sunlight.active.is_some())
    }

    fn set_colour(&mut self, output: OutputId, colour: &Arc<Colour>) {
        self.colours.insert(output, colour.clone());
        self.handle.insert_idle(|state| with(state, |_, _| ()));
    }

    fn devices(&self) -> Vec<DeviceId> {
        self.cards.keys().copied().collect()
    }

    fn renderer(&mut self, device: DeviceId) -> Option<&mut Renderer> {
        Some(&mut self.cards.get_mut(&device)?.renderer)
    }

    fn sync_device(&self) -> Option<DrmDeviceFd> {
        Some(self.cards.get(&MAIN)?.drawn.clone())
    }

    fn buffers(&self, device: DeviceId) -> Option<Buffers> {
        Some(gpus::buffers(self.cards.get(&device)?.drawn.clone()))
    }

    fn uploads_apart(&self) -> bool {
        true
    }

    fn gpus(&self) -> Vec<Gpu> {
        let is_integrated = |device| {
            let place = self.places.iter().find(|place| place.now == Now::Open(device));
            place.is_some_and(|place| place.integrated)
        };
        let gpu = |(device, card): (&DeviceId, &Card)| Gpu {
            device: *device,
            node: card.node,
            integrated: is_integrated(*device),
            formats: card.readable.clone(),
            drawn: card.formats.iter().copied().collect(),
        };
        self.cards.iter().map(gpu).collect()
    }

    fn plane(&self, output: OutputId) -> Option<Plane> {
        let screen = self.displays.screens().find(|screen| screen.info.id == output)?;
        Some(Plane { formats: screen.scanout.clone() })
    }

    fn plan(&mut self, wanted: &[Wanted], now: Time) -> Vec<Schedule> {
        let displays = &mut self.displays;
        let scanout = wanted.len() > 1
            && displays.lit().any(|screen| {
                screen.scanning_out() && wanted.iter().any(|frame| frame.fresh && frame.output == screen.info.id)
            });
        let mut job = |wanted: &Wanted| {
            let device = displays.lit_mut(wanted.output)?.info.device;
            let screen = displays.ours(device).then(|| displays.lit_mut(wanted.output)).flatten()?;
            if screen.is_taken() { None } else { screen.job(now, wanted, scanout) }
        };
        let jobs: Vec<_> = wanted.iter().filter_map(&mut job).collect();
        let until = |(device, card): (&DeviceId, &Card)| {
            let own = self.displays.screens().filter(|screen| screen.info.device == *device);
            let until = own.filter_map(|screen| screen.busy_until()).chain(card.gpu.busy_until()).max()?;
            Some((*device, until))
        };
        let busy = Busy { thread: now, devices: self.cards.iter().filter_map(until).collect() };
        latch::plan(now, &busy, &jobs)
    }

    fn submit(&mut self, frame: &Frame) -> Result<Submitted, BackendError> {
        let began = now();
        let (tell, lock) = (self.tell.clone(), self.lock.clone());
        let Self { cards, displays, .. } = self;
        let gone = || BackendError::NoOutput(frame.output);
        let device = displays.lit_mut(frame.output).ok_or_else(gone)?.info.device;
        let Card { renderer, fd, gbm, .. } = cards.get_mut(&device).ok_or_else(gone)?;
        let (away, asking, plain) = (displays.sets_modes(device), displays.at_work(device), displays.plain(device));
        let screen = displays.lit_mut(frame.output).ok_or_else(gone)?;
        if screen.is_taken() {
            screen.owes = true;
            return Ok(Submitted { submission: Submission::Held, counters: Counters::default(), way: Way::Busy });
        }
        if let Some(panel) = screen.sunlight.change() {
            let Some(compositor) = screen.compositor.as_ref() else { return Err(gone()) };
            let white = screen.sunlight.wanted;
            let before = renderer.counters();
            let draw = |target: &mut Dmabuf| match white {
                Some(nits) => renderer.draw_whole_pq(frame, target, screen.info.transform, nits),
                None => renderer.draw_whole(frame, target, screen.info.transform),
            };
            let picture = work::Drawn::new(compositor, fd, gbm, &lock, screen.info.mode(), draw).map_err(|error| {
                screen.sunlight.refused();
                if screen.sunlight.active.is_none() {
                    renderer.forget_pq(frame.output);
                }
                BackendError::Unavailable(error.to_string())
            })?;
            let compositor = screen.compositor.take().ok_or_else(gone)?;
            let flip = work::Flip::Colour { card: fd.clone(), panel, picture, white };
            screen.last = Some(frame.clone());
            screen.switching = true;
            screen.takes_off(began, frame.time, false, Some(true));
            work::flip(device, screen.crtc, compositor, flip, lock, tell);
            let counters = renderer.counters() - before;
            return Ok(Submitted { submission: Submission::Queued, counters, way: Way::without_planes(frame) });
        }
        let Drawn { different, drew, counters, fence, later, way, tears, held, overlaid } =
            match screen.draw(renderer, frame, away, asking, plain) {
                Ok(drawn) => drawn,
                Err(error) => {
                    self.is_refused(device);
                    return Err(error);
                }
            };
        screen.last = Some(frame.clone());
        let failed = |error: &dyn std::fmt::Display| BackendError::Unavailable(error.to_string());
        let output = frame.output;
        for fence in later {
            let reached = move |_: Readiness, _: &mut NoIoDrop<OwnedFd>, state: &mut State| {
                state.redraw(output);
                Ok(PostAction::Remove)
            };
            let source = Generic::new(fence, Interest::READ, calloop::Mode::Level);
            self.handle.insert_source(source, reached).map_err(|error| failed(&error))?;
        }
        if let Some(until) = held {
            if screen.held != held {
                screen.held = held;
                let timer = Timer::from_duration(until.since_start().saturating_sub(began.since_start()));
                let over = move |_, _: &mut (), state: &mut State| {
                    state.redraw(output);
                    TimeoutAction::Drop
                };
                self.handle.insert_source(timer, over).map_err(|error| failed(&error))?;
            }
            return Ok(Submitted { submission: Submission::Held, counters, way });
        }
        if !different {
            screen.shown_at = frame.time;
            screen.held = None;
            if let Some(due) = screen.repeat.left_over(now()) {
                self.repeat_at(output, due);
            }
            if plain {
                self.handle.insert_idle(|state| with(state, |tty, news| tty.begin(news)));
            }
            return Ok(Submitted { submission: Submission::Unchanged, counters, way });
        }
        let number = screen.takes_off(began, frame.time, fence.is_some(), Some(drew));
        tracing::trace!(output = screen.info.name, number, ?counters, "a frame is handed over");
        if let Some(flight) = &mut screen.flight {
            flight.overlaid = overlaid;
        }
        if let Some(fence) = fence {
            let reached = move |_: Readiness, fence: &mut NoIoDrop<OwnedFd>, state: &mut State| {
                let at = fence::reached(fence.as_fd()).unwrap_or_else(now);
                with(state, |tty, news| tty.drawn(device, output, number, at, news));
                Ok(PostAction::Remove)
            };
            let source = Generic::new(fence, Interest::READ, calloop::Mode::Level);
            self.handle.insert_source(source, reached).map_err(|error| failed(&error))?;
        }
        if away {
            if let Some(compositor) = screen.compositor.take() {
                work::flip(device, screen.crtc, compositor, work::Flip::Frame(number), lock, tell);
            }
        } else if let Err(error) = screen.queue(tears) {
            self.is_refused(device);
            return Err(error);
        }
        Ok(Submitted { submission: Submission::Queued, counters, way })
    }

    fn light(&mut self, output: OutputId, frame: Option<&Frame>) {
        let Some(screen) = self.displays.ready(output) else { return };
        let device = screen.info.device;
        let Some(Card { fd, gbm, renderer, gpu, .. }) = self.cards.get_mut(&device) else { return };
        // The next frame is drawn whole and handed over, also when it looks like this one. Nothing says before that what is
        // seen, and the compositor's buffers have what was there before the display went.
        (screen.first, screen.locks) = (None, true);
        if let (Some(frame), Some(compositor)) = (frame, &screen.compositor) {
            let draw = |target: &mut Dmabuf| renderer.draw_whole(frame, target, screen.info.transform);
            let began = now();
            match work::Drawn::new(compositor, fd, gbm, &self.lock, screen.info.mode(), draw) {
                Ok(drawn) => {
                    // Its next frame is as large. Nothing else says what that costs, and with a guess that is too low it would
                    // be drawn into the time of another display's.
                    let done = now();
                    let thread = done - began;
                    let until = done + screen.costs.expected(latch::Kind::Rested).gpu;
                    let reached = move |_: Readiness, fence: &mut NoIoDrop<OwnedFd>, state: &mut State| {
                        let at = fence::reached(fence.as_fd()).unwrap_or_else(now);
                        with(state, |tty, news| {
                            let card = tty.cards.get_mut(&device);
                            card.into_iter().for_each(|card| card.gpu.drew_first(output, at));
                            let screen = tty.displays.screens_mut().find(|screen| screen.info.id == output);
                            let costs = screen.map(|screen| &mut screen.costs);
                            costs.into_iter().for_each(|it| it.note(latch::Kind::Rested, thread, Some(at - done)));
                            news.replan = true;
                        });
                        Ok(PostAction::Remove)
                    };
                    if let Some(fence) = drawn.fence() {
                        let source = Generic::new(fence, Interest::READ, calloop::Mode::Level);
                        match self.handle.insert_source(source, reached) {
                            Ok(_) => gpu.draws_first(output, until),
                            Err(error) => tracing::warn!(%error, "nobody hears when a first picture is drawn"),
                        }
                    } else {
                        screen.costs.note(latch::Kind::Rested, thread, Some(Duration::ZERO));
                    }
                    (screen.first, screen.last) = (Some(drawn), Some(frame.clone()));
                }
                Err(error) => tracing::warn!(%error, output = screen.info.name, "its first picture is black"),
            }
        }
        self.handle.insert_idle(|state| with(state, |tty, news| tty.begin(news)));
    }

    fn lock(&mut self) {
        self.lock.raise();
        self.displays.lock();
        self.displays.screens_mut().for_each(|screen| screen.locks = true);
    }

    fn power(&mut self, output: OutputId, on: bool) {
        self.displays.power(output, on);
        self.handle.insert_idle(|state| with(state, |tty, news| tty.begin(news)));
    }

    fn power_new(&mut self, on: bool) {
        self.displays.power_new(on);
        self.handle.insert_idle(|state| with(state, |tty, news| tty.begin(news)));
    }

    fn set_displays(&mut self, said: &[Display]) {
        if self.displays.set_said(said) {
            self.as_said();
            self.handle.insert_idle(|state| with(state, |tty, news| tty.begin(news)));
        }
    }

    fn offers(&self) -> Vec<Offer> {
        self.displays.offers()
    }

    fn test_displays(&mut self, said: &[Display]) -> Option<Result<(), NotTried>> {
        if self.displays.paused() {
            return Some(Err("another session has the displays".into()));
        }
        self.displays.try_out(said);
        self.handle.insert_idle(|state| with(state, |tty, news| tty.begin(news)));
        None
    }

    fn keeps_to(&self, first: usize) -> Option<Result<(), NotTried>> {
        self.displays.keeps_to(first)
    }

    fn shows(&self, output: OutputId) -> bool {
        self.displays.shows(output)
    }

    fn shows_gone(&self) -> bool {
        self.displays.shows_gone()
    }

    fn brings_more(&self) -> bool {
        self.displays.bring_more()
    }

    fn is_searching(&self) -> bool {
        self.displays.are_searched()
            || self.places.iter().any(|place| place.waits)
            || self.cards.values().any(|card| card.is_unfit)
    }

    fn is_away(&self) -> bool {
        self.displays.paused()
    }

    fn cards(&self) -> Vec<OwnedFd> {
        let shows = |device| self.displays.screens().any(|screen| screen.info.device == device);
        let shown = self.cards.iter().filter(|(device, _)| shows(**device));
        let copy = |(_, card): (_, &Card)| card.fd.as_fd().try_clone_to_owned();
        shown
            .filter_map(|card| copy(card).inspect_err(|error| tracing::warn!(%error, "a card is not left")).ok())
            .collect()
    }

    fn end(&mut self) {
        self.go_dark();
    }

    fn take_powered(&mut self) -> Vec<(OutputId, bool)> {
        self.displays.take_powered()
    }

    fn capture(&mut self, output: OutputId) -> Result<Image, BackendError> {
        let gone = || BackendError::NoOutput(output);
        let screen = self.displays.screens().find(|screen| screen.info.id == output).ok_or_else(gone)?;
        let frame = screen.last.as_ref().ok_or_else(gone)?;
        let renderer = &mut self.cards.get_mut(&screen.info.device).ok_or_else(gone)?.renderer;
        let mut copy = renderer.offscreen(frame.size)?;
        renderer.draw(frame, &mut copy)?;
        Ok(renderer.read(&mut copy)?)
    }

    fn game_display(&self, output: OutputId, drawn_on: Option<DeviceId>) -> (String, String, bool) {
        let screen = self.displays.screens().find(|screen| screen.info.id == output);
        let card = drawn_on.and_then(|device| self.cards.get(&device));
        let place = drawn_on.and_then(|device| self.places.iter().find(|p| p.now == Now::Open(device)));
        let name = place.and_then(|p| p.path.file_name()?.to_str()).unwrap_or_default();
        (card.map(|c| c.driver.clone()).unwrap_or_default(), name.into(), screen.is_some_and(|s| s.tore))
    }

    fn refresh(&self, output: OutputId) -> Refresh {
        let screen = self.displays.screens().find(|screen| screen.info.id == output);
        let refresh = |screen: &Screen| {
            let period = screen.clock.period();
            if screen.varies() { Refresh::variable(period) } else { Refresh::fixed(period) }
        };
        screen.map_or(Refresh::Unknown, |screen| refresh(screen))
    }
}
