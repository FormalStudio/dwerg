//! An app that is taken out of its place in the dash: to another place among the pinned ones, or onto the button of the
//! app grid, which takes it from them. The compositor carries its icon, and the dash makes room for it.

use std::time::{Duration, Instant};

use dwerg_ui::gpui::{
    App, AppContext, Bounds, Context, IntoElement, MouseButton, MouseUpEvent, ParentElement, Pixels, PlatformInput,
    Point, Render, SharedString, Size, Styled, Task, Window, div, point, px, size,
};

use super::{Dash, Item, Layout};
use crate::{
    apps::Offer,
    icon::AppIcon,
    surface::{Drag, DragEvent, Role, Surface, SurfaceOptions, open_surface},
};

/// How far the pointer goes from where it was pressed before it takes the app along.
const SLOP: f64 = 6.;
/// How long the hand is over the same place before there is room, so that a quick pass does not make a wave.
const RESTS: Duration = Duration::from_millis(80);
/// How much of the app is left in its place while it can come back to it.
const DIMMED: f32 = 0.34;
/// This near to an end of the apps they scroll after a while, faster the nearer it is, up to so many pixels in a second.
const NEAR: Pixels = px(48.);
const SCROLLS_AFTER: Duration = Duration::from_millis(200);
const FASTEST: f32 = 1200.;

/// The numbers of the places where it can be let go.
pub(super) const APPS: u32 = 0;
pub(super) const BUTTON: u32 = 1;

/// These places in the picture.
pub(super) type Targets = Vec<(u32, Bounds<Pixels>)>;

/// Where an app was pressed that the pointer may take along.
pub(super) struct Press {
    pub id: SharedString,
    pub at: Point<Pixels>,
}

/// What the hand is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Over {
    /// Nothing that would change something.
    Nothing,
    /// The place before this app, or after the last pinned one.
    Place(usize),
    /// The button of the app grid.
    Button,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// The icon draws its first picture.
    Lifted,
    Held,
    /// On its way back.
    Home,
    /// On its way to the place that is free for it.
    SetDown,
}

/// The app that is carried.
pub(super) struct Carry {
    id: SharedString,
    icon: Surface,
    drag: Option<Drag>,
    phase: Phase,
    /// Its own place in the dash, as the compositor knows it.
    home: Bounds<Pixels>,
    /// The place it can be let go in, and how far from the left the hand is in it.
    hand: Option<(u32, Pixels)>,
    over: Over,
    /// The place that is open.
    gap: Option<usize>,
    opens: Option<Task<()>>,
    /// Since when the hand is near an end of the apps, and when they were scrolled last.
    scrolls: Option<[Instant; 2]>,
}

impl Carry {
    /// How much of an app is in its place.
    pub(super) fn leaves(&self, id: &SharedString) -> f32 {
        match self.phase {
            _ if self.id != *id => 1.,
            Phase::Lifted => 1.,
            Phase::Held | Phase::Home => DIMMED,
            Phase::SetDown => 0.,
        }
    }

    pub(super) fn gap(&self) -> Option<usize> {
        self.gap
    }

    /// Whether to let go now would take it from the pinned ones.
    pub(super) fn unpins(&self) -> bool {
        self.over == Over::Button
    }
}

/// The picture that is carried.
struct Picture {
    icon: AppIcon,
}

impl Render for Picture {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.icon.draw())
    }
}

impl Dash {
    /// The pointer moved with its button down.
    pub(super) fn pull(&mut self, to: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let far = self.press.as_ref().is_some_and(|press| (to - press.at).magnitude() > SLOP);
        let Some(press) = self.press.take_if(|_| far) else { return };
        if self.carry.is_none()
            && let Err(error) = self.lift(press, window, cx)
        {
            tracing::error!("the pointer can not take an app along: {error:#}");
        }
    }

    fn lift(&mut self, press: Press, window: &mut Window, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let layout = self.layout(window, cx);
        let entries = self.apps.read(cx).entries();
        let Some(index) = entries.iter().position(|entry| entry.id == press.id) else { return Ok(()) };
        let place = layout.icon(index);
        let icon = AppIcon::new(&entries[index].icon, layout.shape.icon(), window, cx);
        let options =
            SurfaceOptions { role: Role::DragIcon, name: "".into(), display: Some(self.display), size: place.size };
        let dash = cx.weak_entity();
        let held = press.at - place.origin;
        let icon = open_surface(
            cx,
            options,
            |_, _| {},
            move |window, cx| {
                // This is called before the first frame is committed, and what it spawns runs after that.
                window.on_next_frame(move |_, cx| {
                    cx.spawn(async move |cx| {
                        if let Err(error) = dash.update(cx, |dash, cx| dash.hand_over(held, cx)) {
                            tracing::debug!("the dash went while an app was lifted: {error}");
                        }
                    })
                    .detach();
                });
                cx.new(|_| Picture { icon })
            },
        )?;
        self.carry = Some(Carry {
            id: press.id,
            icon,
            drag: None,
            phase: Phase::Lifted,
            home: place,
            hand: None,
            over: Over::Nothing,
            gap: None,
            opens: None,
            scrolls: None,
        });
        self.forget_press(window, cx);
        cx.notify();
        Ok(())
    }

