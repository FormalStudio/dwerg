//! A border that is pulled. The windows it is of get one size and no other until all have answered, and what the screen
//! shows is from one moment: the picture of an app that was faster waits for the others ([`Together`]).

use std::{collections::BTreeMap, time::Duration};

use dwerg_layout::{Command, Edges, Point, Rect, Size, Together, WindowId};
use smithay::{
    reexports::wayland_server::{Client, Resource, protocol::wl_surface::WlSurface},
    wayland::compositor::{Barrier, add_blocker},
};

use crate::{State, TimerId, desktop::Seen};

/// No side of a window is made shorter than this, whatever it says it can be.
const LEAST: f64 = 32.;

/// How many commits wait behind an answer. An app that goes on drawing without a pause does not wait for its neighbours, or
/// it would soon have more commits waiting than a client may.
const MOST_BEHIND: usize = 100;

type Places = BTreeMap<WindowId, Rect>;

pub(super) struct Pull {
    window: WindowId,
    pub sides: Edges,
    /// From the hand to the corner of the window that it pulls.
    by: Point,
    /// Where a window was that has no neighbours at its border.
    alone: Option<Rect>,
    together: Together,
    /// Where the windows are with the border where the screen has it, and where they were asked to be last.
    shown: Places,
    asked: (Point, Places),
    /// The sizes they were told.
    told: BTreeMap<WindowId, Size>,
    /// Answers that nobody has seen yet.
    held: Vec<Answer>,
    timer: Option<TimerId>,
    /// Until the hand pauses, scale the last picture without making the client redraw at intermediate sizes.
    preview_until: Option<Duration>,
    /// The hand went on since the last frame.
    moved: bool,
    /// The hand has let go.
    pub(super) ends: bool,
}

struct Answer {
    window: WindowId,
    client: Client,
    barrier: Barrier,
    /// The wait for its buffer, if there is one.
    wait: Option<u64>,
    /// The buffer is ready.
    ready: bool,
    /// Commits that came after it and wait behind it.
    behind: usize,
}

/// The corner that is pulled by these sides.
fn corner(rect: Rect, sides: Edges) -> Point {
    let x = if sides.left { rect.x } else { rect.x + rect.width };
    let y = if sides.top { rect.y } else { rect.y + rect.height };
    Point::new(x, y)
}

/// A window in another size, with the sides where they are that are not pulled.
fn sized(rect: Rect, sides: Edges, size: Size) -> Rect {
    let x = if sides.left { rect.x + rect.width - size.width } else { rect.x };
    let y = if sides.top { rect.y + rect.height - size.height } else { rect.y };
    Rect::new(x, y, size.width, size.height)
}

impl Pull {
    fn has(&self, window: WindowId) -> bool {
        self.told.contains_key(&window)
    }

    /// Where the corner belongs with the hand there. It goes only the ways that are pulled.
    fn corner_for(&self, hand: Point) -> Point {
        let (Edges { left, right, top, bottom }, still) = (self.sides, self.asked.0);
        let x = if left || right { (hand.x + self.by.x).round() } else { still.x };
        let y = if top || bottom { (hand.y + self.by.y).round() } else { still.y };
        Point::new(x, y)
    }
}

impl State {
    /// The hand takes a border. False when there is none that can be pulled.
    pub(super) fn begin_pull(&mut self, window: WindowId, sides: Edges, from: Point) -> bool {
        self.finish_pull();
        let layout = self.desktop.layout();
        let Some((rect, state)) = layout.window(window).map(|window| (window.rect, window.state)) else { return false };
        let placed = layout.is_placed(window);
        let windows = if placed { layout.pulled(window, sides) } else { vec![window] };
        if state.maximized || windows.is_empty() {
            return false;
        }
        let places = self.places_of(&windows);
        let at = corner(rect, sides);
        self.wm.late.remove(&window);
        self.keep_corner(window, sides.left, sides.top);
        self.wm.pull = Some(Pull {
            window,
            sides,
            by: Point::new(at.x - from.x, at.y - from.y),
            alone: (!placed).then_some(rect),
            together: Together::new(windows, at),
            shown: places.clone(),
            told: places.iter().map(|(id, rect)| (*id, rect.size())).collect(),
            asked: (at, places),
            held: Vec::new(),
            timer: None,
            preview_until: None,
            moved: false,
            ends: false,
        });
        true
    }

