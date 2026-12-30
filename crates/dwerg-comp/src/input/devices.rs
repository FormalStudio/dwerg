//! Keyboards, mice, touchpads, touch screens and drawing tablets, as libinput has them: which there are, their settings, and what comes from
//! them. The rest of the compositor hears of it through the methods that a test calls as well.

use std::{ffi::c_int, path::Path, time::Duration};

use ::input::{
    AccelProfile, AsRaw as _, Device, DeviceCapability, DeviceConfigError, DeviceConfigResult, DragLockState, Event,
    Led, Libinput, LibinputInterface, SendEventsMode, ThreeFingerDragState,
    event::{
        DeviceEvent, EventTrait as _, GestureEvent, KeyboardEvent, PointerEvent, TouchEvent,
        gesture::{
            GestureEndEvent as _, GestureEventCoordinates as _, GestureEventTrait as _, GestureHoldEvent,
            GesturePinchEvent, GesturePinchEventTrait as _, GestureSwipeEvent,
        },
        keyboard::{KeyState, KeyboardEventTrait as _},
        pointer::{Axis, ButtonState, PointerEventTrait as _, PointerScrollEvent},
        switch::{Switch, SwitchEvent, SwitchState},
        tablet_tool::{ProximityState, TabletToolEvent, TabletToolEventTrait as _, TipState},
        touch::{TouchEventPosition as _, TouchEventSlot as _, TouchEventTrait as _},
    },
};
use dwerg_anim::Time;
use dwerg_layout::{OutputId, Point, Rect};
use dwerg_settings::{
    Settings,
    keys::{Acceleration, Button, Enabled, ScrollMethod, SecondaryClick},
};
use smithay::{
    backend::{
        input::{AxisSource, TabletToolDescriptor},
        libinput::LibinputInputBackend,
    },
    input::{
        keyboard::LedState,
        tablet::{TabletDescriptor, tool::AxisFrame},
    },
    reexports::calloop::{Interest, Mode, PostAction, generic::Generic},
};

use super::{HandEvent, ToolDid, ToolEvent, scroll::Scroll};
use crate::State;

