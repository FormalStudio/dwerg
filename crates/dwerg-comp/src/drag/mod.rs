//! What a hand carries across the desktop (`docs/design/drag-and-drop.md`): a thing of the shell's, or what one app gives to
//! another. The compositor puts it under the hand in each frame, so nobody has to commit or answer anything on the way.
//!
//! Smithay's own grab is not used. It would take the pointer or all fingers for itself, know nothing of a pen, and forget the
//! picture as soon as the hand lets go.

mod app;
mod icon;
mod items;
mod rest;
mod shell;
mod source;
mod target;
mod tow;

use std::time::Duration;

use dwerg_anim::{Carry, Curve, Hand, Motion, Pace, Spring, Style, Time, Way};
use dwerg_layout::{Point, Rect};
use smithay::reexports::wayland_server::{DisplayHandle, Resource, protocol::wl_data_source::WlDataSource};

pub(crate) use self::shell::Object;
use self::{app::Parcel, shell::Thing};
use crate::{State, TimerId, seat::Holder, shell::rests_at};

/// How long a thing that has arrived waits for the picture that has it in its place.
const HANDOVER: Duration = Duration::from_millis(100);

/// All that is carried or was given and is not taken yet.
pub(crate) struct Drags {
    /// What is in a hand, or on its way out of it.
    held: Option<Drag>,
    given: Vec<app::Given>,
    /// The sources that a hand has or had. Nothing more can be said of what they give.
    begun: Vec<WlDataSource>,
    rests: rest::Rests,
    tows: tow::Tows,
    items: items::Items,
}

impl Drags {
    pub fn new(display: &DisplayHandle) -> Self {
        let (given, begun, rests) = Default::default();
        let (tows, items) = (tow::Tows::new(display), items::Items::new(display));
        Self { held: None, given, begun, rests, tows, items }
    }

    /// A drag begins with a source, which can have said what is carried.
    fn begin(&mut self, source: &WlDataSource) -> Option<items::Load> {
        self.begun.retain(Resource::is_alive);
        self.begun.push(source.clone());
        self.tows.begin(source);
        self.items.begin(source)
    }
}

/// Whose it is.
enum Party {
    Shell(Thing),
    App(Parcel),
}

enum Phase {
    Held,
    /// Let go over a target, and the shell has not said where it goes.
    Dropped(TimerId),
    /// Let go over an app, which can say for a while where it goes, or as long as the user stays with it.
    Waits(Air),
    Flying(TimerId),
    /// In its place, until the picture there has it.
    Landed(TimerId),
}

/// How long what was dropped hangs in the air.
enum Air {
    Until(TimerId),
    /// Until somebody says something, or the user goes somewhere else.
    Open,
}

impl Phase {
    fn timer(self) -> Option<TimerId> {
        match self {
            Self::Held => None,
            Self::Waits(Air::Until(timer)) => Some(timer),
            Self::Waits(Air::Open) => None,
            Self::Dropped(timer) | Self::Flying(timer) | Self::Landed(timer) => Some(timer),
        }
    }
}

fn middle(rect: Rect) -> (f64, f64) {
    (rect.x + rect.width / 2., rect.y + rect.height / 2.)
}

/// Where a thing goes back to.
enum Home {
    At((f64, f64)),
    /// The place cannot be seen.
    Hidden((f64, f64)),
    /// The place is no more.
    Gone,
}

struct Drag {
    party: Party,
    holder: Holder,
    /// Its places are of the middle of a thing of the shell's, and of the point by which the picture of an app hangs.
    carry: Carry,
    /// Its size as a share of what the hand gives it, so that it fits where it is set down.
    fit: Motion,
    opacity: Motion,
    phase: Phase,
}

impl Drag {
    fn new(party: Party, holder: Holder, carry: Carry) -> Self {
        Self { party, holder, carry, fit: Motion::at(1.), opacity: Motion::at(1.), phase: Phase::Held }
    }

    fn is_held(&self) -> bool {
        matches!(self.phase, Phase::Held)
    }

    fn hand(&self) -> Point {
        let (x, y) = self.carry.hand().position();
        Point::new(x, y)
    }

