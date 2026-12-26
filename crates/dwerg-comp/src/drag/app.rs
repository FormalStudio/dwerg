//! What one app gives to another with `wl_data_device`. The one under the hand says whether it takes it and what it would do
//! with it, and never keeps the hand waiting: what has not answered yet looks as if it were nothing.

use std::{any::Any, sync::Arc, time::Duration};

use dwerg_anim::{Carry, Curve, Motion, Over, Style};
use dwerg_layout::{Point, WindowId};
use dwerg_settings::keys::Modifiers;
use smithay::{
    input::{
        Seat,
        dnd::{DndAction, DndFocus, GrabType, OfferData, Source},
        pointer::{CursorIcon, CursorImageStatus},
    },
    reexports::wayland_server::{
        Resource,
        backend::ClientId,
        protocol::{wl_data_device_manager::DndAction as Actions, wl_data_source::WlDataSource, wl_surface::WlSurface},
    },
    utils::{IsAlive, SERIAL_COUNTER, Serial},
    wayland::selection::data_device::{WaylandDndGrabHandler, WlOfferData},
};

use super::{
    Drag, Home, Party,
    icon::Icon,
    source::{Dragged, End},
};
use crate::{
    State, TimerId,
    protocols::selection::{self, size_of_names},
    seat::Holder,
};

/// How long an app that the hand comes to can think before what is carried looks as if there were nothing. Until then it looks
/// as it did before, so that nothing blinks between two that take it.
const THINKS: Duration = Duration::from_millis(100);
/// How long one that something was dropped on can hang before it counts as gone.
const TAKES: Duration = Duration::from_secs(10);
/// `BTN_MIDDLE` of `linux/input-event-codes.h`.
const MIDDLE: u32 = 0x112;

/// Something that one app gives to another.
pub(super) struct Parcel {
    source: Arc<Dragged>,
    pub icon: Option<Icon>,
    /// The surface that it began in, and the point that was pressed, in it when that is known and on the desktop.
    pub origin: WlSurface,
    inside: Option<Point>,
    pub pressed: Point,
    over: Option<Target>,
    /// How many bytes of the names of its types each app was told that has answered none of it since. A window that changes
    /// below the hand is told them again and again, and one that does not read would be ended for it.
    told: Vec<(ClientId, usize)>,
    /// What is held down on the keyboard.
    keys: Modifiers,
    verdict: Verdict,
    /// Until a target that does not answer counts as nothing.
    thinks: Option<TimerId>,
}

/// What is under the hand.
struct Target {
    surface: WlSurface,
    at: Point,
    /// None for a drag that has no source and is the app's own affair.
    offer: Option<WlOfferData<Dragged>>,
    /// Whether its app is told.
    hears: bool,
}

/// What a target makes of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Verdict {
    /// There is no target, or nobody knows.
    #[default]
    Nothing,
    /// It has not said.
    Thinks,
    Takes(DndAction),
    Refused,
}

impl Verdict {
    /// What the pointer says of it. The usual action needs no sign.
    fn sign(self) -> CursorIcon {
        match self {
            Self::Refused => CursorIcon::NoDrop,
            Self::Takes(DndAction::Copy) => CursorIcon::Copy,
            Self::Takes(DndAction::Ask) => CursorIcon::DndAsk,
            _ => CursorIcon::Default,
        }
    }
}

/// Something that was dropped and that the target has not said yet to have.
pub(super) struct Given {
    source: Arc<Dragged>,
    offer: WlOfferData<Dragged>,
    /// The window it was dropped on, whose app can be asked whether it is alive.
    window: Option<WindowId>,
    timer: TimerId,
}

impl Parcel {
    fn judge(&self) -> Verdict {
        match &self.over {
            None => Verdict::Nothing,
            Some(Target { offer: None, hears: true, .. }) => Verdict::Nothing,
            Some(Target { offer: None, hears: false, .. }) => Verdict::Refused,
            Some(Target { offer: Some(offer), .. }) if !offer.is_heard() => Verdict::Refused,
            Some(Target { offer: Some(offer), .. }) if !offer.is_answered() => Verdict::Thinks,
            Some(Target { offer: Some(offer), .. }) if offer.validated() => Verdict::Takes(offer.action()),
            Some(_) => Verdict::Refused,
        }
    }
}

