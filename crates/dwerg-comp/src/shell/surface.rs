//! Requests of `dwerg_surface_v1`.

use dwerg_layout::{Point, Rect};
use dwerg_protocol::server::{
    dwerg_shell_v1::Role,
    dwerg_surface_v1::{Attach, DwergSurfaceV1, Error, Placement, Reason, Request},
};
use dwerg_scene::Color;
use smithay::{
    reexports::wayland_server::{Client, DataInit, DisplayHandle, Resource, WEnum, backend::ClientId},
    utils::Serial,
    wayland::Dispatch2,
};

use super::{
    opens_no_more,
    parts::{Part, SetTrack, Stop, Target, curve},
    pending,
    typing::{self, Typing},
};
use crate::{State, drag};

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
                let method = init.init(id, typing::Object);
                let Some(s) = state.shell.of(object) else { return };
                if s.role != Role::Popup {
                    return wrong_role(object, "get_input_method", s.role);
                }
                if s.typing.is_some() {
                    return object.post_error(Error::AlreadyConstructed, "it has an input method");
                }
                s.typing = Some(Typing::new(method));
                if s.name == "game"
                    && s.open
                    && let Some(i) = state.shell.surfaces.iter().position(|s| s.object == *object)
                {
                    state.start_typing(i);
                }
                return state.refresh_focus();
            }
            Request::StartDrag { id, icon, hotspot_x, hotspot_y, serial } => {
                let drag = init.init(id, drag::Object);
                let from = state.shell.of(object).map(|from| from.surface.clone());
                let (Some(icon), Some(from)) = (state.shell.of(&icon), from) else {
                    drag.cancelled();
                    return drag.landed();
                };
                if icon.role != Role::DragIcon {
                    return object.post_error(Error::WrongRole, "the icon is not a drag_icon");
                }
                let icon = icon.surface.clone();
                return state.start_drag(drag, icon, from, Point::new(hotspot_x, hotspot_y), Serial::from(serial));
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
                #[cfg(feature = "test-control")]
                {
                    s.size_requests += 1;
                }
                pending(&s.surface, |pending| pending.asked = Some((width, height)));
            }
            Request::SetRadius { radius } => {
                if radius < 0. {
                    return object.post_error(Error::InvalidSize, "a negative radius");
                }
                pending(&s.surface, |pending| pending.radius = Some(radius));
            }
            Request::SetPlacement { placement } => match placement {
                WEnum::Value(
                    placement @ (Placement::Anchor | Placement::Caret | Placement::Pointer | Placement::Center),
                ) => {
                    if s.role != Role::Popup {
                        return wrong_role(object, "set_placement", s.role);
                    }
                    s.placement = placement;
                }
                _ => invalid("placement"),
            },
            Request::SetAnchor { parent, x, y, width, height } => {
                if !matches!(s.role, Role::Popup | Role::BarItem) {
                    return wrong_role(object, "set_anchor", s.role);
                }
                if width < 0. || height < 0. {
                    return object.post_error(Error::InvalidSize, "a negative length");
                }
                s.anchors.retain(|(p, _)| *p != parent && p.is_alive());
                s.anchors.push((parent, Rect::new(x, y, width, height)));
                state.follow_anchor(i);
                state.redraw_all();
            }
            Request::SetKeyboard { on } => {
                if !matches!(s.role, Role::Panel | Role::Dash | Role::Banner) && !s.is_moment() {
                    return wrong_role(object, "set_keyboard", s.role);
                }
                s.keyboard = on != 0;
                state.refresh_focus();
            }
            Request::ClearParts => pending(&s.surface, |pending| pending.parts.clear()),
            Request::AddPart { kind, attach, target, driver, track, width, height } => {
                let (WEnum::Value(kind), WEnum::Value(attach), WEnum::Value(driver)) = (kind, attach, driver) else {
                    return invalid("kind, attach or driver");
                };
                if !attaches(s.role, attach) {
                    return object.post_error(Error::InvalidPart, format!("{attach:?} is not for {:?}", s.role));
                }
                if width < 0. || height < 0. {
                    return object.post_error(Error::InvalidSize, "a negative length");
                }
                let part = Part { kind, attach, target, driver, track, size: (width, height), stops: Vec::new() };
                pending(&s.surface, |pending| pending.parts.push(part));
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
                let stop = Stop {
                    at,
                    source: (source_x, source_y),
                    rect: Rect::new(x, y, width, height),
                    radius,
                    fade: (fade_left, fade_right),
                    opacity,
                    color: Color::from_argb(color),
                };
                let is_added = pending(&s.surface, |pending| {
                    let part = pending.parts.last();
                    let part = part.filter(|part| part.stops.last().is_none_or(|last| last.at < at));
                    part.map(|part| part.stops.push(stop)).is_some()
                });
                if !is_added {
                    object.post_error(Error::InvalidStop, "no part, or a position that does not rise");
                }
            }
            Request::SetTrack { track, value, duration, curve: shape } => {
                let WEnum::Value(shape) = shape else { return invalid("curve") };
                let track = SetTrack { track, value, duration, curve: curve(shape) };
                pending(&s.surface, |pending| pending.tracks.push(track));
            }
            Request::Open => {
                if !super::opens(s.role) || s.role == Role::Switcher {
                    return wrong_role(object, "open", s.role);
                }
                pending(&s.surface, |pending| pending.open = true);
            }
            Request::Close => {
                if !super::opens(s.role) || s.role == Role::Switcher {
                    return wrong_role(object, "close", s.role);
                }
                opens_no_more(&s.surface);
                state.set_open(i, false, Reason::Request);
            }
            Request::Withdraw => {
                if s.role != Role::Dialog {
                    return wrong_role(object, "withdraw", s.role);
                }
                if s.open {
                    state.still_writes();
                }
                state.set_open(i, false, Reason::Request);
            }
            Request::Ready { serial } => {
                let serial = Serial::from(serial);
                let sent =
                    |(first, last): (Serial, Serial)| serial.is_no_older_than(&first) && last.is_no_older_than(&serial);
                if !s.updates.is_some_and(sent) {
                    return object.post_error(Error::InvalidSerial, "no update had this serial");
                }
                pending(&s.surface, |pending| pending.ready = Some(serial));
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
                if s.role == Role::Lock {
                    state.lock_answered();
                }
            }
            Request::ClearDropTargets => pending(&s.surface, |pending| pending.targets.clear()),
            Request::AddDropTarget { target, x, y, width, height } => {
                if width < 0. || height < 0. {
                    return object.post_error(Error::InvalidSize, "a negative length");
                }
                let target = Target { id: target, rect: Rect::new(x, y, width, height) };
                pending(&s.surface, |pending| pending.targets.push(target));
            }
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
        Attach::Bar => role == Role::Panel,
        _ => role == Role::Labels,
    }
}