/// Why there are no devices.
#[derive(Debug, thiserror::Error)]
pub enum NoDevices {
    /// udev has no such seat, or does not answer.
    #[error("the devices of {0} cannot be listed")]
    Seat(String),
    /// The event loop does not take them.
    #[error(transparent)]
    Loop(#[from] std::io::Error),
}

/// How soon and for how long devices are opened again that are there and do not answer.
const AGAIN: Duration = Duration::from_millis(200);
const PATIENCE: Duration = Duration::from_secs(10);

/// What libinput has open.
pub(super) struct Devices {
    context: Libinput,
    all: Vec<Device>,
    /// Another session has them.
    away: bool,
    /// Those that were lost and not pulled out, by the names of their nodes, and since when they are tried.
    lost: Vec<String>,
    since: Option<Time>,
    /// Goes to another virtual terminal.
    switch: Box<dyn FnMut(i32)>,
}

impl Devices {
    /// Whether there are lost ones. What is open again is none, and neither is what was pulled out.
    fn are_lost(&mut self) -> bool {
        let is_open = |name: &String| self.all.iter().any(|device| device.sysname() == name);
        self.lost.retain(|name| !is_open(name) && Path::new("/dev/input").join(name).exists());
        !self.lost.is_empty()
    }
}

/// How long to wait after a try. Twice as long each time, since every try lets go of what is held on the devices that work.
fn next_wait(tried_for: Duration) -> Option<Duration> {
    let left = PATIENCE.checked_sub(tried_for).filter(|left| !left.is_zero())?;
    Some(left.min(tried_for + AGAIN))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Touchpad,
    PointingStick,
    Mouse,
    Other,
}

fn kind(device: &Device) -> Kind {
    if device.config_tap_finger_count() > 0 {
        return Kind::Touchpad;
    }
    // SAFETY: the udev context is that of libinput, which the device keeps.
    let udev = unsafe { device.udev_device() };
    if udev.is_some_and(|udev| udev.property_value("ID_INPUT_POINTINGSTICK").is_some_and(|is| is == "1")) {
        Kind::PointingStick
    } else if device.has_capability(DeviceCapability::Pointer) {
        Kind::Mouse
    } else {
        Kind::Other
    }
}

unsafe extern "C" {
    // Since libinput 1.31, and not in the crate.
    fn libinput_device_config_dwt_set_timeout(device: *mut ::input::ffi::libinput_device, millis: u32) -> c_int;
}

fn set_up(device: &mut Device, settings: &Settings) {
    let name = device.name().into_owned();
    let tell = |what: &str, result: DeviceConfigResult| {
        if let Err(DeviceConfigError::Invalid) = result {
            tracing::warn!(device = name, what, "libinput does not take a setting");
        }
    };
    let profile = |acceleration| match acceleration {
        Acceleration::Adaptive => AccelProfile::Adaptive,
        Acceleration::Flat => AccelProfile::Flat,
    };
    match kind(device) {
        Kind::Touchpad => {
            let pad = settings.input.touchpad(&settings.touchpad, &name);
            tell(
                "enabled",
                device.config_send_events_set_mode(match pad.enabled {
                    Enabled::Always => SendEventsMode::ENABLED,
                    Enabled::NoMouse => SendEventsMode::DISABLED_ON_EXTERNAL_MOUSE,
                    Enabled::Never => SendEventsMode::DISABLED,
                }),
            );
            tell("acceleration", device.config_accel_set_profile(profile(pad.acceleration)));
            tell("speed", device.config_accel_set_speed(pad.speed));
            tell("natural-scroll", device.config_scroll_set_natural_scroll_enabled(pad.natural_scroll));
            tell(
                "scroll-method",
                device.config_scroll_set_method(match pad.scroll_method {
                    ScrollMethod::TwoFingers => ::input::ScrollMethod::TwoFinger,
                    ScrollMethod::Edge => ::input::ScrollMethod::Edge,
                }),
            );
            tell("tap-to-click", device.config_tap_set_enabled(pad.tap_to_click));
            tell("tap-and-drag", device.config_tap_set_drag_enabled(pad.tap_and_drag));
            let lock = if pad.drag_lock { DragLockState::EnabledTimeout } else { DragLockState::Disabled };
            tell("drag-lock", device.config_tap_set_drag_lock_enabled(lock));
            if device.config_3fg_drag_get_finger_count() >= 3 {
                let drags = match pad.three_finger_drag {
                    true => ThreeFingerDragState::EnabledThreeFinger,
                    false => ThreeFingerDragState::Disabled,
                };
                tell("three-finger-drag", device.config_3fg_drag_set_enabled(drags));
            }
            let method = match pad.secondary_click {
                SecondaryClick::TwoFingers => {
                    ::input::ffi::libinput_config_click_method_LIBINPUT_CONFIG_CLICK_METHOD_CLICKFINGER
                }
                SecondaryClick::Corner => {
                    ::input::ffi::libinput_config_click_method_LIBINPUT_CONFIG_CLICK_METHOD_BUTTON_AREAS
                }
                SecondaryClick::None => ::input::ffi::libinput_config_click_method_LIBINPUT_CONFIG_CLICK_METHOD_NONE,
            };
            // SAFETY: the device is there as long as the reference to it. The crate has no name for the last method.
            unsafe { ::input::ffi::libinput_device_config_click_set_method(device.as_raw_mut(), method) };
            tell("off-while-typing", device.config_dwt_set_enabled(pad.off_while_typing > 0));
            if pad.off_while_typing > 0 && device.config_dwt_is_available() {
                // SAFETY: as above.
                let taken =
                    unsafe { libinput_device_config_dwt_set_timeout(device.as_raw_mut(), pad.off_while_typing) };
                tell("off-while-typing", if taken == 0 { Ok(()) } else { Err(DeviceConfigError::Invalid) });
            }
        }
        Kind::Mouse => {
            let mouse = settings.input.mouse(&settings.mouse, &name);
            tell("acceleration", device.config_accel_set_profile(profile(mouse.acceleration)));
            tell("speed", device.config_accel_set_speed(mouse.speed));
            tell("natural-scroll", device.config_scroll_set_natural_scroll_enabled(mouse.natural_scroll));
            tell("primary-button", device.config_left_handed_set(mouse.primary_button == Button::Right));
        }
        Kind::PointingStick => {
            let stick = settings.input.pointing_stick(&settings.pointing_stick, &name);
            tell("acceleration", device.config_accel_set_profile(profile(stick.acceleration)));
            tell("speed", device.config_accel_set_speed(stick.speed));
        }
        Kind::Other => {}
    }
}

/// Whether three fingers drag on it. libinput speaks of a swipe all the same before it knows that they do, and when they
/// go 5 mm in their first 80 ms.
fn drags_with_three(device: &Device, settings: &Settings) -> bool {
    device.config_3fg_drag_get_finger_count() >= 3
        && settings.input.touchpad(&settings.touchpad, &device.name()).three_finger_drag
}

fn leds(state: LedState) -> Led {
    let mut leds = Led::empty();
    leds.set(Led::NUMLOCK, state.num == Some(true));
    leds.set(Led::CAPSLOCK, state.caps == Some(true));
    leds.set(Led::SCROLLLOCK, state.scroll == Some(true));
    leds
}

/// When something happened, by the clock of the kernel.
fn time(event: &Event) -> Option<u64> {
    Some(match event {
        Event::Keyboard(event) => event.time_usec(),
        Event::Pointer(event) => event.time_usec(),
        Event::Touch(event) => event.time_usec(),
        Event::Gesture(event) => event.time_usec(),
        Event::Tablet(event) => event.time_usec(),
        _ => return None,
    })
}

/// A drawing tablet, for the apps.
fn tablet(device: &Device) -> TabletDescriptor {
    // SAFETY: the udev context is that of libinput, which the device keeps.
    let udev = unsafe { device.udev_device() };
    TabletDescriptor {
        name: device.name().into_owned(),
        // Smithay sends the pair as it is, and the protocol has the vendor first.
        usb_id: Some((device.id_vendor(), device.id_product())),
        syspath: udev.map(|udev| udev.syspath().to_owned()),
    }
}

impl State {
    /// Listens to the devices of a seat. `open` opens their files, and `switch` goes to another virtual terminal.
    pub fn open_devices(
        &mut self,
        seat: &str,
        open: impl LibinputInterface + 'static,
        switch: impl FnMut(i32) + 'static,
    ) -> Result<(), NoDevices> {
        let mut context = Libinput::new_with_udev(open);
        context.udev_assign_seat(seat).map_err(|()| NoDevices::Seat(seat.to_owned()))?;
        let source = Generic::new(context.clone(), Interest::READ, Mode::Level);
        let listen = |_, _: &mut _, state: &mut Self| {
            if let Some(closed) = state.read_devices(false) {
                state.lid_moved(closed);
            }
            Ok(PostAction::Continue)
        };
        self.handle.insert_source(source, listen).map_err(|error| std::io::Error::other(error.error))?;
        self.input.devices = Some(Devices {
            context,
            all: Vec::new(),
            away: false,
            lost: Vec::new(),
            since: None,
            switch: Box::new(switch),
        });
        // One that is open, or not there, says nothing.
        let closed = self.read_devices(false).unwrap_or(false);
        self.lid_began(closed);
        self.num_lock_at_start();
        Ok(())
    }

