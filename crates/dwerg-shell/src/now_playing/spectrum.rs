//! The six bars that move with what plays: how high they are, for every display.

use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use dwerg_services::media::{
    Player,
    capture::{Capture, Source},
    spectrum::{BANDS, Heights, step},
};
use dwerg_ui::gpui::{Context, DisplayId, Entity, EventEmitter, Task};

use super::NowPlaying;
use crate::{look::Look, model::Desktop, sound::Sound};

pub(super) const STEP: Duration = Duration::from_millis(33);
/// How long a player may play before its stream is there. Then all that is heard counts.
const OPENS: Duration = Duration::from_secs(2);
/// After something could not be listened to.
const AGAIN: Duration = Duration::from_secs(1);

/// What a step tells to those that have something to do as well, so that they do not wake up by themselves.
pub(super) enum Beat {
    Step,
    /// The steps have ended.
    Rest,
}

/// How high the bars are.
pub(super) struct Spectrum {
    playing: Entity<NowPlaying>,
    desktop: Entity<Desktop>,
    sound: Entity<Sound>,
    pub bars: Heights,
    /// Where somebody can see them.
    seen: HashSet<DisplayId>,
    /// Whether something plays that somebody sees, and all that goes with it may move.
    pub moves: bool,
    /// Whether they are to move with it.
    listens: bool,
    /// What the player plays into, and since when there is nothing.
    stream: Option<Source>,
    lost: Option<Instant>,
    capture: Option<(Source, Capture)>,
    /// When it may be tried again.
    waits: Option<Instant>,
    steps: Option<Task<()>>,
}

impl EventEmitter<Beat> for Spectrum {}

impl Spectrum {
    pub fn new(
        playing: Entity<NowPlaying>,
        desktop: Entity<Desktop>,
        sound: Entity<Sound>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&playing, |spectrum, _, cx| spectrum.follow(cx)).detach();
        cx.observe(&desktop, |spectrum, _, cx| spectrum.follow(cx)).detach();
        cx.observe(&sound, |spectrum, _, cx| spectrum.follow(cx)).detach();
        cx.observe_global::<Look>(|spectrum, cx| spectrum.follow(cx)).detach();
        Self {
            playing,
            desktop,
            sound,
            bars: [0.; BANDS],
            seen: HashSet::new(),
            moves: false,
            listens: false,
            stream: None,
            lost: None,
            capture: None,
            waits: None,
            steps: None,
        }
    }

    /// Whether [`Beat::Step`] comes.
    pub fn is_stepping(&self) -> bool {
        self.steps.is_some()
    }

    /// Whether they can be seen on a display.
    pub fn see(&mut self, display: DisplayId, is_seen: bool, cx: &mut Context<Self>) {
        if is_seen {
            self.seen.insert(display)
        } else {
            self.seen.remove(&display)
        };
        self.follow(cx);
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let playing = self.playing.read(cx);
        let desktop = self.desktop.read(cx);
        let can_move = Look::of(cx).desktop.time().is_some()
            && self.seen.iter().any(|display| playing.seats.contains_key(display) && !desktop.is_covered(*display, cx));
        let player = playing.current().filter(|player| can_move && player.is_playing());
        let moves = player.is_some();
        if let Some(bars) = playing.bars {
            self.show(if moves { bars } else { [0.; BANDS] }, cx);
        } else {
            self.listen_to(player.cloned(), can_move, cx);
        }
        if std::mem::replace(&mut self.moves, moves) != moves {
            cx.notify();
        }
    }

    /// Has the bars move with a player, or go down.
    fn listen_to(&mut self, player: Option<Player>, can_move: bool, cx: &mut Context<Self>) {
        self.listens = player.is_some();
        if let Some(player) = player {
            let before = self.capture.as_ref().map(|(source, _)| source);
            self.stream = Source::of(&player, self.sound.read(cx).known(), before);
            self.listen();
        } else {
            (self.stream, self.lost, self.capture, self.waits) = (None, None, None, None);
        }
        if self.listens || can_move && self.bars != [0.; BANDS] {
            self.go(cx);
        } else {
            self.rest(cx);
        }
    }

    /// Takes steps until nothing plays and the bars are down.
    fn go(&mut self, cx: &mut Context<Self>) {
        if self.steps.is_some() {
            return;
        }
        self.steps = Some(cx.spawn(async move |spectrum, cx| {
            let mut last = Instant::now();
            loop {
                cx.background_executor().timer(STEP).await;
                let now = Instant::now();
                let since = now.duration_since(std::mem::replace(&mut last, now));
                if spectrum.update(cx, |spectrum, cx| spectrum.step(since, cx)).is_err() {
                    return;
                }
            }
        }));
    }

    fn step(&mut self, since: Duration, cx: &mut Context<Self>) {
        if self.listens {
            self.listen();
        }
        let heard = self.capture.as_ref().and_then(|(_, capture)| capture.heard()).unwrap_or_default();
        if step(&mut self.bars, &heard, since) {
            cx.notify();
        } else if !self.listens {
            return self.rest(cx);
        }
        cx.emit(Beat::Step);
    }

    /// Has them all down, without another step.
    fn rest(&mut self, cx: &mut Context<Self>) {
        self.show([0.; BANDS], cx);
        if self.steps.take().is_some() {
            cx.emit(Beat::Rest);
        }
    }

    /// Listens to the player's stream, or to all there is when it has none.
    fn listen(&mut self) {
        let now = Instant::now();
        let source = match &self.stream {
            Some(stream) => {
                self.lost = None;
                Some(stream.clone())
            }
            None if now.duration_since(*self.lost.get_or_insert(now)) >= OPENS => Some(Source::Everything),
            None => None,
        };
        if self.capture.as_ref().is_some_and(|(_, capture)| capture.heard().is_none()) {
            (self.capture, self.waits) = (None, Some(now + AGAIN));
        }
        if self.capture.as_ref().map(|(source, _)| source) == source.as_ref() {
            return;
        }
        self.capture = None;
        if self.waits.is_some_and(|until| now < until) {
            return;
        }
        self.waits = None;
        let Some(source) = source else { return };
        match Capture::start(&source) {
            Ok(capture) => self.capture = Some((source, capture)),
            Err(error) => {
                tracing::warn!("the bars of what plays do not move: {error}");
                self.waits = Some(now + AGAIN);
            }
        }
    }

    fn show(&mut self, bars: Heights, cx: &mut Context<Self>) {
        if self.bars != bars {
            self.bars = bars;
            cx.notify();
        }
    }
}
