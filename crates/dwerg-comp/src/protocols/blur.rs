//! `ext-background-effect-v1`: an app draws a part of its window see-through and has what is behind that blurred.
//!
//! It does so only while it is told that there is blur, and has to hear and draw anew when that ends. Until it did, or
//! [`PATIENCE`] is over, its blur stays: text never lies on a sharp picture of what is behind.

use std::{sync::Arc, time::Duration};

use dwerg_layout::Rect;
use dwerg_scene::{Blur, Color, Material, NodeId};
use dwerg_settings::{Appearance, Scheme};
use smithay::{
    reexports::{
        wayland_protocols::ext::background_effect::v1::server::ext_background_effect_manager_v1::{
            Capability, ExtBackgroundEffectManagerV1,
        },
        wayland_server::{Client, DataInit, DisplayHandle, New, Resource, Weak, protocol::wl_surface::WlSurface},
    },
    utils::{Logical, Rectangle},
    wayland::{
        GlobalData, GlobalDispatch2,
        background_effect::{BackgroundEffectSurfaceCachedState, ExtBackgroundEffectHandler},
        compositor::{RectangleKind, RegionAttributes, with_states},
    },
};

use crate::{State, TimerId, surface::root_of};

/// How long an app has to draw what is not see-through any more.
const PATIENCE: Duration = Duration::from_millis(250);

/// Of the owner's popups, in logical pixels.
const RADIUS: f64 = 30.;

/// How many rectangles a region can have. Each frame goes through them, and one with more is taken for the box around it.
const MOST: usize = 128;

/// Further from its corner than any surface goes.
const FAR: i32 = 1 << 20;

pub(super) struct Effects {
    managers: Vec<Weak<ExtBackgroundEffectManagerV1>>,
    /// The machine is to use little power.
    saving: bool,
    stage: Stage,
    /// How it looked when there was blur last.
    look: Look,
}

/// How windows are blurred now.
#[derive(Clone, Copy, PartialEq)]
struct Look {
    blur: Blur,
    /// How much of it shows.
    strength: f64,
}

impl Look {
    fn new(Appearance { blur, style, .. }: &Appearance) -> Self {
        let brightness = if *style == Scheme::Dark { 0.6 } else { 1. };
        Self { blur: Blur { radius: RADIUS, brightness }, strength: blur.clamp(0., 1.) }
    }
}

enum Stage {
    On,
    /// Apps were told that there is no blur, and these windows have not been drawn anew since.
    Ending(TimerId, Vec<WlSurface>),
    Off,
}

struct Global;

impl Effects {
    pub fn new(display: &DisplayHandle, appearance: &Appearance) -> Self {
        display.create_global::<State, ExtBackgroundEffectManagerV1, _>(1, Global);
        let look = Look::new(appearance);
        let stage = if look.strength > 0. { Stage::On } else { Stage::Off };
        Self { managers: Vec::new(), saving: false, stage, look }
    }

    fn capabilities(&self) -> Capability {
        if matches!(self.stage, Stage::On) { Capability::Blur } else { Capability::empty() }
    }
}

impl State {
    /// Nothing is blurred while the machine is to use little power.
    pub fn save_power(&mut self, saving: bool) {
        self.protocols.effects.saving = saving;
        self.blur_changed();
    }

    /// Looks at what the settings say of blur, and tells the apps when there is none any more or again.
    pub(crate) fn blur_changed(&mut self) {
        let look = Look::new(&self.settings.appearance);
        let effects = &mut self.protocols.effects;
        let (on, was) = (look.strength > 0. && !effects.saving, matches!(effects.stage, Stage::On));
        let same = effects.look == look;
        if on {
            effects.look = look;
        }
        if on && !was {
            if let Stage::Ending(timer, _) = std::mem::replace(&mut effects.stage, Stage::On) {
                self.cancel(timer);
            }
        } else if was && !on {
            let seen = self.surfaces.trees().map(|(root, _)| root.clone());
            let seen = seen.filter(|root| !self.shown_on(root).is_empty() && self.asked_in(root).is_some()).collect();
            let timer = self.after(PATIENCE, Self::end_blur);
            self.protocols.effects.stage = Stage::Ending(timer, seen);
        } else {
            if on && !same {
                self.lay_blur();
            }
            return;
        }
        let effects = &mut self.protocols.effects;
        effects.managers.retain(Weak::is_alive);
        let said = effects.capabilities();
        effects.managers.iter().filter_map(|manager| manager.upgrade().ok()).for_each(|m| m.capabilities(said));
        self.lay_blur();
    }

    fn end_blur(&mut self) {
        let stage = std::mem::replace(&mut self.protocols.effects.stage, Stage::Off);
        if let Stage::Ending(_, late) = stage {
            for root in late.iter().filter(|root| root.is_alive()) {
                let app = self.xdg.window(root).map(|window| self.xdg.info(window).app_id).unwrap_or_default();
                tracing::warn!(%app, "an app did not draw its window anew when blur was taken away");
            }
        }
        self.lay_blur();
    }

    /// A surface was committed: its app has drawn since.
    pub(crate) fn note_drawn(&mut self, surface: &WlSurface) {
        if let Stage::Ending(_, late) = &mut self.protocols.effects.stage {
            let root = root_of(surface);
            late.retain(|other| *other != root);
        }
    }

