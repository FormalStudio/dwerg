//! The shell's binary: a panel on every output. The compositor starts it and gives it its connection.

use clap::Parser;
use dwerg_shell::surface::{Role, SurfaceOptions, open_surface};
use dwerg_ui::gpui::{App, AppContext, Context, IntoElement, Render, Styled, Window, black, div, px, size};
use nd_gpui::gpui_platform;

/// The Dwerg desktop's shell. It does not start by itself: the compositor does that.
#[derive(Parser)]
#[command(version)]
struct Arguments {}

struct Panel;

impl Render for Panel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().bg(black())
    }
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    Arguments::parse();
    gpui_platform::application().run(|cx: &mut App| {
        for display in cx.displays() {
            let options = SurfaceOptions {
                role: Role::Panel,
                name: "",
                display: Some(display.id()),
                size: size(px(0.), px(32.)),
            };
            if let Err(error) = open_surface(cx, options, |_, _| {}, |_, cx| cx.new(|_| Panel)) {
                tracing::error!("no panel: {error:#}");
                cx.quit();
            }
        }
    });
}
