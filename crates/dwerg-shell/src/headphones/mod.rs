//! Pointer hold and live readings follow FormalShell (MIT, Copyright (c) 2026 Kyan de Sutter).
mod draw;

use super::Quick;
use crate::{
    look::Look,
    osd,
    surface::{Role, State, Surface, SurfaceEvent, SurfaceOptions, open_surface},
};
use dwerg_services::{
    headphones::{Battery, Event, Events, Headset},
    machine::bluetooth::{Device, DeviceState},
};
use dwerg_ui::gpui::{App, AppContext, Context, DisplayId, Entity, FocusHandle, Task, WeakEntity};
use std::{collections::HashSet, time::Duration};

#[derive(Default)]
pub(crate) struct Moments {
    pub(crate) auto: bool,
    pub(super) request: Option<String>,
    pub(super) selected: Option<Headset>,
    history: Events,
    pending: Option<(Picture, Task<()>)>,
    connecting: HashSet<String>,
    view: Option<Entity<View>>,
}

impl Moments {
    pub(super) fn new(auto: bool) -> Self {
        Self { auto, ..Default::default() }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Line {
    Offer,
    Connecting,
    Connected,
    Failed,
    Low(Battery),
}

impl Line {
    fn button(self) -> bool {
        matches!(self, Self::Offer | Self::Failed)
    }

    fn text(self) -> &'static str {
        match self {
            Self::Offer => "Connect",
            Self::Connecting => "Connecting…",
            Self::Connected => "Connected",
            Self::Failed => "Connect failed",
            Self::Low(_) => "Battery low",
        }
    }

    fn status(self) -> &'static str {
        match self {
            Self::Offer => "Nearby",
            Self::Low(Battery::Left) => "Left bud low",
            Self::Low(Battery::Right) => "Right bud low",
            Self::Low(Battery::Both) => "Both buds low",
            _ => self.text(),
        }
    }

    fn allowed(self, panel: bool, locked: bool, quiet: bool) -> bool {
        !panel && !locked && (!quiet || matches!(self, Self::Low(_)))
    }
}

#[derive(Clone)]
struct Picture {
    set: Headset,
    name: String,
    line: Line,
}

impl Quick {
    pub(super) fn follow_headphones(&mut self, cx: &mut Context<Self>) {
        let known = &self.facts.machine;
        let mut changes = Vec::new();
        self.moments.history.hear(known, self.moments.auto, |device, event, set| {
            changes.push((device.clone(), event, set));
        });
        if let Some(view) = &self.moments.view
            && let Some(pic) = view.read(cx).current()
            && !known.bluetooth.devices.iter().any(|d| d.path == pic.set.path)
        {
            self.hide_moment(cx);
        }
        for (device, event, set) in changes {
            let picture = |line| Picture { set: set.clone(), name: device.label().to_owned(), line };
            if let Some((pending, _)) = &mut self.moments.pending
                && pending.set.path == device.path
            {
                if event == Event::Reading && device.connected {
                    pending.set = set;
                    continue;
                }
                self.moments.pending = None;
            }
            match event {
                Event::Connect => self.connect_buds(device.clone(), set, cx),
                Event::Offer => self.show_moment(picture(Line::Offer), cx),
                Event::Connected
                    if set.model.is_empty() && set.single.is_none() && set.left.is_none() && set.right.is_none() =>
                {
                    if !self.allowed(Line::Connected, cx) {
                        continue;
                    }
                    // BlueZ can announce the link before the first battery report.
                    let wait = cx.spawn(async move |quick, cx| {
                        cx.background_executor().timer(Duration::from_millis(300)).await;
                        quick
                            .update(cx, |quick, cx| {
                                if let Some((picture, _)) = quick.moments.pending.take() {
                                    quick.show_moment(picture, cx);
                                }
                            })
                            .ok();
                    });
                    self.moments.pending = Some((picture(Line::Connected), wait));
                }
                Event::Connected => self.show_moment(picture(Line::Connected), cx),
                Event::Low(part) => self.show_moment(picture(Line::Low(part)), cx),
                Event::Reading | Event::Disconnected => {
                    let Some(view) = &self.moments.view else { continue };
                    view.update(cx, |view, cx| {
                        if !view.visible || view.picture.set.path != device.path {
                            return;
                        }
                        if event == Event::Disconnected {
                            view.hide();
                        } else if view.picture.set != set {
                            view.picture.set = set;
                            cx.notify();
                        }
                    });
                }
            }
        }
    }