    /// The lowest surface of a tree that asks for blur, and where it does. One without anything in its region asks for
    /// none, so it does not stand in the way of the next.
    fn asked_in(&self, root: &WlSurface) -> Option<(NodeId, Arc<[Rect]>)> {
        let mut seen = self.surfaces.seen_in(root).filter(|(surface, ..)| surface.is_alive());
        seen.find_map(|(surface, node, rect)| {
            let region = region(surface)?;
            self.note_rectangles(region.rects.len());
            Some((node, parts(&region, rect))).filter(|(_, parts)| !parts.is_empty())
        })
    }

    fn lay_blur(&mut self) {
        let roots: Vec<_> = self.surfaces.trees().map(|(root, _)| root.clone()).collect();
        roots.iter().for_each(|root| self.lay_blur_of(root));
        self.redraw_all();
    }

    /// Puts the blur behind the surfaces of a tree. Only the lowest that asks has it, so a window costs one blur however
    /// many surfaces it is made of.
    pub(crate) fn lay_blur_of(&mut self, root: &WlSurface) {
        let Effects { look: Look { blur, strength }, stage, .. } = &self.protocols.effects;
        let (blur, strength, on) = (*blur, *strength, !matches!(stage, Stage::Off));
        let asked = on.then(|| self.asked_in(root)).flatten();
        let nodes: Vec<_> = self.surfaces.seen_in(root).map(|(_, node, _)| node).collect();
        for id in nodes {
            let region = asked.as_ref().filter(|(node, _)| *node == id).map(|(_, parts)| parts.clone());
            if let Some(node) = self.scene.node_mut(id) {
                node.material =
                    region.is_some().then(|| Material { color: Color::default(), blur: Some(blur), border: None });
                node.blurred = strength.into();
                node.region = region;
            }
        }
    }
}

/// What the last commit of a surface says of the blur behind it.
fn region(surface: &WlSurface) -> Option<RegionAttributes> {
    with_states(surface, |states| {
        let has = states.cached_state.has::<BackgroundEffectSurfaceCachedState>();
        has.then(|| states.cached_state.get::<BackgroundEffectSurfaceCachedState>().current().blur_region.clone())?
    })
}

/// The parts of a surface at this place that ask for blur, from the surface's corner.
pub(crate) fn blurred_parts(surface: &WlSurface, rect: Rect) -> Option<Arc<[Rect]>> {
    region(surface).map(|region| parts(&region, rect))
}

/// The parts of a region that are in a surface of this size.
fn parts(region: &RegionAttributes, Rect { width, height, .. }: Rect) -> Arc<[Rect]> {
    let whole = Rectangle::from_size((width.ceil() as i32, height.ceil() as i32).into());
    let inside = region.rects.iter().filter_map(|(_, part)| part.intersection(whole)).filter(|part| !part.is_empty());
    inside.map(|part| Rect::new(part.loc.x.into(), part.loc.y.into(), part.size.w.into(), part.size.h.into())).collect()
}

/// The same region of rectangles that do not overlap, or the box around it when those would be too many. Done once for what an
/// app says, however often it is used.
fn reduce(region: &mut RegionAttributes) {
    // The numbers are the app's, so nothing is added to them before they are cut off where no surface goes.
    let inside = |rect: &Rectangle<i32, Logical>| {
        let (left, top) = (rect.loc.x.clamp(0, FAR), rect.loc.y.clamp(0, FAR));
        let (right, bottom) = (rect.loc.x.saturating_add(rect.size.w), rect.loc.y.saturating_add(rect.size.h));
        Rectangle::from_extremities((left, top), (right.clamp(left, FAR), bottom.clamp(top, FAR)))
    };
    let mut parts: Vec<Rectangle<i32, Logical>> = Vec::new();
    if region.rects.len() <= MOST {
        for (kind, rect) in &region.rects {
            parts = Rectangle::subtract_rects_many(parts, [inside(rect)]);
            if matches!(kind, RectangleKind::Add) {
                parts.push(inside(rect));
            }
        }
    }
    if region.rects.len() > MOST || parts.len() > MOST {
        let added = region.rects.iter().filter(|(kind, _)| matches!(kind, RectangleKind::Add));
        parts = added.map(|(_, rect)| inside(rect)).reduce(Rectangle::merge).into_iter().collect();
    }
    region.rects = parts.into_iter().map(|part| (RectangleKind::Add, part)).collect();
}

impl ExtBackgroundEffectHandler for State {
    fn set_blur_region(&mut self, surface: WlSurface, _: RegionAttributes) {
        with_states(&surface, |states| {
            let mut state = states.cached_state.get::<BackgroundEffectSurfaceCachedState>();
            if let Some(region) = &mut state.pending().blur_region {
                self.note_rectangles(region.rects.len());
                reduce(region);
            }
        });
    }
}

impl GlobalDispatch2<ExtBackgroundEffectManagerV1, State> for Global {
    fn bind(
        &self,
        state: &mut State,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ExtBackgroundEffectManagerV1>,
        init: &mut DataInit<'_, State>,
    ) {
        let manager = init.init(resource, GlobalData);
        let effects = &mut state.protocols.effects;
        manager.capabilities(effects.capabilities());
        effects.managers.retain(Weak::is_alive);
        effects.managers.push(manager.downgrade());
    }
}
