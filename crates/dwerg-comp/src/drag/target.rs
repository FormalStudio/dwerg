//! What is under the hand while an app gives something, by the protocol of either kind of app.

use std::sync::Arc;

use dwerg_layout::Point;
use smithay::{
    input::dnd::{DndAction, DndFocus, OfferData},
    reexports::wayland_server::protocol::{
        wl_data_device_manager::DndAction as Actions, wl_data_offer::WlDataOffer, wl_surface::WlSurface,
    },
    utils::SERIAL_COUNTER,
    wayland::selection::data_device::WlOfferData,
    xwayland::xwm::XwmOfferData,
};

use super::source::Dragged;
use crate::State;

pub(super) struct Target {
    pub surface: WlSurface,
    /// Its window, when it is of X11.
    x11: Option<u32>,
    pub at: Point,
    /// None for a drag that has no source and is the app's own affair, and for one between X11 apps.
    pub offer: Option<Offer>,
    /// Whether its app is told.
    pub hears: bool,
    /// Xwayland is to answer before its app is told.
    pub waits: bool,
}

pub(super) enum Offer {
    Wayland(WlOfferData<Dragged>),
    X11(XwmOfferData<Dragged>),
}

impl Target {
    /// Tells an app that something is over it, if it is to hear that.
    pub fn enter(state: &mut State, source: Arc<Dragged>, surface: WlSurface, at: Point, hears: bool) -> Self {
        let x11 = state.x11_number(&surface);
        let mut target = Self { surface, x11, at, offer: None, hears, waits: false };
        if !hears {
            return target;
        }
        if let Some(number) = x11 {
            if state.is_of_x11(&*source) {
                state.x11_drag_enters(number, source, at);
            } else {
                // The window manager asks for what the window takes and waits for that, so not before it is known that
                // Xwayland answers.
                (target.hears, target.waits) = (false, true);
                let surface = target.surface.clone();
                state.after_x11(move |state| state.x11_target_hears(&source, &surface));
            }
        } else {
            let (display, seat, serial) =
                (state.display.clone(), state.seats.seat().clone(), SERIAL_COUNTER.next_serial());
            let offer = DndFocus::enter(&target.surface, state, &display, source, &seat, (at.x, at.y).into(), &serial);
            target.offer = offer.map(Offer::Wayland);
        }
        target
    }

    /// Tells an X11 app that waits for it what is over it.
    pub fn enter_x11(&mut self, state: &mut State, source: Arc<Dragged>) {
        let Some(number) = self.x11.filter(|_| std::mem::take(&mut self.waits)) else { return };
        self.offer = state.x11_drag_enters(number, source, self.at).map(Offer::X11);
        self.hears = self.offer.is_some();
    }

    pub fn moved(&mut self, state: &mut State, at: Point) {
        self.at = at;
        if !self.hears {
            return;
        }
        match (self.x11, &mut self.offer) {
            (Some(number), offer) => state.x11_drag_moves(number, offer.as_mut().and_then(Offer::x11), at),
            (None, offer) => {
                let (seat, time) = (state.seats.seat().clone(), state.input_time());
                let offer = offer.as_mut().and_then(Offer::wayland);
                DndFocus::motion(&self.surface, state, offer, &seat, (at.x, at.y).into(), time);
            }
        }
    }

    pub fn leave(&mut self, state: &mut State) {
        if !self.hears {
            return;
        }
        match (self.x11, &mut self.offer) {
            (Some(number), Some(Offer::X11(offer))) => state.x11_drag_leaves(number, offer),
            (Some(_), _) => state.x11_drag_leaves_x11(),
            (None, offer) => {
                let seat = state.seats.seat().clone();
                DndFocus::leave(&self.surface, state, offer.as_mut().and_then(Offer::wayland), &seat);
            }
        }
    }

    pub fn drop(&mut self, state: &mut State) {
        match (self.x11, &mut self.offer) {
            (Some(number), offer) => state.x11_drag_drops(number, offer.as_mut().and_then(Offer::x11)),
            (None, offer) => {
                let seat = state.seats.seat().clone();
                DndFocus::drop(&self.surface, state, offer.as_mut().and_then(Offer::wayland), &seat);
            }
        }
        match &self.offer {
            Some(Offer::Wayland(offer)) => offer.drop(),
            Some(Offer::X11(offer)) => offer.drop(),
            None => {}
        }
    }
}

impl Offer {
    fn wayland(&mut self) -> Option<&mut WlOfferData<Dragged>> {
        match self {
            Self::Wayland(offer) => Some(offer),
            Self::X11(_) => None,
        }
    }

    fn x11(&mut self) -> Option<&mut XwmOfferData<Dragged>> {
        match self {
            Self::X11(offer) => Some(offer),
            Self::Wayland(_) => None,
        }
    }

    /// The objects that a Wayland app has of it.
    pub fn wl_offers(&self) -> &[WlDataOffer] {
        match self {
            Self::Wayland(offer) => offer.wl_offers(),
            Self::X11(_) => &[],
        }
    }

    pub fn is_heard(&self) -> bool {
        match self {
            Self::Wayland(offer) => offer.is_heard(),
            Self::X11(_) => true,
        }
    }

    pub fn is_answered(&self) -> bool {
        match self {
            Self::Wayland(offer) => offer.is_answered(),
            Self::X11(offer) => offer.is_answered(),
        }
    }

    /// Whether the target takes it.
    pub fn validated(&self) -> bool {
        match self {
            Self::Wayland(offer) => offer.validated(),
            Self::X11(offer) => offer.validated(),
        }
    }

    pub fn action(&self) -> DndAction {
        match self {
            Self::Wayland(offer) => offer.action(),
            Self::X11(offer) => offer.action(),
        }
    }

    /// Has the action be that for what is held down now.
    pub fn choose_action(&self, state: &mut State, source: &Dragged) {
        match self {
            Self::Wayland(offer) => offer.choose_action(state),
            Self::X11(offer) => {
                let chosen = state.action_for(source.actions(), Actions::empty());
                let all = [DndAction::Copy, DndAction::Move, DndAction::Ask];
                if let Some(one) = all.into_iter().find(|one| Actions::from(*one) == chosen) {
                    state.in_x11(|_| offer.choose_action(one));
                }
            }
        }
    }

    pub fn disable(&self) {
        match self {
            Self::Wayland(offer) => offer.disable(),
            Self::X11(offer) => offer.disable(),
        }
    }

    pub fn give_up(&self) {
        match self {
            Self::Wayland(offer) => offer.give_up(),
            Self::X11(offer) => offer.give_up(),
        }
    }
}
