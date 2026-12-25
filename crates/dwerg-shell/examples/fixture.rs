//! A shell that never changes, for the tests of what is under it: a panel on every output and one popup, both with text.

use dwerg_shell::surface::{Role, Surface, SurfaceEvent, SurfaceOptions, open_surface};
use dwerg_ui::gpui::{
    App, AppContext, Bounds, Context, IntoElement, ParentElement, Pixels, Render, Styled, Window, black, div, point,
    px, rgb, size, white,
};
use nd_gpui::gpui_platform;

struct Panel;

impl Render for Panel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(black())
            .text_color(white())
            .font_family("Adwaita Sans")
            .text_size(px(15.))
            .child("Thu 24 Dec 12:00")
    }
}

struct Popup;

impl Render for Popup {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let tile = |label: &'static str| {
            div().flex_1().h(px(48.)).rounded(px(24.)).px(px(16.)).flex().items_center().bg(rgb(0x3584e4)).child(label)
        };
        div()
            .size_full()
            .p(px(18.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .bg(rgb(0x36363a))
            .text_color(white())
            .font_family("Adwaita Sans")
            .text_size(px(15.))
            .child(div().flex().gap(px(12.)).child(tile("Wi-Fi")).child(tile("Bluetooth")))
            .child("Nothing plays")
    }
}

fn open(cx: &mut App) -> anyhow::Result<()> {
    let size_of_popup = size(px(300.), px(200.));
    let popup = SurfaceOptions { role: Role::Popup, name: "quick-settings".into(), display: None, size: size_of_popup };
    let mut panels: Vec<Surface> = Vec::new();
    for display in cx.displays() {
        let options = SurfaceOptions {
            role: Role::Panel,
            name: "".into(),
            display: Some(display.id()),
            size: size(px(0.), px(32.)),
        };
        panels.push(open_surface(cx, options, |_, _| {}, |_, cx| cx.new(|_| Panel))?);
    }
    let listener = |event: SurfaceEvent, _: &mut App| tracing::info!("popup: {event:?}");
    let popup = open_surface(cx, popup, listener, |_, cx| cx.new(|_| Popup))?;
    let middle: Bounds<Pixels> = Bounds { origin: point(px(250.), px(0.)), size: size(px(140.), px(32.)) };
    for panel in &panels {
        popup.set_anchor(panel, middle);
    }
    Ok(())
}

#[allow(clippy::expect_used, reason = "the test shows the message")]
fn main() {
    tracing_subscriber::fmt().with_max_level(tracing::Level::INFO).with_writer(std::io::stderr).init();
    gpui_platform::application().run(|cx: &mut App| open(cx).expect("the fixture's surfaces"));
}
