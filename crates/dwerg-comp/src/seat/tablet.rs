//! Pens and what else works on a drawing tablet. The pointer is where such a tool is. A surface whose client knows tablets
//! hears of the tool itself, and every other one of a pointer whose left button is the tip.

use std::collections::BTreeMap;

use dwerg_layout::Point;
use smithay::{
    backend::input::{ButtonState, TabletToolDescriptor},
    input::{
        pointer::CursorImageStatus,
        tablet::{
            TabletDescriptor, TabletSeatHandler, TabletSeatTrait as _,
            tool::{
                AxisFrame, ButtonEvent, DownEvent, MotionEvent, ProximityInEvent, ProximityOutEvent, TabletToolHandle,
                UpEvent,
            },
        },
    },
    reexports::wayland_server::{DisplayHandle, Resource as _, protocol::wl_surface::WlSurface},
    utils::{SERIAL_COUNTER, Serial},
    wayland::tablet_manager::TabletManagerState,
};

use crate::{State, desktop::Hand};

/// What a tool did.
#[derive(Clone, Debug)]
pub struct ToolEvent {
    /// Which one.
    pub tool: TabletToolDescriptor,
    /// Where it was then, on the desktop.
    pub at: Point,
    /// How it was held, as far as that is new.
    pub axes: AxisFrame,
    /// What it did there.
    pub did: ToolDid,
}

/// The ways of a tool.
#[derive(Clone, Debug)]
pub enum ToolDid {
    /// It came near this tablet.
    Near(TabletDescriptor),
    /// It moved, or is held in another way.
    Moved,
    /// Its tip was put down or lifted.
    Tip(bool),
    /// One of its buttons, by the number from `linux/input-event-codes.h`.
    Button {
        /// Which one.
        button: u32,
        /// Whether it went down.
        pressed: bool,
    },
    /// It is not near any more, or its tablet is not there. What is down until then was not let go of by a hand.
    Gone,
}

/// The tip among the buttons: `BTN_TOUCH`.
pub(crate) const TIP: u32 = 0x14a;

/// The button of a pointer that the tip or a button of a tool is, for who knows no tablets.
fn as_button(part: u32) -> u32 {
    match part {
        TIP => 0x110,
        // `BTN_STYLUS` to `BTN_STYLUS3` are the right one, the middle one and the one at the side.
        0x14b => 0x111,
        0x14c => 0x112,
        0x149 => 0x113,
        button => button,
    }
}

pub(super) struct Tablets {
    _global: TabletManagerState,
    near: Option<Near>,
}

/// The tool that is near a tablet. Of two at the same time it is the one that came last.
struct Near {
    tool: TabletToolHandle<State>,
    /// The surface that hears of it.
    on: Option<WlSurface>,
    /// A pressed tool can keep a surface and a live cursor longer than its window.
    lost_window: bool,
    /// How it is held, for a surface that it comes to.
    axes: AxisFrame,
    /// What is pressed, and who heard of it.
    down: BTreeMap<u32, Went>,
    /// What it did is being told, and all of that ends with one frame.
    tells: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Went {
    /// With what serial, and where the tool was then.
    Tool(Serial, Point),
    Pointer,
    /// It closed something.
    Nowhere,
}

impl Near {
    fn draws(&self) -> bool {
        self.down.values().any(|went| matches!(went, Went::Tool(..)))
    }
}

impl Tablets {
    pub fn new(display: &DisplayHandle) -> Self {
        Self { _global: TabletManagerState::new::<State>(display), near: None }
    }

    /// Whether the tip or a button of a tool is down.
    pub fn are_pressed(&self) -> bool {
        self.near.as_ref().is_some_and(|near| !near.down.is_empty())
    }

    /// The surface that a tool is down on, where that hears of the tool and not of a pointer.
    pub fn drawn_on(&self) -> Option<&WlSurface> {
        self.near.as_ref().filter(|near| near.draws())?.on.as_ref()
    }
}

/// All that is known of how a tool is held. A wheel has no place that it stays in.
fn held(before: &AxisFrame, new: &AxisFrame) -> AxisFrame {
    AxisFrame {
        pressure: new.pressure.or(before.pressure),
        distance: new.distance.or(before.distance),
        tilt: new.tilt.or(before.tilt),
        rotation: new.rotation.or(before.rotation),
        slider: new.slider.or(before.slider),
        wheel: None,
    }
}

impl State {
    /// A tablet was plugged in.
    pub(crate) fn add_tablet(&mut self, tablet: &TabletDescriptor) {
        self.seats.seat.tablet_seat().add_wp_tablet(&self.display, tablet);
    }

    /// A tablet was pulled out. Which tools belong to it is not known, so they go with the last one.
    pub(crate) fn remove_tablet(&mut self, tablet: &TabletDescriptor) {
        let seat = self.seats.seat.tablet_seat();
        seat.remove_tablet(tablet);
        if seat.count_tablets() == 0 {
            self.tool_goes();
            seat.clear_tools();
        }
    }