    /// Another session has the seat from now on. What was held is let go of, and means nothing by that.
    pub fn close_devices(&mut self) {
        self.stop_key();
        self.hands_did(HandEvent::TouchCancelled);
        // libinput lets go of each key and button that is down, and ends the gestures.
        if let Some(devices) = &mut self.input.devices {
            devices.away = true;
            devices.lost.extend(devices.all.iter().map(|device| device.sysname().to_owned()));
            devices.context.suspend();
        }
        self.read_devices(true);
    }

    /// The seat is this session's again.
    pub fn reopen_devices(&mut self) {
        if let Some(devices) = &mut self.input.devices {
            devices.away = false;
            // They were opened without the seat if the session began while another one had it, and say nothing then.
            devices.context.suspend();
            if devices.context.resume().is_err() {
                tracing::error!("the keyboards and mice do not come back");
            }
        }
        let lid = self.read_devices(false);
        let is_whole = self.input.devices.as_mut().is_some_and(|devices| !devices.are_lost());
        self.look_for_lost_devices();
        // A lid that is closed is said with the device, and one that was opened meanwhile is not.
        if let Some(closed) = lid.or(is_whole.then_some(false)) {
            self.lid_moved(closed);
        }
    }

    /// Opens the devices again until all are back that were lost. When the terminal is away and back before libseat has
    /// looked, the kernel has taken them away and libseat tells nothing of it, and logind can refuse one that is asked for
    /// too early.
    fn look_for_lost_devices(&mut self) {
        let now = self.now();
        let Some(devices) = self.input.devices.as_mut().filter(|devices| !devices.away) else { return };
        if devices.since.is_none() && devices.are_lost() {
            devices.since = Some(now);
            self.after(AGAIN, Self::reopen_lost_devices);
        }
    }