    fn allowed(&self, line: Line, cx: &App) -> bool {
        line.allowed(
            self.is_open && self.headphones.open.is_some(),
            self.shown.desktop.read(cx).locked,
            self.shown.notices.read(cx).is_quiet(),
        )
    }

    pub(super) fn check_moment(&mut self, cx: &mut App) {
        if !self.allowed(Line::Connected, cx) {
            self.moments.pending = None;
        }
        if let Some(view) = &self.moments.view
            && !self.allowed(view.read(cx).picture.line, cx)
        {
            self.hide_moment(cx);
        }
    }

    pub(crate) fn focus_moment(&mut self, cx: &mut Context<Self>) {
        if let Some(view) = &self.moments.view {
            view.update(cx, View::focus_connect);
        }
    }

    pub(super) fn hide_moment(&mut self, cx: &mut App) {
        self.moments.pending = None;
        if let Some(view) = &self.moments.view {
            view.update(cx, |view, _| view.hide());
        }
    }

    fn show_moment(&mut self, picture: Picture, cx: &mut Context<Self>) {
        self.moments.pending = None;
        if !self.allowed(picture.line, cx) {
            return;
        }
        let Some(display) = self.shown.desktop.read(cx).in_use(cx).or_else(|| cx.displays().first().map(|d| d.id()))
        else {
            return;
        };
        if let Some(view) = &self.moments.view {
            let current = view.read(cx);
            if cx.find_display(current.display).is_none() || !current.visible && current.display != display {
                if let Some(surface) = &current.surface {
                    surface.window().update(cx, |_, window, _| window.remove_window()).ok();
                }
                self.moments.view = None;
            }
        }
        if self.moments.view.is_none() {
            match View::make(cx.weak_entity(), picture.clone(), display, cx) {
                Ok(view) => self.moments.view = Some(view),
                Err(error) => tracing::error!("cannot open headphone OSD: {error:#}"),
            }
        }
        if let Some(view) = &self.moments.view {
            view.update(cx, |view, cx| view.show(picture, cx));
        }
    }

    pub(super) fn connect_buds(&mut self, device: Device, set: Headset, cx: &mut Context<Self>) {
        if device.connected
            || !device.paired
            || device.state != DeviceState::Disconnected
            || !self.moments.connecting.insert(device.path.clone())
        {
            return;
        }
        let picture = Picture { set, name: device.label().to_owned(), line: Line::Connecting };
        self.show_moment(picture.clone(), cx);
        let path = device.path.clone();
        let reply = self.shown.machine.update(cx, |machine, cx| machine.connect_headset(device, cx));
        cx.spawn(async move |quick, cx| {
            let result = reply.await;
            quick
                .update(cx, |quick, cx| {
                    quick.moments.connecting.remove(&path);
                    match result {
                        Ok(Some(told)) => quick.shown.machine.update(cx, |machine, cx| machine.hear(told, cx)),
                        Err(_)
                            if quick.facts.machine.bluetooth.devices.iter().any(|d| d.path == path && !d.connected) =>
                        {
                            quick.show_moment(Picture { line: Line::Failed, ..picture }, cx);
                        }
                        _ => {}
                    }
                })
                .ok();
        })
        .detach();
    }