    pub(crate) fn tool_did(&mut self, ToolEvent { tool, at, axes, did }: ToolEvent) {
        if let ToolDid::Near(tablet) = &did {
            self.tool_comes(&tool, tablet, at);
        }
        let Some(near) = self.seats.tablets.near.as_mut().filter(|near| *near.tool.descriptor() == tool) else {
            return;
        };
        if matches!(did, ToolDid::Gone) {
            return self.tool_goes();
        }
        near.axes = held(&near.axes, &axes);
        near.tells = true;
        let (tool, before) = (near.tool.clone(), near.on.clone());
        self.pointer_goes_to(at);
        if before.is_some() && before == self.tool_is_on() && !self.has_tool_waiting() {
            tool.axis(self, axes);
        }
        match did {
            ToolDid::Tip(pressed) => self.tool_presses(TIP, pressed),
            ToolDid::Button { button, pressed } => self.tool_presses(button, pressed),
            ToolDid::Near(_) | ToolDid::Moved | ToolDid::Gone => {}
        }
        if let Some(near) = &mut self.seats.tablets.near {
            near.tells = false;
        }
        if !self.has_tool_waiting() {
            tool.frame(self, self.input_time());
        }
    }

    pub(super) fn tool_draws(&self) -> bool {
        self.seats.tablets.near.as_ref().is_some_and(Near::draws)
    }

    fn tool_is_on(&self) -> Option<WlSurface> {
        self.seats.tablets.near.as_ref()?.on.clone()
    }

    /// Keep a cursor local through unmap and even a remap under a pen that is still down.
    pub(crate) fn tool_window_unmapped(&mut self, root: &WlSurface) {
        if self.tool_is_on().is_some_and(|surface| self.base_of(&surface) == *root)
            && let Some(near) = &mut self.seats.tablets.near
        {
            near.lost_window = true;
        }
    }

    pub(crate) fn private_tool_cursor(&self) -> bool {
        let Some(near) = &self.seats.tablets.near else { return false };
        let Some(surface) = &near.on else { return false };
        // A popup can also disappear while the tool keeps it. Only a known public window can share its cursor.
        near.lost_window || self.xdg.window(&self.base_of(surface)).is_none_or(|id| self.private_window(id))
    }

    fn tool_comes(&mut self, tool: &TabletToolDescriptor, tablet: &TabletDescriptor, at: Point) {
        self.tool_goes();
        let (seat, display) = (self.seats.seat.tablet_seat(), self.display.clone());
        let tablet = seat.get_tablet(tablet).unwrap_or_else(|| seat.add_wp_tablet(&display, tablet));
        let tool = seat.get_tool(tool).unwrap_or_else(|| seat.add_wp_tool(self, &display, tool));
        let (serial, time) = (SERIAL_COUNTER.next_serial(), self.input_time());
        let event = ProximityInEvent { location: (at.x, at.y).into(), axis: None, serial, time };
        // Which surface it is on is found where the pointer's is.
        tool.proximity_in(self, None, tablet, &event);
        let (axes, down) = (AxisFrame::new(), BTreeMap::new());
        self.seats.tablets.near = Some(Near { tool, on: None, lost_window: false, axes, down, tells: false });
        self.forget_below_pointer();
    }

    /// The tool is with nobody any more, until it comes near again.
    pub(crate) fn tool_goes(&mut self) {
        let Some(near) = self.seats.tablets.near.take() else { return };
        self.forget_tool_waiting();
        self.hand_rests();
        for (part, went) in near.down {
            let button = as_button(part);
            match went {
                Went::Pointer => self.button_lost(button),
                Went::Nowhere => self.overview_press_cancelled(|hand| hand == Hand::Button(button)),
                // Smithay tells of these.
                Went::Tool(..) => {}
            }
        }
        let (serial, time) = (SERIAL_COUNTER.next_serial(), self.input_time());
        near.tool.proximity_out(self, &ProximityOutEvent { serial, time });
        near.tool.frame(self, time);
        if near.on.is_some() {
            self.set_cursor(CursorImageStatus::default_named());
        }
        self.forget_below_pointer();
    }