    fn reopen_lost_devices(&mut self) {
        let now = self.now();
        let Some(devices) = &mut self.input.devices else { return };
        let Some(since) = devices.since.take().filter(|_| !devices.away && devices.are_lost()) else { return };
        let Some(wait) = next_wait(now - since) else {
            let lost = std::mem::take(&mut devices.lost);
            return tracing::error!(?lost, "devices do not come back");
        };
        tracing::warn!(lost = ?devices.lost, "devices are opened again");
        // Set meanwhile, so that this try does not begin the row anew.
        devices.since = Some(since);
        self.close_devices();
        self.reopen_devices();
        let Some(devices) = &mut self.input.devices else { return };
        if devices.are_lost() {
            self.after(wait, Self::reopen_lost_devices);
        } else {
            devices.since = None;
        }
    }

    pub(super) fn switch_terminal(&mut self, to: i32) {
        if let Some(devices) = &mut self.input.devices {
            (devices.switch)(to);
        }
    }

    /// Gives every device the settings that are in use now.
    pub(super) fn set_up_devices(&mut self) {
        let settings = self.settings.clone();
        for device in self.input.devices.iter_mut().flat_map(|devices| &mut devices.all) {
            set_up(device, &settings);
        }
    }

    pub(crate) fn show_leds(&mut self, state: LedState) {
        for device in self.input.devices.iter_mut().flat_map(|devices| &mut devices.all) {
            device.led_update(leds(state));
        }
        self.tell_lock_keys(state);
    }

    /// Reads what they say. `all_go` when none of them stays, so that nothing that comes up now was let go of by a hand.
    /// Returns whether the lid is closed, if one said so or the opposite.
    fn read_devices(&mut self, all_go: bool) -> Option<bool> {
        let mut context = self.input.devices.as_ref()?.context.clone();
        if let Err(error) = context.dispatch() {
            tracing::error!(%error, "the devices cannot be read");
        }
        let events: Vec<_> = (&mut context).collect();
        // The devices are taken away before the session hears that the seat is, and libinput lets go of what is held on
        // them first. Of one that is pulled out the kernel does that, which looks like a hand.
        let is_gone = |event: &&Event| matches!(event, Event::Device(DeviceEvent::Removed(_)));
        let gone: Vec<_> = events.iter().filter(is_gone).map(|event| event.device()).collect();
        let mut lid_closed = None;
        for event in events {
            if let Event::Switch(SwitchEvent::Toggle(event)) = &event
                && event.switch() == Some(Switch::Lid)
            {
                lid_closed = Some(event.switch_state() == SwitchState::On);
            }
            self.input.at = time(&event).map(|at| Time::from_start(std::time::Duration::from_micros(at)));
            let lost = all_go || gone.contains(&event.device());
            self.device_said(event, lost);
        }
        self.input.at = None;
        if !all_go && !gone.is_empty() {
            if let Some(devices) = &mut self.input.devices {
                devices.lost.extend(gone.iter().map(|device| device.sysname().to_owned()));
            }
            self.look_for_lost_devices();
        }
        lid_closed
    }