/// The action that keys ask for, when both sides can do it, and otherwise what the target would like. Nothing is asked and
/// nothing moved that neither the user nor the target has named.
fn chosen(wish: Option<Actions>, available: Actions, preferred: Actions) -> Actions {
    let single = [Actions::Copy, Actions::Move, Actions::Ask];
    let wishes = wish.into_iter().chain(Some(preferred)).chain(single);
    wishes.into_iter().find(|one| single.contains(one) && available.contains(*one)).unwrap_or(Actions::empty())
}

impl State {
    fn parcel(&self) -> Option<&Parcel> {
        match &self.drag.held.as_ref()?.party {
            Party::App(parcel) => Some(parcel),
            Party::Shell(_) => None,
        }
    }

    fn parcel_mut(&mut self) -> Option<&mut Parcel> {
        match &mut self.drag.held.as_mut()?.party {
            Party::App(parcel) => Some(parcel),
            Party::Shell(_) => None,
        }
    }

    /// Has the hand that went down with a serial carry what an app gives. The source hears at once when it can not. `own` is
    /// that source when it is one of Wayland.
    pub(crate) fn start_app_drag(
        &mut self,
        source: Box<dyn Source>,
        own: Option<&WlDataSource>,
        origin: WlSurface,
        icon: Option<WlSurface>,
        serial: Serial,
    ) {
        let Some((holder, pressed, at)) = self.holder_of(serial, &origin).filter(|_| !self.drags()) else {
            return source.cancel();
        };
        self.press_drags(self.xdg.window(&self.base_of(&origin)));
        if let Some(own) = own {
            self.drag.begin(own);
        }
        let inside = self.surface_corner(&origin).map(|corner| Point::new(pressed.x - corner.x, pressed.y - corner.y));
        let parcel = Parcel {
            source: Arc::new(Dragged::new(source)),
            icon: icon.map(Icon::new),
            origin,
            inside,
            pressed,
            over: None,
            told: Vec::new(),
            keys: self.held_modifiers(),
            verdict: Verdict::Nothing,
            thinks: None,
        };
        let now = self.now();
        let (hand, pace) = self.hand_at(at);
        let mut drag = Drag::new(Party::App(parcel), holder, Carry::hang(now, hand, pace));
        if self.settings.motion.reduced {
            drag.opacity = Motion::at(0.);
            drag.opacity.to(now, 1., Style::new(100, Curve::Linear));
        }
        self.sign(holder, CursorIcon::Default);
        self.lift(drag);
        self.tow();
    }

    /// Has the pointer say what becomes of what it holds. One that holds nothing says what it did before.
    fn sign(&mut self, holder: Holder, icon: CursorIcon) {
        if matches!(holder, Holder::Button(_)) {
            self.set_cursor(CursorImageStatus::Named(icon));
        }
    }

    /// Does something with the target, which is not there meanwhile.
    fn with_target(&mut self, act: impl FnOnce(&mut Self, &mut Target)) {
        let Some(mut target) = self.parcel_mut().and_then(|parcel| parcel.over.take()) else { return };
        act(self, &mut target);
        if let Some(parcel) = self.parcel_mut() {
            parcel.over = Some(target);
        }
    }