    fn places_of(&self, windows: &[WindowId]) -> Places {
        let layout = self.desktop.layout();
        windows.iter().filter_map(|id| Some((*id, layout.window(*id)?.rect))).collect()
    }

    /// The size that a window at a pulled border was told last. The layout may be ahead of that.
    pub(crate) fn pulled_size(&self, window: WindowId) -> Option<Size> {
        self.wm.pull.as_ref()?.told.get(&window).copied()
    }

    /// The hand went somewhere else. That is looked at with the next frame, for a mouse says it several times before.
    pub(super) fn pull_to(&mut self, hand: Point) {
        let Some(pull) = &mut self.wm.pull else { return };
        pull.together.pull(pull.corner_for(hand));
        pull.moved = true;
        self.redraw_all();
    }

    pub(super) fn scale_pull(&mut self, scale: f64) {
        let Some(pull) = &self.wm.pull else { return };
        let Some(from) = pull.alone else { return };
        let sign = if pull.sides.left { -1. } else { 1. };
        self.pull_to(Point::new(sign * from.width * (scale - 1.), 0.));
    }

    /// A frame is about to be drawn, with the border where the hand is now.
    pub(crate) fn pull_with_frame(&mut self) {
        if self.wm.pull.as_ref().is_some_and(|pull| pull.moved) {
            self.pull_on();
        }
    }

    /// The hand has let go. The windows go on until they have the last size.
    pub(super) fn end_pull(&mut self) {
        if let Some(pull) = &mut self.wm.pull {
            pull.ends = true;
        }
        self.pull_on();
    }

    /// Does what is to be done by now.
    fn pull_on(&mut self) {
        loop {
            let now = self.now().since_start();
            let Some(pull) = &mut self.wm.pull else { return };
            // Steam reallocates its large X11 buffers on every configure. Keep a single border
            // under the pointer and send the real size on a pause or release.
            if pull.moved && pull.told.len() == 1 && self.xdg.steam_main(pull.window) {
                pull.preview_until = Some(now + Duration::from_millis(80));
            }
            if pull.ends || pull.preview_until.is_some_and(|until| now >= until) {
                pull.preview_until = None;
            }
            pull.moved = false;
            // Xwayland has another round trip before the new picture reaches us.
            if self.xdg.x11_window(pull.window).is_some() {
                pull.together.follow_hand();
            }
            let ask = if pull.preview_until.is_some() { Vec::new() } else { pull.together.next(now) };
            let (asked, shown) = (pull.together.asked(), pull.together.shown());
            if shown == pull.asked.0 {
                pull.shown.clone_from(&pull.asked.1);
            }
            if asked != pull.asked.0 {
                self.pull_layout(asked);
                let Some(pull) = &mut self.wm.pull else { return };
                if shown == asked {
                    pull.shown.clone_from(&pull.asked.1);
                }
            }
            self.show_answers();
            self.show_pull();
            if ask.is_empty() {
                break;
            }
            for (window, _) in ask {
                self.ask_for_size(window);
            }
        }
        let Some(pull) = &mut self.wm.pull else { return };
        let (before, due) = (pull.timer.take(), pull.preview_until.or_else(|| pull.together.due()));
        let done = pull.ends && due.is_none() && pull.together.shown() == pull.together.asked();
        if let Some(before) = before {
            self.cancel(before);
        }
        if done {
            return self.finish_pull();
        }
        let timer = due.map(|due| self.at(dwerg_anim::Time::ZERO + due, Self::pull_on));
        if let Some(pull) = &mut self.wm.pull {
            pull.timer = timer;
        }
    }

    /// Where the hand is with the border where it has got to with the hand there, which is not past what the windows can be.
    pub(super) fn hand_at_border(&self, hand: Point) -> Point {
        let Some(pull) = &self.wm.pull else { return hand };
        let (window, sides, to) = (pull.window, pull.sides, pull.corner_for(hand));
        let rect = match pull.alone {
            Some(from) => Some(self.pulled_alone(window, sides, from, to)),
            None => {
                let layout = self.desktop.layout().imagine(Command::Pull { window, sides, to });
                layout.window(window).map(|window| window.rect)
            }
        };
        let at = rect.map_or(to, |rect| corner(rect, sides));
        let (across, down) = (sides.left || sides.right, sides.top || sides.bottom);
        Point::new(if across { at.x - pull.by.x } else { hand.x }, if down { at.y - pull.by.y } else { hand.y })
    }