    fn device_said(&mut self, event: Event, lost: bool) {
        match event {
            Event::Device(DeviceEvent::Added(event)) => {
                let mut device = event.device();
                set_up(&mut device, &self.settings);
                if let Some(keyboard) = self.seats.keyboard_handle() {
                    device.led_update(leds(keyboard.led_state()));
                }
                if device.has_capability(DeviceCapability::TabletTool) {
                    self.add_tablet(&tablet(&device));
                }
                self.input.devices.iter_mut().for_each(|devices| devices.all.push(device.clone()));
            }
            Event::Device(DeviceEvent::Removed(event)) => {
                let device = event.device();
                if device.has_capability(DeviceCapability::TabletTool) {
                    self.remove_tablet(&tablet(&device));
                }
                self.input.devices.iter_mut().for_each(|devices| devices.all.retain(|other| *other != device));
            }
            Event::Keyboard(KeyboardEvent::Key(event)) => {
                // Two keyboards can hold the same key.
                match (event.key_state(), event.seat_key_count()) {
                    (KeyState::Pressed, 1) => self.hands_did(HandEvent::Key { key: event.key(), pressed: true }),
                    (KeyState::Released, 0) if lost => self.hands_did(HandEvent::KeyLost { key: event.key() }),
                    (KeyState::Released, 0) => self.hands_did(HandEvent::Key { key: event.key(), pressed: false }),
                    _ => {}
                }
            }
            Event::Pointer(event) => self.pointer_said(event, lost),
            Event::Gesture(event) => self.gesture_said(event),
            Event::Touch(event) => self.screen_said(&event),
            Event::Tablet(event) => self.tablet_said(&event, lost),
            _ => {}
        }
    }

    fn pointer_said(&mut self, event: PointerEvent, lost: bool) {
        match event {
            PointerEvent::Motion(event) => {
                let raw = Point::new(event.dx_unaccelerated(), event.dy_unaccelerated());
                self.hands_did(HandEvent::PointerBy { by: Point::new(event.dx(), event.dy()), raw });
            }
            PointerEvent::MotionAbsolute(event) => {
                let of = |length: u32| (event.absolute_x_transformed(length), event.absolute_y_transformed(length));
                self.hands_did(HandEvent::PointerTo(self.across_desktop(of(1))));
            }
            PointerEvent::Button(event) => match (event.button_state(), event.seat_button_count()) {
                (ButtonState::Pressed, 1) => {
                    self.hands_did(HandEvent::Button { button: event.button(), pressed: true })
                }
                (ButtonState::Released, 0) if lost => {
                    self.hands_did(HandEvent::ButtonLost { button: event.button() });
                }
                (ButtonState::Released, 0) => {
                    self.hands_did(HandEvent::Button { button: event.button(), pressed: false })
                }
                _ => {}
            },
            PointerEvent::ScrollWheel(event) => {
                let mut scroll = self.scroll_of(&event.device(), AxisSource::Wheel, &event);
                scroll.turned = [Axis::Horizontal, Axis::Vertical].map(|axis| event.scroll_value_v120(axis));
                self.hands_did(HandEvent::Scroll(scroll));
            }
            PointerEvent::ScrollFinger(event) => {
                let scroll = self.scroll_of(&event.device(), AxisSource::Finger, &event);
                self.hands_did(HandEvent::Scroll(scroll));
            }
            PointerEvent::ScrollContinuous(event) => {
                let scroll = self.scroll_of(&event.device(), AxisSource::Continuous, &event);
                self.hands_did(HandEvent::Scroll(scroll));
            }
            _ => {}
        }
    }

    fn scroll_of(&self, device: &Device, source: AxisSource, event: &impl PointerScrollEvent) -> Scroll {
        let settings = &self.settings;
        let name = device.name();
        let speed = match kind(device) {
            Kind::Touchpad => settings.input.touchpad(&settings.touchpad, &name).scroll_speed / self.flat_speed(device),
            _ => settings.input.mouse(&settings.mouse, &name).scroll_speed,
        };
        let by = |axis| event.has_axis(axis).then(|| event.scroll_value(axis));
        Scroll {
            source,
            by: [by(Axis::Horizontal), by(Axis::Vertical)],
            turned: [0.; 2],
            speed,
            natural: device.config_scroll_natural_scroll_enabled(),
        }
    }