    fn tool_presses(&mut self, part: u32, pressed: bool) {
        let button = as_button(part);
        let (serial, time) = (SERIAL_COUNTER.next_serial(), self.input_time());
        let Some(near) = &mut self.seats.tablets.near else { return };
        let (tool, on, begins) = (near.tool.clone(), near.on.clone(), near.down.is_empty());
        let went = if !pressed {
            let Some(went) = near.down.remove(&part) else { return };
            self.hand_rests();
            went
        } else if on.is_none() {
            Went::Pointer
        } else if begins && !self.press(self.seats.pointer, Hand::Button(button)) {
            Went::Nowhere
        } else if begins && self.window_grabbed(button) {
            self.seats.swallowed_buttons.insert(button);
            if let Some(near) = &mut self.seats.tablets.near {
                near.down.insert(part, Went::Pointer);
            }
            return;
        } else {
            Went::Tool(serial, self.seats.pointer)
        };
        if let Some(near) = self.seats.tablets.near.as_mut().filter(|_| pressed) {
            near.down.insert(part, went);
        }
        match (went, pressed) {
            (Went::Pointer, _) => self.pointer_button(button, pressed),
            (Went::Nowhere, true) => {}
            (Went::Nowhere, false) => self.overview_released(Hand::Button(button)),
            (Went::Tool(..), _) => {
                match (part, pressed) {
                    (TIP, true) => tool.down(self, &DownEvent { serial, time }),
                    (TIP, false) => tool.up(self, &UpEvent { serial, time }),
                    _ => {
                        let state = if pressed { ButtonState::Pressed } else { ButtonState::Released };
                        tool.button(self, &ButtonEvent { serial, button: part, state, time });
                    }
                }
                if pressed {
                    self.note_touch(on.as_ref(), serial);
                } else {
                    // What it was put down on kept it until now.
                    self.forget_below_pointer();
                }
            }
        }
    }

    /// The button that the part of the tool is that was pressed with a serial, where that was, and on what.
    pub(super) fn tool_of(&self, serial: Serial) -> Option<(u32, Point, Option<&WlSurface>)> {
        let near = self.seats.tablets.near.as_ref()?;
        near.down.iter().find_map(|(part, went)| match went {
            Went::Tool(with, at) if *with == serial => Some((as_button(*part), *at, near.on.as_ref())),
            _ => None,
        })
    }

    /// What the tool was pressed on hears no more of it, and it holds something as the pointer does until it is let go.
    pub(super) fn take_tool(&mut self) {
        let Some(near) = self.seats.tablets.near.as_mut().filter(|near| near.draws()) else { return };
        for (part, went) in &mut near.down {
            if matches!(went, Went::Tool(..)) {
                *went = Went::Pointer;
                self.seats.swallowed_buttons.insert(as_button(*part));
            }
        }
        near.on = None;
        let tool = near.tool.clone();
        self.forget_tool_waiting();
        let (serial, time) = (SERIAL_COUNTER.next_serial(), self.input_time());
        let Some(tablet) = tool.current_tablet() else { return };
        tool.proximity_out(self, &ProximityOutEvent { serial, time });
        tool.frame(self, time);
        let at = self.seats.pointer;
        let event = ProximityInEvent { location: (at.x, at.y).into(), axis: None, serial, time };
        tool.proximity_in(self, None, tablet, &event);
    }

    /// The surface that hears of the tool instead of the pointer, and the point in it, when something is below that. None
    /// when the pointer has it.
    pub(super) fn below_tool(&self, at: Point, under: Option<&(WlSurface, Point)>) -> Option<(WlSurface, Point)> {
        let near = self.seats.tablets.near.as_ref()?;
        if near.draws() {
            // What it was put down on keeps it, as a pressed button does for the pointer.
            let on = near.on.clone()?;
            let inside = self.point_in(&on, at).unwrap_or(at);
            return Some((on, inside));
        }
        let (surface, inside) = under?;
        let knows = near.tool.client_tools(&surface.client()?).next().is_some();
        knows.then(|| (surface.clone(), *inside))
    }

    /// Tells a surface that the tool is on it, and the one before that it is not there any more.
    pub(super) fn place_tool(&mut self, at: Point, on: Option<(WlSurface, Point)>) {
        let surface = on.as_ref().map(|(surface, _)| surface.clone());
        let (location, focus) = self.hand_for(at, on, None);
        let Some(near) = &mut self.seats.tablets.near else { return };
        let tells = near.tells;
        let (tool, axes) = (near.tool.clone(), near.axes.clone());
        let comes = near.on != surface;
        if comes {
            near.lost_window = false;
        }
        let before = std::mem::replace(&mut near.on, surface.clone());
        let (serial, time) = (SERIAL_COUNTER.next_serial(), self.input_time());
        let event = MotionEvent { location, serial, time };
        if comes {
            if let Some(before) = &before {
                self.catch_up_with(before);
            }
            // The next one says itself what the pointer looks like there.
            self.set_cursor(CursorImageStatus::default_named());
        } else if self.tool_waits(&tool, focus.clone(), &event) {
            return;
        }
        tool.motion(self, focus, &event);
        if comes && surface.is_some() {
            tool.axis(self, axes);
        }
        if !tells {
            tool.frame(self, time);
        }
    }

    /// How the tool is held now.
    pub(super) fn tool_axes(&self) -> AxisFrame {
        self.seats.tablets.near.as_ref().map(|near| near.axes.clone()).unwrap_or_default()
    }
}

impl TabletSeatHandler for State {
    type ToolFocus = WlSurface;

    fn tablet_tool_image(&mut self, tool: &TabletToolDescriptor, image: CursorImageStatus) {
        let near = self.seats.tablets.near.as_ref();
        if near.is_some_and(|near| near.on.is_some() && near.tool.descriptor() == tool) {
            self.set_cursor(image);
        }
    }
}