    /// No release reaches GPUI after the compositor has taken the pointer. Without one the item would stay pressed.
    fn forget_press(&self, window: &Window, cx: &mut Context<Self>) {
        let window = window.window_handle();
        cx.defer(move |cx| {
            let release =
                MouseUpEvent { button: MouseButton::Left, position: point(px(-1.), px(-1.)), ..Default::default() };
            let done = window.update(cx, |_, window, cx| window.dispatch_event(PlatformInput::MouseUp(release), cx));
            if let Err(error) = done {
                tracing::debug!("the dash went while an app was lifted: {error}");
            }
        });
    }

    /// Has the compositor take the icon, which has its picture now.
    fn hand_over(&mut self, held: Point<Pixels>, cx: &mut Context<Self>) {
        let (Some(carry), Some(surface)) = (&mut self.carry, self.surface.clone()) else { return };
        let (dash, window) = (cx.weak_entity(), surface.window());
        carry.phase = Phase::Held;
        carry.drag = surface.start_drag(&carry.icon, held, cx, move |event, cx| {
            let told = window.update(cx, |_, window, cx| dash.update(cx, |dash, cx| dash.carried(event, window, cx)));
            if let Err(error) = told.and_then(|told| told) {
                tracing::debug!("the dash went while an app was carried: {error}");
            }
        });
        if carry.drag.is_none() {
            self.end_carry(cx);
        }
        cx.notify();
    }

    fn end_carry(&mut self, cx: &mut Context<Self>) {
        let Some(carry) = self.carry.take() else { return };
        cx.notify();
        cx.defer(move |cx| {
            if let Err(error) = carry.icon.window().update(cx, |_, window, _| window.remove_window()) {
                tracing::debug!("the carried icon went before: {error}");
            }
        });
    }

    fn carried(&mut self, event: DragEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(carry) = &mut self.carry else { return };
        match event {
            DragEvent::Over { surface, target, x, .. } => {
                let here = surface.is_some() && surface.as_ref() == self.surface.as_ref().map(Surface::role);
                carry.hand = here.then_some((target, px(x as f32)));
                self.look_below_hand(window, cx);
                // Only a frame finds that the hand is near an end.
                if self.layout(window, cx).shape.overflow() > px(0.) {
                    cx.notify();
                }
            }
            DragEvent::Dropped => self.set_down(window, cx),
            DragEvent::Cancelled => {
                (carry.phase, carry.hand) = (Phase::Home, None);
                self.look_below_hand(window, cx);
            }
            DragEvent::Landed => self.end_carry(cx),
            _ => {}
        }
    }

    /// Opens the place that the hand is over once it rests there, and closes the one before.
    fn look_below_hand(&mut self, window: &Window, cx: &mut Context<Self>) {
        let over = self.over(window, cx);
        let Some(carry) = &mut self.carry else { return };
        if over == carry.over {
            return;
        }
        let before = std::mem::replace(&mut carry.over, over);
        carry.opens = None;
        let Over::Place(place) = over else {
            carry.gap = None;
            cx.notify();
            return;
        };
        if before == Over::Button {
            cx.notify();
        }
        carry.opens = Some(cx.spawn(async move |dash, cx| {
            cx.background_executor().timer(RESTS).await;
            let opened = dash.update(cx, |dash, cx| {
                if let Some(carry) = &mut dash.carry {
                    carry.gap = Some(place);
                    cx.notify();
                }
            });
            if let Err(error) = opened {
                tracing::debug!("the dash went while an app was carried: {error}");
            }
        }));
    }

    fn over(&self, window: &Window, cx: &App) -> Over {
        let Some(carry) = &self.carry else { return Over::Nothing };
        let entries = self.apps.read(cx).entries();
        let [pinned, _] = self.apps.read(cx).counts();
        let own = entries[..pinned].iter().position(|entry| entry.id == carry.id);
        let x = match carry.hand {
            None => return Over::Nothing,
            Some((BUTTON, _)) => return if own.is_some() { Over::Button } else { Over::Nothing },
            Some((_, x)) => x,
        };
        let layout = self.layout(window, cx);
        let beyond = |index: usize| {
            let middle = layout.app(index) + layout.shape.tile() / 2.;
            if layout.rtl { x < middle } else { x > middle }
        };
        if entries.iter().all(|entry| entry.id != carry.id || !entry.installed) {
            return Over::Nothing;
        }
        let place = (0..pinned).filter(|index| beyond(*index)).count();
        let stays = match own {
            Some(own) => place == own || place == own + 1,
            // Among those that only run there is no order to make.
            None => pinned < entries.len() && beyond(pinned),
        };
        if stays { Over::Nothing } else { Over::Place(place) }
    }

