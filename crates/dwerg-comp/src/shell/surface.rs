//! Requests of `dwerg_surface_v1`, and of the drag and the input method that are made from it.

use dwerg_layout::Rect;
use dwerg_protocol::server::{
    dwerg_drag_v1::{self, DwergDragV1},
    dwerg_input_method_v1::{self, DwergInputMethodV1},
    dwerg_shell_v1::Role,
    dwerg_surface_v1::{Attach, Curve, Driver, DwergSurfaceV1, Error, Kind, Placement, Reason, Request},
};
use dwerg_scene::Color;
use smithay::{
    reexports::wayland_server::{Client, DataInit, DisplayHandle, Resource, WEnum, backend::ClientId},
    wayland::Dispatch2,
};

use crate::State;

/// A piece of a surface that the compositor places.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    /// What it shows.
    pub kind: Kind,
    /// The point its rectangles count from.
    pub attach: Attach,
    /// The window it belongs to, or 0.
    pub target: u32,
    /// The number that takes it from stop to stop.
    pub driver: Driver,
    /// Which of the shell's own numbers, for [`Driver::Track`].
    pub track: u32,
    /// How much of the picture it shows.
    pub size: (f64, f64),
    /// By rising position, and never empty once it is committed.
    pub stops: Vec<Stop>,
}

/// How a part looks when its driver is at a number.
#[derive(Clone, Debug, PartialEq)]
pub struct Stop {
    /// The number.
    pub at: u32,
    /// Where in the picture the piece begins.
    pub source: (f64, f64),
    /// Where it is drawn.
    pub rect: Rect,
    /// Of its corners.
    pub radius: f64,
    /// How far in from the left and the right edge it goes from nothing to all.
    pub fade: (f64, f64),
    /// 0 to 1.
    pub opacity: f64,
    /// For [`Kind::Solid`].
    pub color: Color,
}

pub struct Object;

fn wrong_role(object: &DwergSurfaceV1, request: &str, role: Role) {
    object.post_error(Error::WrongRole, format!("{request} does not go with {role:?}"));
}