    pub(super) fn look_below_parcel(&mut self) {
        let Some(hand) = self.drag.held.as_ref().map(Drag::hand) else { return };
        let Some(source) = self.parcel().map(|parcel| parcel.source.clone()) else { return };
        let types = source.metadata().map(|it| it.mime_types);
        // One of X11 can say after the start what it has.
        let below = self.under(hand).filter(|_| types.as_ref().is_none_or(|types| !types.is_empty()));
        let over = self.parcel().and_then(|parcel| parcel.over.as_ref()).map(|target| (&target.surface, target.at));
        if over == below.as_ref().map(|(surface, at)| (surface, *at)) {
            return;
        }
        let same = over.map(|(surface, _)| surface) == below.as_ref().map(|(surface, _)| surface);
        let seat = self.seats.seat().clone();
        if same {
            let (at, time) = (below.map(|(_, at)| at).unwrap_or_default(), self.input_time());
            return self.with_target(|state, target| {
                target.at = at;
                if target.hears {
                    let Target { surface, offer, .. } = target;
                    DndFocus::motion(surface, state, offer.as_mut(), &seat, (at.x, at.y).into(), time);
                }
            });
        }
        self.leave_target();
        if let Some((surface, at)) = below {
            let hears = match (&types, surface.client()) {
                (Some(types), Some(to)) => self.can_be_told(to.id(), size_of_names(types)),
                _ => source.is_client_local(&surface),
            };
            let (serial, display) = (SERIAL_COUNTER.next_serial(), self.display.clone());
            let offer = if hears {
                DndFocus::enter(&surface, self, &display, source, &seat, (at.x, at.y).into(), &serial)
            } else {
                None
            };
            if let Some(parcel) = self.parcel_mut() {
                parcel.over = Some(Target { surface, at, offer, hears });
            }
        }
        self.look_at_verdict();
    }

    /// Whether an app still gets to hear of what is over it, and counts it.
    fn can_be_told(&mut self, app: ClientId, bytes: usize) -> bool {
        let Some(parcel) = self.parcel_mut() else { return false };
        let at = parcel.told.iter().position(|(told, _)| *told == app).unwrap_or_else(|| {
            parcel.told.push((app, 0));
            parcel.told.len() - 1
        });
        let told = &mut parcel.told[at].1;
        let fits = *told + bytes <= selection::MOST;
        *told += if fits { bytes } else { 0 };
        fits
    }

    /// The hand is not over the target any more, or nothing is carried there.
    fn leave_target(&mut self) {
        let Some(mut target) = self.parcel_mut().and_then(|parcel| parcel.over.take()) else { return };
        let seat = self.seats.seat().clone();
        if target.hears {
            DndFocus::leave(&target.surface, self, target.offer.as_mut(), &seat);
        }
        let answered = target.offer.as_ref().is_some_and(WlOfferData::is_answered);
        if let Some(offer) = target.offer {
            offer.disable();
        }
        let app = target.surface.client().map(|client| client.id());
        if let Some(parcel) = self.parcel_mut() {
            parcel.told.retain(|(told, _)| !answered || Some(told) != app.as_ref());
            parcel.source.accepted(None);
        }
    }

    /// Shows what the target has said, when that is something else than before.
    fn look_at_verdict(&mut self) {
        let Some(parcel) = self.parcel() else { return };
        let verdict = match parcel.judge() {
            // It can be let go everywhere.
            Verdict::Refused if self.towed().is_some() => Verdict::Nothing,
            verdict => verdict,
        };
        if verdict == parcel.verdict {
            return;
        }
        let thinks =
            (verdict == Verdict::Thinks).then(|| self.after(THINKS, |state| state.show_verdict(Verdict::Nothing)));
        let Some(parcel) = self.parcel_mut() else { return };
        parcel.verdict = verdict;
        let before = std::mem::replace(&mut parcel.thinks, thinks);
        if let Some(timer) = before {
            self.cancel(timer);
        }
        if verdict != Verdict::Thinks {
            self.show_verdict(verdict);
        }
    }

    fn show_verdict(&mut self, verdict: Verdict) {
        let now = self.now();
        let Some(drag) = self.drag.held.as_mut().filter(|drag| drag.is_held()) else { return };
        let over = match verdict {
            Verdict::Refused => Over::Refused,
            Verdict::Takes(_) => Over::Place,
            Verdict::Nothing | Verdict::Thinks => Over::Nothing,
        };
        drag.carry.over(now, over);
        let holder = drag.holder;
        self.sign(holder, verdict.sign());
        self.redraw_all();
    }

