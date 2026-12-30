use super::{Sample, Surface};
use crate::{look::Look, surface};
use anyhow::Context as _;
use dwerg_ui::gpui::{AnyWindowHandle, App, AppContext, Entity, Pixels, Size, size};
use nd_gpui::gpui_linux::{SurfaceRoleEvents, SurfaceRoleObject, surface_role};
use std::{
    cell::{Cell, OnceCell},
    rc::Rc,
};
use wayland_client::protocol::wl_subsurface::WlSubsurface;

pub(super) const HEIGHT: f32 = 224.;
pub(super) const WIDTH: f32 = super::view::WIDTH - 44.;

pub(super) struct Chart {
    pub sample: Sample,
    pub gpu: Option<(String, Option<String>)>,
}

struct Child(WlSubsurface);
impl SurfaceRoleObject for Child {
    fn set_size(&self, _: Size<Pixels>) {}
    fn ack_configure(&self, _: u32) {}
    fn destroy(&self) {
        self.0.destroy();
    }
}

pub(super) struct Graph {
    window: AnyWindowHandle,
    child: WlSubsurface,
    events: SurfaceRoleEvents,
    size: Cell<Size<Pixels>>,
    chart: Entity<Chart>,
}

impl Graph {
    pub fn open(parent: &Surface, cx: &mut App) -> anyhow::Result<Self> {
        let make = parent.child(cx)?;
        let made = Rc::new(OnceCell::new());
        let style = &Look::of(cx).desktop;
        let first = size(style.em(WIDTH), style.em(HEIGHT));
        let position = (style.em(22.).as_f32().round() as i32, style.em(68.).as_f32().round() as i32);
        let kind = surface_role("Game graph", {
            let made = made.clone();
            move |context| {
                let child = make(&context.surface)?;
                child.set_position(position.0, position.1);
                context.events.configure(1, Some(context.size));
                let _ = made.set((child.clone(), context.events));
                Ok(Box::new(Child(child)))
            }
        });
        let chart = cx.new(|_| Chart { sample: Sample::default(), gpu: None });
        let view = chart.clone();
        let window = cx.open_window(surface::window(kind, first), move |window, _| {
            window.set_prewarmed(true);
            view
        })?;
        let (child, events) = made.get().context("missing game graph")?.clone();
        Ok(Self { window: window.into(), child, events, size: Cell::new(first), chart })
    }

    pub fn fit(&self, em: impl Fn(f32) -> Pixels) {
        let wanted = size(em(WIDTH), em(HEIGHT));
        if self.size.replace(wanted) != wanted {
            self.child.set_position(em(22.).as_f32().round() as i32, em(68.).as_f32().round() as i32);
            self.events.configure(1, Some(wanted));
        }
    }

    pub fn update(&self, sample: &Sample, cx: &mut App) {
        self.chart.update(cx, |chart, cx| {
            if chart.sample.card != sample.card {
                chart.gpu = None;
            }
            if !sample.card.is_empty() && chart.sample.card != sample.card {
                let card = sample.card.clone();
                let driver = sample.driver.clone();
                let request = card.clone();
                let read = cx.background_spawn(async move { super::gpu::description(&request, &driver) });
                cx.spawn(async move |this, cx| {
                    let description = read.await;
                    this.update(cx, |chart, cx| {
                        if chart.sample.card == card && chart.gpu != description {
                            chart.gpu = description;
                            cx.notify();
                        }
                    })
                    .ok();
                })
                .detach();
            }
            if chart.sample != *sample {
                chart.sample.clone_from(sample);
                cx.notify();
            }
        });
    }

    pub fn close(self, cx: &mut App) {
        self.window.update(cx, |_, window, _| window.remove_window()).ok();
    }
}