    /// Has it get whole again. It can have begun to go into the place it was dropped on.
    fn regain(&mut self, now: Time) {
        self.opacity.pull(now, 1., Spring::MOVE);
        self.fit.pull(now, 1., Spring::MOVE);
    }

    /// Has it go into nothing, and says when it has.
    fn shrink(&mut self, now: Time, ms: u32) -> Time {
        let style = Style::new(ms, Curve::EaseOutQuad);
        self.opacity.to(now, 0., style);
        self.fit.to(now, 0.3, style);
        now + style.duration
    }
}

impl State {
    /// Has a hand carry something from now on. What it holds has to be known before, as nothing hears of that hand any more
    /// but an X11 app that drags by itself.
    fn lift(&mut self, drag: Drag) {
        let holder = drag.holder;
        self.cancel_drag();
        self.end_drag();
        self.drag.held = Some(drag);
        if self.x11_drags() {
            self.refresh_pointer();
        } else {
            self.take_hand(holder);
        }
        self.redraw_all();
    }

    /// The hand at a point, and the pace of what it carries.
    fn hand_at(&self, at: Point) -> (Hand, Pace) {
        let pace = if self.settings.motion.reduced { Pace::OFF } else { Pace::default() };
        (Hand::at(self.now(), at.x, at.y), pace)
    }

    /// Whether something is held, so that no surface hears of the pointer.
    pub(crate) fn drags(&self) -> bool {
        self.drag.held.as_ref().is_some_and(|drag| matches!(drag.phase, Phase::Held | Phase::Dropped(_)))
    }

    /// Whether this button or finger holds something.
    pub(crate) fn holds(&self, holder: Holder) -> bool {
        self.drag.held.as_ref().is_some_and(|drag| drag.holder == holder && drag.is_held())
    }

    /// Whether what is held comes from an X11 app, which goes on hearing of the hand.
    pub(crate) fn x11_drags(&self) -> bool {
        let held = self.drag.held.as_ref().filter(|drag| drag.is_held());
        held.and_then(Drag::parcel).is_some_and(|parcel| parcel.of_x11)
    }

    /// Whether a button of the pointer holds something.
    pub(crate) fn pointer_holds(&self) -> bool {
        self.drag.held.as_ref().is_some_and(|drag| matches!(drag.holder, Holder::Button(_)))
    }

    /// Where the hand is that holds something.
    pub(crate) fn object_held_at(&self) -> Option<Point> {
        self.drag.held.as_ref().filter(|drag| drag.is_held()).map(Drag::hand)
    }

    /// The hand went somewhere else.
    pub(crate) fn drag_moved(&mut self, to: Point) {
        let now = self.now();
        if let Some(drag) = self.drag.held.as_mut().filter(|drag| drag.is_held()) {
            drag.carry.moved(now, to.x, to.y);
            self.refresh_pointer();
            self.redraw_all();
        }
    }

    /// Tells whoever is below the hand, when that is somebody else than before or somewhere else in it.
    pub(crate) fn look_below_drag(&mut self) {
        match self.drag.held.as_ref().filter(|drag| drag.is_held()) {
            Some(Drag { party: Party::Shell(_), .. }) => self.look_below_thing(),
            Some(Drag { party: Party::App(_), .. }) => {
                self.look_for_rest();
                self.look_below_parcel();
            }
            None => {}
        }
    }

    /// The button or the finger that held it was lifted.
    pub(crate) fn drop_drag(&mut self) {
        let is_taken = match self.drag.held.as_ref().map(|drag| &drag.party) {
            Some(Party::Shell(_)) => self.drop_thing(),
            Some(Party::App(_)) => self.drop_parcel(),
            None => return,
        };
        if !is_taken {
            self.cancel_drag();
        }
    }

    /// Ends a drag before the drop. False when nothing is held.
    pub(crate) fn cancel_drag(&mut self) -> bool {
        match self.drag.held.as_ref().filter(|drag| drag.is_held()).map(|drag| &drag.party) {
            Some(Party::Shell(thing)) => thing.cancelled(),
            Some(Party::App(_)) => self.take_parcel_back(),
            None => return false,
        }
        self.fly_home();
        true
    }

