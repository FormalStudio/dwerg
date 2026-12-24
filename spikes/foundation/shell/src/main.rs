//! The shell side of the spike: a panel, a dash and a popup as three GPUI windows with a shell role.
//! Keys arrive on the panel. f1 redraws it, f2 toggles the popup, f3 blocks the main thread for half
//! a second, f5 switches between compositor-owned and client-drawn popup animation. f6 runs a six-bar
//! spectrum at 30 Hz in a surface of its own, f7 the same bars inside the panel.
use std::time::{Duration, Instant};

use gpui::{
    AnyWindowHandle, App, AppContext, Bounds, Context, Entity, FocusHandle, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, Styled, Task, Window, WindowBackgroundAppearance, WindowBounds, WindowKind,
    WindowOptions, div, prelude::FluentBuilder, px, rgb, rgba, size,
};

struct Panel {
    focus: FocusHandle,
    marked: bool,
    popup: Option<(AnyWindowHandle, Entity<Popup>)>,
    cold: bool,
    client_anim: bool,
    open: bool,
    meter: Option<AnyWindowHandle>,
    bars: Option<Task<()>>,
}

/// Redraws a view 30 times a second for as long as the task is kept.
fn tick<T: 'static>(cx: &mut Context<T>) -> Task<()> {
    cx.spawn(async move |view, cx| {
        loop {
            cx.background_executor().timer(Duration::from_nanos(33_333_333)).await;
            if view.update(cx, |_, cx| cx.notify()).is_err() {
                return;
            }
        }
    })
}

fn bars() -> impl IntoElement {
    let t = std::time::SystemTime::UNIX_EPOCH.elapsed().unwrap().as_secs_f64();
    div().h(px(24.)).flex().items_center().gap(px(3.)).children((0..6).map(move |i| {
        let level = (t * (5. + i as f64 * 1.7)).sin().abs() as f32;
        div().w(px(4.)).h(px(4. + 18. * level)).rounded(px(2.)).bg(rgb(0xffffff))
    }))
}

struct Meter(#[allow(dead_code)] Task<()>);

impl Render for Meter {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        bars()
    }
}

impl Panel {
    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "f1" => {
                self.marked = !self.marked;
                cx.notify();
            }
            "f2" => {
                self.open = !self.open;
                let open = self.open;
                if self.cold {
                    if open {
                        self.popup = Some(open_popup(cx));
                    } else if let Some((handle, _)) = self.popup.take() {
                        handle.update(cx, |_, window, _| window.remove_window()).ok();
                        return;
                    }
                }
                let Some((handle, view)) = self.popup.clone() else { return };
                let client_anim = self.client_anim;
                handle
                    .update(cx, |_, window, cx| {
                        window.set_shell_visible(open);
                        if client_anim {
                            view.update(cx, |popup, cx| {
                                popup.anim = Some((Instant::now(), open));
                                cx.notify();
                            });
                        }
                    })
                    .ok();
            }
            "f3" => std::thread::sleep(Duration::from_millis(500)),
            "f6" => match self.meter.take() {
                Some(handle) => drop(handle.update(cx, |_, window, _| window.remove_window())),
                None => {
                    let made = cx.open_window(options("meter", 44., 24.), |_, cx| cx.new(|cx| Meter(tick(cx))));
                    self.meter = Some(made.unwrap().into());
                }
            },
            "f7" => {
                self.bars = if self.bars.is_some() { None } else { Some(tick(cx)) };
                cx.notify();
            }
            "f5" => self.client_anim = !self.client_anim,
            _ => {}
        }
    }
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .size_full()
            .flex()
            .items_center()
            .justify_between()
            .px_3()
            .bg(rgb(if self.marked { 0x303040 } else { 0x000000 }))
            .text_color(rgb(0xffffff))
            .text_size(px(14.))
            .child(div().w(px(48.)).h(px(8.)).rounded(px(4.)).bg(rgb(0xffffff)))
            .child("Thu Dec 24  09:41")
            .when(self.bars.is_some(), |d| d.child(bars()))
            .child(div().flex().gap_2().child("en").child("78 %").child("Wi-Fi"))
    }
}

struct Dash;