    fn clicked(&mut self, set: Headset, connect: bool, cx: &mut Context<Self>) {
        let Some(device) = self.facts.machine.bluetooth.devices.iter().find(|d| d.path == set.path) else { return };
        if connect {
            self.connect_buds(device.clone(), set, cx);
        } else {
            self.moments.request = Some(set.path.clone());
            self.moments.selected = Some(set);
            self.shown.status.update(cx, |status, cx| {
                status.request_headphones = Some(true);
                cx.notify();
            });
            if !self.is_open {
                self.shown.desktop.read(cx).toggle(super::NAME);
            }
        }
    }
}

struct View {
    quick: WeakEntity<Quick>,
    display: DisplayId,
    surface: Option<Surface>,
    picture: Picture,
    visible: bool,
    held: bool,
    focus: Option<FocusHandle>,
    opens: bool,
    timer: Option<Task<()>>,
}

impl View {
    fn make(
        quick: WeakEntity<Quick>,
        picture: Picture,
        display: DisplayId,
        cx: &mut App,
    ) -> anyhow::Result<Entity<Self>> {
        let view = cx.new(|_| Self {
            quick,
            display,
            surface: None,
            picture,
            visible: false,
            held: false,
            focus: None,
            opens: false,
            timer: None,
        });
        let heard = view.downgrade();
        let listener = move |event, cx: &mut App| {
            heard
                .update(cx, |view, cx| match event {
                    SurfaceEvent::Update(serial) => {
                        view.hide();
                        if let Some(surface) = &view.surface {
                            surface.ready(serial);
                        }
                        cx.notify();
                    }
                    SurfaceEvent::Settled(State::Closed) if !view.visible => cx.notify(),
                    _ => {}
                })
                .ok();
        };
        let options = SurfaceOptions {
            name: "headphones".into(),
            role: Role::Osd,
            display: Some(display),
            size: osd::whole(&Look::of(cx).desktop),
        };
        let surface = open_surface(cx, options, listener, |_, _| view.clone())?;
        view.update(cx, |view, _| view.surface = Some(surface));
        Ok(view)
    }

    fn current(&self) -> Option<&Picture> {
        self.visible.then_some(&self.picture)
    }

    fn show(&mut self, picture: Picture, cx: &mut Context<Self>) {
        self.release_keyboard();
        self.opens |= !self.visible;
        self.visible = true;
        self.picture = picture;
        self.expire(if self.picture.line.button() || self.picture.line == Line::Connecting { 6 } else { 3 }, cx);
        cx.notify();
    }

    fn expire(&mut self, seconds: u64, cx: &mut Context<Self>) {
        self.timer = None;
        if self.held || self.focus.is_some() || !self.visible {
            return;
        }
        self.timer = Some(cx.spawn(async move |view, cx| {
            cx.background_executor().timer(Duration::from_secs(seconds)).await;
            view.update(cx, |view, _| view.hide()).ok();
        }));
    }

    fn focus_connect(&mut self, cx: &mut Context<Self>) {
        let Some(surface) = self.surface.clone().filter(|_| self.visible && self.picture.line.button()) else {
            return;
        };
        let focus = cx.focus_handle().tab_stop(true);
        self.timer = None;
        self.focus = Some(focus.clone());
        surface.set_keyboard(true);
        cx.defer(move |cx| {
            surface.window().update(cx, |_, window, cx| window.focus(&focus, cx)).ok();
        });
        cx.notify();
    }

    fn release_keyboard(&mut self) {
        if self.focus.take().is_some()
            && let Some(surface) = &self.surface
        {
            surface.set_keyboard(false);
        }
    }

    fn hide(&mut self) {
        self.release_keyboard();
        self.timer = None;
        self.held = false;
        self.opens = false;
        if std::mem::take(&mut self.visible)
            && let Some(surface) = &self.surface
        {
            surface.close();
        }
    }

    fn click(&mut self, connect: bool, cx: &mut Context<Self>) {
        if !self.visible {
            return;
        }
        let set = self.picture.set.clone();
        if !connect {
            self.hide();
        }
        let quick = self.quick.clone();
        cx.defer(move |cx| {
            quick.update(cx, |quick, cx| quick.clicked(set, connect, cx)).ok();
        });
    }
}