    /// How much farther than the fingers all that comes from a touchpad goes for its pointer's speed. Under the adaptive
    /// profile libinput has that in the pointer's motion only.
    fn flat_speed(&self, device: &Device) -> f64 {
        let pad = self.settings.input.touchpad(&self.settings.touchpad, &device.name());
        if pad.acceleration == Acceleration::Flat { (1. + pad.speed).max(SLOWEST) } else { 1. }
    }

    fn gesture_said(&mut self, event: GestureEvent) {
        let device = event.device();
        // A gesture goes as far as the fingers, however fast they are and whatever the pointer's speed is.
        let flat = self.flat_speed(&device);
        let by = |x: f64, y: f64| Point::new(x / flat, y / flat);
        self.hands_did(match event {
            GestureEvent::Swipe(GestureSwipeEvent::Begin(event)) => {
                let fingers = event.finger_count() as u32;
                HandEvent::SwipeBegun { fingers, for_app: fingers == 3 && drags_with_three(&device, &self.settings) }
            }
            GestureEvent::Swipe(GestureSwipeEvent::Update(event)) => HandEvent::SwipeMoved(by(event.dx(), event.dy())),
            GestureEvent::Swipe(GestureSwipeEvent::End(event)) => {
                HandEvent::SwipeEnded { cancelled: event.cancelled() }
            }
            GestureEvent::Pinch(GesturePinchEvent::Begin(event)) => HandEvent::PinchBegun(event.finger_count() as u32),
            GestureEvent::Pinch(GesturePinchEvent::Update(event)) => {
                let (by, scale, rotation) = (by(event.dx(), event.dy()), event.scale(), event.angle_delta());
                HandEvent::PinchMoved { by, scale, rotation }
            }
            GestureEvent::Pinch(GesturePinchEvent::End(event)) => {
                HandEvent::PinchEnded { cancelled: event.cancelled() }
            }
            GestureEvent::Hold(GestureHoldEvent::Begin(event)) => HandEvent::HoldBegun(event.finger_count() as u32),
            GestureEvent::Hold(GestureHoldEvent::End(event)) => {
                HandEvent::HoldEnded { fingers: event.finger_count() as u32, cancelled: event.cancelled() }
            }
            _ => return,
        });
    }

    fn screen_said(&mut self, event: &TouchEvent) {
        match event {
            TouchEvent::Down(event) => {
                if let Some(at) =
                    self.on_screen(&event.device(), |w, h| (event.x_transformed(w), event.y_transformed(h)))
                {
                    self.hands_did(HandEvent::TouchDown { finger: event.seat_slot(), at });
                }
            }
            TouchEvent::Motion(event) => {
                if let Some(at) =
                    self.on_screen(&event.device(), |w, h| (event.x_transformed(w), event.y_transformed(h)))
                {
                    self.hands_did(HandEvent::TouchMoved { finger: event.seat_slot(), to: at });
                }
            }
            TouchEvent::Up(event) => self.hands_did(HandEvent::TouchUp { finger: event.seat_slot() }),
            TouchEvent::Cancel(_) => self.hands_did(HandEvent::TouchCancelled),
            _ => {}
        }
    }

    /// What came from a pen, which `lost` says is taken away with its tablet.
    fn tablet_said(&mut self, event: &TabletToolEvent, lost: bool) {
        let place = |w, h| (event.x_transformed(w), event.y_transformed(h));
        let device = event.device();
        // libinput has a calibration for a tablet that is a display as well, and for no other.
        let on_one = device.config_calibration_has_matrix() || self.output_named(&device).is_some();
        let at = if on_one { self.on_screen(&device, place) } else { Some(self.across_desktop(place(1, 1))) };
        let ((tool, axes), did) = match event {
            TabletToolEvent::Axis(event) => (held(event), ToolDid::Moved),
            TabletToolEvent::Proximity(event) => (
                held(event),
                match event.proximity_state() {
                    ProximityState::In => ToolDid::Near(tablet(&device)),
                    ProximityState::Out => ToolDid::Gone,
                },
            ),
            TabletToolEvent::Tip(event) => (held(event), ToolDid::Tip(event.tip_state() == TipState::Down)),
            TabletToolEvent::Button(event) => {
                let pressed = event.button_state() == ButtonState::Pressed;
                (held(event), ToolDid::Button { button: event.button(), pressed })
            }
            _ => return,
        };
        let did = if lost { ToolDid::Gone } else { did };
        // Without a display there is no place, and what is down comes up all the same.
        let ends = matches!(did, ToolDid::Gone | ToolDid::Tip(false) | ToolDid::Button { pressed: false, .. });
        if let Some(at) = at.or_else(|| ends.then(|| self.pointer())) {
            self.hands_did(HandEvent::Tool(ToolEvent { tool, at, axes, did }));
        }
    }