    /// Has it shown again, for a picture that has only come now.
    pub(super) fn forget_verdict(&mut self) {
        let Some(verdict) = self.parcel().map(|parcel| parcel.verdict) else { return };
        if verdict != Verdict::Thinks {
            self.show_verdict(verdict);
        }
    }

    /// What the apps have said in this turn, and what the user holds down now. A key that goes down or up is another action at
    /// once, also while the hand lies still.
    pub(crate) fn look_at_drag(&mut self) {
        self.look_at_given();
        if self.drag.held.as_ref().is_none_or(|drag| !drag.is_held()) {
            return;
        }
        let keys = self.held_modifiers();
        let Some(parcel) = self.parcel_mut() else { return };
        let others = std::mem::replace(&mut parcel.keys, keys) != keys;
        if !parcel.source.alive() {
            return self.parcel_dissolves();
        }
        if others {
            self.with_target(|state, target| {
                if let Some(offer) = &target.offer {
                    offer.choose_action(state);
                }
            });
        }
        self.look_at_verdict();
    }

    /// The one that began it is gone, and nobody can give it any more.
    fn parcel_dissolves(&mut self) {
        self.set_down_tow(false);
        self.rest_ends();
        self.leave_target();
        let now = self.now();
        let Some(drag) = &mut self.drag.held else { return };
        let (holder, style) = (drag.holder, Style::new(150, Curve::Linear));
        drag.opacity.to(now, 0., style);
        self.sign(holder, CursorIcon::Default);
        self.fly(now + style.duration, Self::end_drag);
    }

    /// The action for what is held down now, of those that both sides can do.
    pub(crate) fn action_for(&self, available: Actions, preferred: Actions) -> Actions {
        let Modifiers { ctrl, shift, alt, .. } = self.held_modifiers();
        let middle = self.drag.held.as_ref().is_some_and(|drag| drag.holder == Holder::Button(MIDDLE));
        let wish = match (ctrl, shift) {
            // A link, which this protocol does not have.
            (true, true) => None,
            (true, false) => Some(Actions::Copy),
            (false, true) => Some(Actions::Move),
            (false, false) => (alt || middle).then_some(Actions::Ask),
        };
        chosen(wish, available, preferred)
    }

    /// The hand let go. False when nobody takes it and it goes back.
    pub(super) fn drop_parcel(&mut self) -> bool {
        if !self.tows() {
            return self.give_parcel();
        }
        let is_taken = self.parcel().is_some_and(|parcel| matches!(parcel.judge(), Verdict::Takes(_)));
        self.set_down_tow(is_taken);
        if !self.give_parcel() {
            // The window stays here, and so nothing goes back.
            if let Some(parcel) = self.parcel() {
                parcel.source.drop_performed();
            }
            self.take_parcel_back();
            let gone = self.fade(0.);
            self.fly(gone, Self::end_drag);
        }
        true
    }

    /// Gives it to the target. False when there is none that takes it.
    fn give_parcel(&mut self) -> bool {
        let Some(parcel) = self.parcel_mut() else { return false };
        let source = parcel.source.clone();
        let takes = |target: &mut Target| match &target.offer {
            Some(offer) => offer.validated(),
            None => target.hears,
        };
        let Some(Target { surface, mut offer, .. }) = parcel.over.take_if(takes) else { return false };
        let seat = self.seats.seat().clone();
        DndFocus::drop(&surface, self, offer.as_mut(), &seat);
        if let Some(offer) = &offer {
            OfferData::drop(offer);
        }
        source.drop_performed();
        DndFocus::leave(&surface, self, offer.as_mut(), &seat);
        if let Some(offer) = offer {
            let window = self.xdg.window(&self.base_of(&surface));
            if let Some(window) = window {
                self.app_owes_answer(window);
            }
            let of = source.clone();
            let timer = self.after(TAKES, move |state| state.look_for_taker(&of));
            self.drag.given.push(Given { source, offer, window, timer });
        }
        self.rest_ends();
        self.use_target(&surface);
        let (now, still) = (self.now(), self.settings.motion.reduced);
        let Some(drag) = &mut self.drag.held else { return true };
        let holder = drag.holder;
        let gone = if still { self.fade(0.) } else { drag.shrink(now, 200) };
        self.sign(holder, CursorIcon::Default);
        self.fly(gone, Self::end_drag);
        true
    }