    /// Lets it go to where it came from.
    fn fly_home(&mut self) {
        if self.items_go_home() {
            return;
        }
        let (home, then): (_, fn(&mut Self)) = match self.drag.held.as_ref().map(|drag| &drag.party) {
            Some(Party::Shell(thing)) => (self.home_of_thing(thing), Self::land),
            // No app says when it has drawn the original again, so nothing waits for that.
            Some(Party::App(parcel)) => (self.home_of_parcel(parcel), Self::end_drag),
            None => return,
        };
        let now = self.now();
        let still = self.settings.motion.reduced;
        let Some(drag) = &mut self.drag.held else { return };
        if still {
            return match home {
                Home::At(to) if matches!(drag.party, Party::Shell(_)) => self.fade_over(to, 1., then),
                _ => {
                    let gone = self.fade(0.);
                    self.fly(gone, Self::end_drag);
                }
            };
        }
        if let Home::At(to) | Home::Hidden(to) = home {
            drag.carry.release(now, Way::Home, &[to]);
        }
        if let Home::At(_) = home {
            drag.regain(now);
            drag.pictures_mut().iter_mut().for_each(|picture| picture.is_itself(now));
            let carry = drag.carry;
            self.fly(rests_at(now, |time| carry.has_landed(0, time)), then);
        } else {
            let gone = drag.shrink(now, 240);
            self.fly(gone, Self::end_drag);
        }
    }

    /// Lets it go. `then` is done at `until`.
    fn fly(&mut self, until: Time, then: impl FnOnce(&mut Self) + 'static) {
        let timer = self.at(until, then);
        self.enter_phase(Phase::Flying(timer));
        self.refresh_pointer();
        self.redraw_all();
    }

    fn enter_phase(&mut self, phase: Phase) {
        let Some(drag) = &mut self.drag.held else { return };
        if let Some(timer) = std::mem::replace(&mut drag.phase, phase).timer() {
            self.cancel(timer);
        }
    }

    /// The way without motion: it goes out where it is, and comes in at its place and in the size it has there.
    fn fade_over(&mut self, to: (f64, f64), fit: f64, then: fn(&mut Self)) {
        let gone = self.fade(0.);
        self.fly(gone, move |state| {
            let now = state.now();
            if let Some(drag) = &mut state.drag.held {
                drag.carry.release(now, Way::SetDown, &[to]);
                drag.fit.jump(fit);
            }
            let there = state.fade(1.);
            state.fly(there, then);
        });
    }

    /// Sets the opacity of what is carried, and says when it has it.
    fn fade(&mut self, to: f64) -> Time {
        let now = self.now();
        let Some(drag) = &mut self.drag.held else { return now };
        drag.opacity.to(now, to, Style::new(100, Curve::Linear));
        let opacity = drag.opacity;
        rests_at(now, |time| opacity.is_settled(time))
    }

    /// Whatever is carried is gone at once.
    pub(crate) fn end_drag(&mut self) {
        let Some(drag) = self.drag.held.take() else { return };
        let has_landed = matches!(drag.phase, Phase::Landed(_));
        if let Some(timer) = drag.phase.timer() {
            self.cancel(timer);
        }
        match drag.party {
            Party::Shell(thing) => self.thing_ends(thing, has_landed),
            Party::App(parcel) => self.parcel_ends(parcel, has_landed),
        }
        self.refresh_pointer();
        self.redraw_all();
    }

    /// Puts what is carried where it is at the time a frame shows, so that nothing is between the hand and it. True while
    /// the next frame has it somewhere else.
    pub(crate) fn pose_drag(&mut self, time: Time) -> bool {
        let Some(drag) = &self.drag.held else { return false };
        let (fit, opacity) = (drag.fit.sample(time).value, drag.opacity.sample(time).value * drag.carry.opacity(time));
        let still = drag.carry.is_settled(time) && drag.fit.is_settled(time) && drag.opacity.is_settled(time);
        match drag.party {
            Party::Shell(_) => {
                let sheet = drag.carry.sheet(0, time);
                let Some(on) = self.output_at(Point::new(sheet.x, sheet.y)) else { return false };
                self.pose_thing(on, sheet, fit, opacity);
                !still
            }
            Party::App(_) => !(self.pose_pictures(time, fit, opacity) && still),
        }
    }
}