impl Dispatch2<DwergSurfaceV1, State> for Object {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        object: &DwergSurfaceV1,
        request: Request,
        _: &DisplayHandle,
        init: &mut DataInit<'_, State>,
    ) {
        let request = match request {
            Request::Destroy => return state.remove_surface(object),
            Request::GetInputMethod { id } => {
                init.init(id, InputMethodObject);
                let Some(s) = state.shell.of(object) else { return };
                if s.role != Role::Popup {
                    return wrong_role(object, "get_input_method", s.role);
                }
                if std::mem::replace(&mut s.has_input_method, true) {
                    object.post_error(Error::AlreadyConstructed, "it has an input method");
                }
                return;
            }
            Request::StartDrag { id, icon, .. } => {
                let drag = init.init(id, DragObject);
                if state.shell.of(&icon).is_some_and(|icon| icon.role != Role::DragIcon) {
                    return object.post_error(Error::WrongRole, "the icon is not a drag_icon");
                }
                return drag.cancelled();
            }
            other => other,
        };
        let Some(i) = state.shell.surfaces.iter().position(|s| s.object == *object) else { return };
        let s = &mut state.shell.surfaces[i];
        let invalid = |what: &str| object.post_error(Error::InvalidEnum, format!("not a known {what}"));
        match request {
            Request::SetSize { width, height } => {
                if width < 0 || height < 0 {
                    return object.post_error(Error::InvalidSize, "a negative size");
                }
                s.asked = (width, height);
                s.pending.resize = true;
            }
            Request::SetRadius { radius } => {
                if radius < 0. {
                    return object.post_error(Error::InvalidSize, "a negative radius");
                }
                s.pending.radius = Some(radius);
            }
            Request::SetPlacement { placement } => match placement {
                WEnum::Value(Placement::Anchor | Placement::Caret | Placement::Pointer | Placement::Center) => {
                    if s.role != Role::Popup {
                        wrong_role(object, "set_placement", s.role);
                    }
                }
                _ => invalid("placement"),
            },
            Request::SetAnchor { parent, x, y, width, height } => {
                if !matches!(s.role, Role::Popup | Role::BarItem) {
                    return wrong_role(object, "set_anchor", s.role);
                }
                s.anchors.retain(|(p, _)| *p != parent && p.is_alive());
                s.anchors.push((parent, Rect::new(x, y, width, height)));
                state.place_again(i);
                state.redraw_all();
            }
            Request::SetKeyboard { on } => {
                if !matches!(s.role, Role::Panel | Role::Dash | Role::Banner) {
                    return wrong_role(object, "set_keyboard", s.role);
                }
                s.keyboard = on != 0;
                state.refresh_focus();
            }
            Request::ClearParts => s.pending.parts = Some(Vec::new()),
            Request::AddPart { kind, attach, target, driver, track, width, height } => {
                let (WEnum::Value(kind), WEnum::Value(attach), WEnum::Value(driver)) = (kind, attach, driver) else {
                    return invalid("kind, attach or driver");
                };
                if !attaches(s.role, attach) {
                    return object.post_error(Error::InvalidPart, format!("{attach:?} is not for {:?}", s.role));
                }
                let part = Part { kind, attach, target, driver, track, size: (width, height), stops: Vec::new() };
                s.pending.parts.get_or_insert_with(|| s.parts.clone()).push(part);
            }
            Request::AddStop {
                at,
                source_x,
                source_y,
                x,
                y,
                width,
                height,
                radius,
                fade_left,
                fade_right,
                opacity,
                color,
            } => {
                if width < 0. || height < 0. || radius < 0. {
                    return object.post_error(Error::InvalidSize, "a negative length");
                }
                let part = s.pending.parts.as_mut().and_then(|parts| parts.last_mut());
                let Some(part) = part.filter(|part| part.stops.last().is_none_or(|last| last.at < at)) else {
                    return object.post_error(Error::InvalidStop, "no part, or a position that does not rise");
                };
                part.stops.push(Stop {
                    at,
                    source: (source_x, source_y),
                    rect: Rect::new(x, y, width, height),
                    radius,
                    fade: (fade_left, fade_right),
                    opacity,
                    color: Color::from_argb(color),
                });
            }
            Request::SetTrack { track, duration, curve, .. } => {
                let WEnum::Value(Curve::Linear | _) = curve else { return invalid("curve") };
                if duration > 0 {
                    object.arrived(track);
                }
            }
            Request::Open => {
                if !super::opens(s.role) || s.role == Role::Switcher {
                    return wrong_role(object, "open", s.role);
                }
                s.pending.open = true;
            }
            Request::Close => {
                if !super::opens(s.role) || s.role == Role::Switcher {
                    return wrong_role(object, "close", s.role);
                }
                state.set_open(i, false, Reason::Request);
            }
            Request::Ready { serial } => {
                // Nothing sends an update yet.
                if s.update != Some(serial) {
                    return object.post_error(Error::InvalidSerial, "no update had this serial");
                }
                s.pending.ready = Some(serial);
            }
            Request::GetPopup { popup } => {
                let root = s.surface.clone();
                if !state.adopt_popup(&popup, &root) {
                    object.post_error(Error::InvalidPopup, "it has a parent, or was committed already");
                }
            }
            Request::AckConfigure { serial } => {
                if s.sent.as_ref().is_none_or(|sent| !sent.has(serial)) {
                    return object.post_error(Error::InvalidSerial, "no configure had this serial");
                }
                s.acknowledged = true;
            }
            Request::ClearDropTargets | Request::AddDropTarget { .. } => {}
            _ => {}
        }
    }

    fn destroyed(&self, state: &mut State, _: ClientId, object: &DwergSurfaceV1) {
        let lost = state.shell.of(object).map(|s| s.surface.clone());
        if let Some(root) = lost {
            state.shell_surface_lost(&root);
        }
    }
}

fn attaches(role: Role, attach: Attach) -> bool {
    match attach {
        Attach::Surface => role != Role::Labels,
        Attach::NotchLeft | Attach::NotchRight | Attach::NotchBottom => role == Role::BarItem,
        _ => role == Role::Labels,
    }
}

struct DragObject;

impl Dispatch2<DwergDragV1, State> for DragObject {
    fn request(
        &self,
        _: &mut State,
        _: &Client,
        _: &DwergDragV1,
        _: dwerg_drag_v1::Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, State>,
    ) {
    }
}

struct InputMethodObject;

impl Dispatch2<DwergInputMethodV1, State> for InputMethodObject {
    fn request(
        &self,
        _: &mut State,
        _: &Client,
        object: &DwergInputMethodV1,
        request: dwerg_input_method_v1::Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, State>,
    ) {
        if let dwerg_input_method_v1::Request::Commit { .. } = request {
            object.committed(dwerg_input_method_v1::Way::Copied);
        }
    }
}