    /// It was let go.
    fn set_down(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(carry) = &mut self.carry else { return };
        let (id, over) = (carry.id.clone(), std::mem::replace(&mut carry.over, Over::Nothing));
        (carry.gap, carry.opens, carry.hand) = (None, None, None);
        cx.notify();
        match over {
            Over::Nothing => {
                carry.phase = Phase::Home;
                carry.finish(None);
            }
            Over::Button => {
                carry.finish(Some(Bounds::default()));
                self.apps.update(cx, |apps, cx| apps.take(&id, &Offer::Unpin, cx));
                self.end_carry(cx);
            }
            Over::Place(place) => {
                carry.phase = Phase::SetDown;
                self.glide.keep(|spot| *spot != super::Spot::App(id.clone()));
                self.apps.update(cx, |apps, cx| {
                    let before = apps.entries().get(place).filter(|entry| entry.pinned).map(|entry| entry.id.clone());
                    apps.pin(&id, before.as_deref(), cx);
                });
                let layout = self.layout(window, cx);
                let index = self.apps.read(cx).entries().iter().position(|entry| entry.id == id);
                if let Some(carry) = &self.carry {
                    carry.finish(index.map(|index| layout.icon(index)));
                }
            }
        }
    }

    /// Scrolls the apps while the hand is near one of their ends. True while there is more to come.
    pub(super) fn scroll_below_hand(&mut self, layout: &Layout, window: &Window, cx: &mut Context<Self>) -> bool {
        let Some(carry) = &mut self.carry else { return false };
        let all = layout.shape.overflow();
        let Some((_, x)) = carry.hand.filter(|(target, _)| *target == APPS && all > px(0.)) else { return false };
        let near = |far: Pixels| 1. - (far / NEAR).clamp(0., 1.);
        let (left, right) = (near(x - layout.list()), near(layout.list() + layout.shape.room() - x));
        let onwards = if layout.rtl { left - right } else { right - left };
        let more = if onwards > 0. { self.scrolled < all } else { onwards < 0. && self.scrolled > px(0.) };
        if !more {
            carry.scrolls = None;
            return false;
        }
        let now = Instant::now();
        let [since, last] = carry.scrolls.get_or_insert([now; 2]);
        let passed = now - std::mem::replace(last, now);
        if now - *since >= SCROLLS_AFTER {
            let by = px(onwards * FASTEST * passed.as_secs_f32());
            self.scrolled = (self.scrolled + by).clamp(px(0.), all);
            self.look_below_hand(window, cx);
        }
        true
    }

    /// Tells the compositor where the carried app's own place is, which another one can have moved, or the hand that
    /// scrolls. An app that is refused flies there, and to the end where it is out of sight otherwise.
    pub(super) fn tell_home(&mut self, window: &Window, cx: &App) {
        let layout = self.layout_with(None, window, cx);
        let Some(carry) = &mut self.carry else { return };
        let entries = self.apps.read(cx).entries();
        let Some(index) = entries.iter().position(|entry| entry.id == carry.id) else { return };
        let icon = layout.icon(index);
        let (middle, left, right) = (icon.center(), layout.list(), layout.list() + layout.room());
        let home = if middle.x < left || middle.x > right {
            Bounds { origin: point(middle.x.clamp(left, right), middle.y), size: Size::default() }
        } else {
            icon
        };
        if let Some(drag) = carry.drag.as_ref().filter(|_| carry.home != home) {
            drag.set_home(home);
            carry.home = home;
        }
    }

    /// The places where the carried app can be let go, in the picture.
    pub(super) fn targets(&self, layout: &Layout, high: Pixels, wide: Pixels, cx: &App) -> Targets {
        let Some(carry) = &self.carry else { return Vec::new() };
        let all = Bounds { origin: point(px(0.), px(0.)), size: size(wide, high) };
        let pinned = self.apps.read(cx).entries().iter().any(|entry| entry.pinned && entry.id == carry.id);
        let (button, pad) = (layout.button(), layout.shape.padding());
        let button = Bounds {
            origin: point(button - pad / 2., px(0.)),
            size: Size { width: layout.shape.tile() + pad, height: high },
        };
        std::iter::once((APPS, all)).chain(pinned.then_some((BUTTON, button))).collect()
    }

    /// The item that shows that it is in use while an app is carried.
    pub(super) fn below_hand(&self) -> Option<Item> {
        self.carry.as_ref().filter(|carry| carry.unpins()).map(|_| Item::Grid)
    }
}

impl Carry {
    fn finish(&self, place: Option<Bounds<Pixels>>) {
        if let Some(drag) = &self.drag {
            drag.finish(place);
        }
    }
}