    /// It is not given to anybody.
    pub(super) fn take_parcel_back(&mut self) {
        self.take_tow_back();
        self.rest_ends();
        self.leave_target();
        let Some(holder) = self.drag.held.as_ref().map(|drag| drag.holder) else { return };
        if let Some(parcel) = self.parcel() {
            parcel.source.cancel();
        }
        self.sign(holder, CursorIcon::Default);
    }

    /// Where the pressed point of the surface is now.
    pub(super) fn home_of_parcel(&self, parcel: &Parcel) -> Home {
        let Some(inside) = parcel.inside else { return Home::At((parcel.pressed.x, parcel.pressed.y)) };
        let corner = self.surface_corner(&parcel.origin);
        corner.map_or(Home::Gone, |corner| Home::At((corner.x + inside.x, corner.y + inside.y)))
    }

    pub(super) fn parcel_ends(&mut self, parcel: Parcel) {
        self.rest_ends();
        if let Some(timer) = parcel.thinks {
            self.cancel(timer);
        }
        if let Some(icon) = parcel.icon {
            self.icon_ends(icon);
        }
    }

    /// Forgets what was taken. What was not after all goes home as long as it can still be seen.
    fn look_at_given(&mut self) {
        let ended = |given: &mut Given| given.source.end().is_some() || !given.source.alive();
        for Given { source, timer, .. } in self.drag.given.extract_if(.., ended).collect::<Vec<_>>() {
            self.cancel(timer);
            let is_seen = self.parcel().is_some_and(|parcel| Arc::ptr_eq(&parcel.source, &source));
            if is_seen && source.end() == Some(End::Cancelled) {
                self.fly_home();
            }
        }
    }

    /// Something was dropped a while ago. An app that lives can take as long as it likes, and one that ends says so.
    fn look_for_taker(&mut self, source: &Arc<Dragged>) {
        let Some(i) = self.drag.given.iter().position(|given| Arc::ptr_eq(&given.source, source)) else { return };
        let Given { offer, window, .. } = self.drag.given.swap_remove(i);
        if window.is_some_and(|window| self.hangs(window)) {
            offer.give_up();
        }
    }
}

impl WaylandDndGrabHandler for State {
    fn dnd_grab(&mut self, origin: &WlSurface, _: &Seat<Self>, serial: Serial) -> Option<GrabType> {
        let (holder, ..) = self.holder_of(serial, origin)?;
        Some(if matches!(holder, Holder::Finger(_)) { GrabType::Touch } else { GrabType::Pointer })
    }

    fn dnd_requested<S: Source>(
        &mut self,
        source: S,
        origin: WlSurface,
        icon: Option<WlSurface>,
        _: Seat<Self>,
        serial: Serial,
        _: GrabType,
    ) {
        let own = (&source as &dyn Any).downcast_ref::<WlDataSource>().cloned();
        self.start_app_drag(Box::new(source), own.as_ref(), origin, icon, serial);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_wins_over_the_target_when_both_sides_can_do_what_it_asks() {
        let (none, copy, r#move, ask) = (Actions::empty(), Actions::Copy, Actions::Move, Actions::Ask);
        let all = copy | r#move | ask;
        for (wish, available, preferred, is) in [
            (None, all, r#move, r#move),
            (None, all, copy, copy),
            (Some(copy), all, r#move, copy),
            (Some(r#move), copy, copy, copy),
            (Some(ask), copy | r#move, r#move, r#move),
            // Nobody has said what to do, and a copy takes nothing away.
            (None, all, none, copy),
            (None, r#move | ask, none, r#move),
            (None, copy, r#move, copy),
            (Some(copy), none, copy, none),
        ] {
            assert_eq!(chosen(wish, available, preferred), is, "{wish:?} of {available:?}, {preferred:?} liked");
        }
    }
}