impl Render for Dash {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let colors = [0x3584e4, 0x33d17a, 0xf6d32d, 0xff7800, 0xe01b24, 0x9141ac, 0x986a44, 0x77767b];
        div().size_full().flex().items_center().justify_center().gap_2().rounded(px(28.)).bg(rgba(0x3a3a3aff)).children(
            colors.into_iter().enumerate().map(|(i, c)| {
                div()
                    .size(px(64.))
                    .rounded(px(14.))
                    .bg(rgb(c))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(0xffffff))
                    .text_size(px(24.))
                    .child(["F", "T", "M", "W", "C", "P", "D", "S"][i])
            }),
        )
    }
}

struct Popup {
    anim: Option<(Instant, bool)>,
}

impl Render for Popup {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let t = self.anim.map(|(at, open)| {
            let t = (at.elapsed().as_secs_f32() / 0.25).min(1.);
            if t < 1. {
                window.request_animation_frame();
            }
            let eased = 1. - (1. - t).powi(3);
            if open { eased } else { 1. - eased }
        });
        let tile = |name: &'static str, sub: &'static str, on: bool| {
            div()
                .w(px(170.))
                .h(px(56.))
                .rounded(px(28.))
                .px_4()
                .flex()
                .flex_col()
                .justify_center()
                .bg(rgb(if on { 0x3584e4 } else { 0x4a4a4a }))
                .child(div().text_size(px(14.)).child(name))
                .child(div().text_size(px(11.)).child(sub))
        };
        let slider = |v: f32| {
            div()
                .w(px(352.))
                .h(px(6.))
                .rounded(px(3.))
                .bg(rgb(0x5a5a5a))
                .child(div().w(px(352. * v)).h_full().rounded(px(3.)).bg(rgb(0x3584e4)))
        };
        div().size_full().child(
            div()
                .when_some(t, |d, t| d.opacity(t).mt(px(-24. * (1. - t))))
                .size_full()
                .rounded(px(36.))
                .bg(rgb(0x353535))
                .border_1()
                .border_color(rgb(0x505050))
                .text_color(rgb(0xffffff))
                .p(px(18.))
                .flex()
                .flex_col()
                .gap_3()
                .child(div().flex().justify_between().child("78 %").child("Settings  Lock  Power"))
                .child(slider(0.6))
                .child(slider(0.8))
                .child(div().flex().gap_3().child(tile("Wi-Fi", "Office", true)).child(tile(
                    "Bluetooth",
                    "2 connected",
                    true,
                )))
                .child(div().flex().gap_3().child(tile("Power Mode", "Balanced", false)).child(tile(
                    "Night Light",
                    "Off",
                    false,
                )))
                .child(
                    div().flex().gap_3().child(tile("Dark Style", "On", true)).child(tile("Keyboard", "Auto", false)),
                )
                .children((0..4).map(|i| {
                    div().text_size(px(13.)).child(format!("Notification {i}: a line of text long enough to shape"))
                })),
        )
    }
}

fn options(role: &str, w: f32, h: f32) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(w), px(h)) })),
        kind: WindowKind::ShellRole(role.into()),
        window_background: WindowBackgroundAppearance::Transparent,
        titlebar: None,
        ..Default::default()
    }
}

fn open_popup(cx: &mut App) -> (AnyWindowHandle, Entity<Popup>) {
    let view = cx.new(|_| Popup { anim: None });
    let root = view.clone();
    (cx.open_window(options("popup", 388., 440.), move |_, _| root).unwrap().into(), view)
}

fn main() {
    let roles = std::env::var("SPIKE_ROLES").unwrap_or("panel,dash,popup".into());
    let cold = std::env::var_os("SPIKE_COLD_POPUP").is_some();
    gpui_platform::application().run(move |cx: &mut App| {
        if roles.contains("dash") {
            cx.open_window(options("dash", 624., 88.), |_, cx| cx.new(|_| Dash)).unwrap();
        }
        let popup = (roles.contains("popup") && !cold).then(|| open_popup(cx));
        cx.open_window(options("panel", 1920., 32.), |window, cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            cx.new(|_| Panel {
                focus,
                marked: false,
                popup,
                cold,
                client_anim: false,
                open: false,
                meter: None,
                bars: None,
            })
        })
        .unwrap();
    });
}