    /// Ends the pull with the border where the hand has it, whatever the windows have answered by now.
    pub(super) fn pull_to_the_end(&mut self) {
        let Some(pull) = &self.wm.pull else { return };
        let to = pull.together.wanted();
        if to != pull.asked.0 {
            let windows: Vec<_> = pull.told.keys().copied().collect();
            self.pull_layout(to);
            windows.into_iter().for_each(|window| self.ask_for_size(window));
        }
        self.finish_pull();
    }

    /// Has the layout put the border somewhere, and remembers where that puts the windows.
    fn pull_layout(&mut self, to: Point) {
        let Some(pull) = &self.wm.pull else { return };
        let (window, sides, alone) = (pull.window, pull.sides, pull.alone);
        match alone {
            Some(from) => {
                // One that stays in the middle of another one grows at both sides.
                let is_attached = self.desktop.layout().attached_to(window).is_some();
                let was = corner(from, sides);
                let twice = Point::new(2. * to.x - was.x, 2. * to.y - was.y);
                let rect = self.pulled_alone(window, sides, from, if is_attached { twice } else { to });
                self.apply(Command::SetRect { window, rect });
            }
            None => self.apply(Command::Pull { window, sides, to }),
        }
        let Some(windows) = self.wm.pull.as_ref().map(|pull| pull.told.keys().copied().collect::<Vec<_>>()) else {
            return;
        };
        let places = self.places_of(&windows);
        if let Some(pull) = &mut self.wm.pull {
            pull.asked = (to, places);
        }
    }

    fn pulled_alone(&self, window: WindowId, sides: Edges, from: Rect, to: Point) -> Rect {
        let layout = self.desktop.layout();
        let Some(limits) = layout.window(window).map(|window| (window.min_size, window.max_size)) else { return from };
        let output = self.window_output(window);
        let top = output.and_then(|output| layout.work_area(output)).map_or(f64::MIN, |area| area.y);
        let most = limits.1.unwrap_or(Size::new(f64::INFINITY, f64::INFINITY));
        let width = if sides.left { from.x + from.width - to.x } else { to.x - from.x };
        let height = if sides.top { from.y + from.height - to.y.max(top) } else { to.y - from.y };
        let width = if sides.left || sides.right { width } else { from.width };
        let height = if sides.top || sides.bottom { height } else { from.height };
        if let Some(rect) = self.player_size(window, from, sides, width, height) {
            return rect;
        }
        let width = width.min(most.width).max(limits.0.width).max(LEAST);
        let height = height.min(most.height).max(limits.0.height).max(LEAST);
        sized(from, sides, Size::new(width, height))
    }

    fn ask_for_size(&mut self, window: WindowId) {
        let Some(pull) = &mut self.wm.pull else { return };
        let Some(size) = pull.asked.1.get(&window).map(|rect| rect.size()) else { return };
        pull.told.insert(window, size);
        self.window_placed(window);
        if !self.xdg.owes_size(window) {
            // It has that size already, so there is nothing to answer.
            let now = self.now().since_start();
            if let Some(pull) = &mut self.wm.pull {
                pull.together.answered(window, now);
            }
        }
    }

    /// Holds back the commit of a window that has answered its size, until the others have as well. `wait` is what holds it
    /// back for its buffer.
    pub(crate) fn hold_for_border(&mut self, surface: &WlSurface, wait: Option<u64>) {
        let Some(pull) = &mut self.wm.pull else { return };
        let window = self.xdg.window(surface);
        if let Some(answer) = pull.held.iter_mut().find(|answer| Some(answer.window) == window) {
            answer.behind += 1;
            if answer.behind == MOST_BEHIND {
                let window = answer.window;
                // Not now: the transaction of this commit is still being made.
                self.handle.insert_idle(move |state| state.answer_waits_no_more(window));
            }
            return;
        }
        let window = window.filter(|window| pull.together.owes(*window));
        let Some((window, client)) = window.filter(|window| self.xdg.answers(*window)).zip(surface.client()) else {
            return;
        };
        let barrier = Barrier::new(false);
        add_blocker(surface, barrier.clone());
        if let Some(pull) = &mut self.wm.pull {
            pull.held.push(Answer { window, client, barrier, wait, ready: false, behind: 0 });
        }
        if wait.is_none() {
            // Not now: the commit does not count yet.
            self.handle.insert_idle(move |state| state.size_answered(window));
        }
    }