    /// A place on the desktop by its share of all of that.
    fn across_desktop(&self, (x, y): (f64, f64)) -> Point {
        across(self.outputs.ids().into_iter().filter_map(|id| self.outputs.rect(id)), (x, y))
    }

    /// The output that udev names for a device.
    fn output_named(&self, device: &Device) -> Option<OutputId> {
        let named = device.output_name()?;
        self.outputs.ids().into_iter().find(|id| self.outputs.info(*id).is_some_and(|info| *info.name == *named))
    }

    /// A place on the output that a touch screen is part of: the one that udev names, else the one that is built in.
    fn on_screen(&self, device: &Device, at: impl Fn(u32, u32) -> (f64, f64)) -> Option<Point> {
        let outputs = self.outputs.ids();
        let builtin = || outputs.iter().copied().find(|id| self.outputs.info(*id).is_some_and(|info| info.builtin));
        let output = self.output_named(device).or_else(builtin).or(outputs.first().copied())?;
        let rect = self.outputs.rect(output)?;
        let (x, y) = self.outputs.info(output)?.on_turned(at(1, 1));
        Some(Point::new(rect.x + x * rect.width, rect.y + y * rect.height))
    }
}

/// A place by its share of all these together. A display can be left of the first one or above it.
fn across(rects: impl Iterator<Item = Rect>, (x, y): (f64, f64)) -> Point {
    let all = rects.map(|rect| [rect.x, rect.y, rect.x + rect.width, rect.y + rect.height]);
    let all =
        all.reduce(|[a, b, c, d], [left, top, right, bottom]| [a.min(left), b.min(top), c.max(right), d.max(bottom)]);
    let [left, top, right, bottom] = all.unwrap_or_default();
    Point::new(left + x * (right - left), top + y * (bottom - top))
}

/// Which tool it is, and what is new about how it is held.
fn held(
    event: &impl smithay::backend::input::TabletToolEvent<LibinputInputBackend>,
) -> (TabletToolDescriptor, AxisFrame) {
    let tilt = event.tilt_x_has_changed() || event.tilt_y_has_changed();
    let axes = AxisFrame {
        pressure: event.pressure_has_changed().then(|| event.pressure()),
        distance: event.distance_has_changed().then(|| event.distance()),
        tilt: tilt.then(|| (event.tilt_x(), event.tilt_y())),
        rotation: event.rotation_has_changed().then(|| event.rotation()),
        slider: event.slider_has_changed().then(|| event.slider_position()),
        wheel: event.wheel_has_changed().then(|| (event.wheel_delta(), event.wheel_delta_discrete())),
    };
    (event.tool(), axes)
}

/// libinput's own limit for the factor of a flat profile.
const SLOWEST: f64 = 0.005;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_share_of_the_desktop_reaches_a_display_that_is_above_the_first_one() {
        let rects = [Rect::new(0., 0., 2560., 1440.), Rect::new(2560., -432., 2048., 1152.)];
        let at = |x, y| across(rects.into_iter(), (x, y));
        assert_eq!([at(0., 0.), at(1., 1.)], [Point::new(0., -432.), Point::new(4608., 1440.)]);
        assert_eq!(across([].into_iter(), (0.5, 0.5)), Point::new(0., 0.));
    }

    #[test]
    fn devices_that_do_not_come_back_are_tried_five_times_in_ten_seconds() {
        let mut tried_for = AGAIN;
        let mut tries = 0;
        while let Some(wait) = next_wait(tried_for) {
            tried_for += wait;
            tries += 1;
        }
        assert_eq!((tries, tried_for), (5, PATIENCE));
    }
}