    /// What a commit waited for is ready.
    pub(crate) fn border_buffer_ready(&mut self, wait: u64) {
        let mut held = self.wm.pull.iter().flat_map(|pull| &pull.held);
        if let Some(answer) = held.find(|answer| answer.wait == Some(wait)) {
            let window = answer.window;
            self.size_answered(window);
        }
    }

    fn size_answered(&mut self, window: WindowId) {
        let now = self.now().since_start();
        let Some(pull) = &mut self.wm.pull else { return };
        pull.held.iter_mut().filter(|answer| answer.window == window).for_each(|answer| answer.ready = true);
        let took = pull.together.answered(window, now);
        #[cfg(feature = "test-control")]
        self.wm.answers.extend(took.map(|took| (window, took)));
        if took.is_some() {
            self.pull_on();
        }
    }

    /// Lets the answers count that are not ahead of the others.
    fn show_answers(&mut self) {
        let Some(pull) = &mut self.wm.pull else { return };
        let counts = |answer: &mut Answer| answer.ready && !pull.together.is_early(answer.window);
        let answers: Vec<_> = pull.held.extract_if(.., counts).collect();
        self.let_count(answers);
    }

    fn let_count(&mut self, answers: Vec<Answer>) {
        answers.iter().for_each(|answer| answer.barrier.signal());
        for answer in answers {
            self.apply_ready(&answer.client);
        }
    }

    /// Lays the windows out as the screen is to have them. One without a picture for that is stretched.
    fn show_pull(&mut self) {
        let Some(pull) = &self.wm.pull else { return };
        let seen = |(window, rect): (&WindowId, &Rect)| {
            let picture = self.window_geometry(*window)?.size();
            let fits = pull.together.fits(*window);
            // An app may take another size than it was asked for: a terminal has whole rows.
            let rect = if fits && pull.alone.is_some() { sized(*rect, pull.sides, picture) } else { *rect };
            Some((*window, Seen { rect, picture: (!fits).then_some(picture) }))
        };
        let windows = pull.shown.iter().filter_map(seen).collect();
        self.show_windows_at(windows);
    }

    /// Ends the pull where the windows are now.
    pub(super) fn finish_pull(&mut self) {
        let Some(pull) = self.wm.pull.take() else { return };
        if let Some(timer) = pull.timer {
            self.cancel(timer);
        }
        self.let_count(pull.held);
        for window in pull.told.keys() {
            let picture = self.window_geometry(*window).map(Rect::size);
            self.desktop.stretch(*window, picture.filter(|_| self.xdg.owes_size(*window)));
        }
        self.show_windows_at(BTreeMap::new());
        if let (Some(_), Some(rect)) = (pull.alone, pull.asked.1.get(&pull.window)) {
            let picture = self.window_geometry(pull.window).map(Rect::size);
            if self.xdg.owes_size(pull.window) {
                self.wm.late.insert(pull.window, pull.sides);
            } else if let Some(picture) = picture {
                let rect = sized(*rect, pull.sides, picture);
                self.apply(Command::SetRect { window: pull.window, rect });
            }
        }
        self.apply(Command::EndPull);
        for window in pull.told.into_keys() {
            self.window_placed(window);
        }
        self.fit_videos();
        self.window_put(pull.window);
    }

    /// A window that may choose its size has answered with one. When its border was let go before that, the other sides stay
    /// where they are.
    pub(crate) fn answered_late(&mut self, window: WindowId, size: Size) {
        let rect = self.desktop.layout().window(window).map(|window| window.rect);
        match self.wm.late.remove(&window).zip(rect) {
            Some((sides, rect)) => {
                self.apply(Command::SetRect { window, rect: sized(rect, sides, size) });
                self.window_put(window);
            }
            None => self.resized(window, size),
        }
    }

    /// A window is gone. The others are not kept waiting for it.
    pub(super) fn leave_pull(&mut self, window: WindowId) {
        let Some(pull) = self.wm.pull.as_mut().filter(|pull| pull.has(window)) else { return };
        if pull.window == window {
            return self.finish_pull();
        }
        pull.together.remove(window);
        pull.told.remove(&window);
        self.answer_waits_no_more(window);
        self.pull_on();
    }

    fn answer_waits_no_more(&mut self, window: WindowId) {
        let Some(pull) = &mut self.wm.pull else { return };
        let answers = pull.held.extract_if(.., |answer| answer.window == window).collect();
        self.let_count(answers);
    }
}
