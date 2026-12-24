//! The real shell at a time that stands still, for pictures: `stage <settings file> <the clock's text> <status
//! icon>...`. With `focus-bar` among the icons the bar has the keyboard, and with `focus-dash` the dash once the
//! overview is open. With `focus-layouts` it is the bar and there are two keyboard layouts, until there is a second
//! window.

use std::path::PathBuf;

use dwerg_settings::{Origin, Settings};
use dwerg_shell::{
    Shell,
    model::{Desktop, Layout, Overview},
    panel::{Clock, Shown, Status},
};
use dwerg_ui::gpui::{App, AppContext, SharedString};
use nd_adwaita::Glyph;
use nd_gpui::gpui_platform;
use nd_icons::Icon;

#[allow(clippy::expect_used, reason = "the test shows the message")]
fn main() {
    tracing_subscriber::fmt().with_max_level(tracing::Level::INFO).with_writer(std::io::stderr).init();
    let mut arguments = std::env::args().skip(1);
    let file = PathBuf::from(arguments.next().expect("a settings file"));
    let text: SharedString = arguments.next().expect("the clock's text").into();
    // A glyph keeps the name for as long as the program runs.
    let (asks, icons): (Vec<&str>, _) =
        arguments.map(|name| &*name.leak()).partition(|name| name.starts_with("focus-"));
    let written = std::fs::read_to_string(&file).expect("the settings");
    let (settings, mistakes) = Settings::from_layers([(Origin::User, written)], &Settings::default());
    mistakes.iter().for_each(|mistake| tracing::error!("{mistake}"));
    gpui_platform::application().run(move |cx: &mut App| {
        let shown = Shown {
            desktop: cx.new(|_| Desktop::default()),
            clock: cx.new(|_| Clock { spoken: text.clone(), text }),
            status: cx.new(|_| match icons.is_empty() {
                true => Status::default(),
                false => {
                    Status { icons: icons.into_iter().map(|name| Glyph::symbolic(Icon::Settings, name)).collect() }
                }
            }),
        };
        let desktop = shown.desktop.clone();
        let shell = Shell::start(settings, Some(file), shown, cx);
        let mut two = asks.contains(&"focus-layouts");
        if two {
            let layouts = [("en", "English"), ("es", "Spanish")];
            let layouts = layouts.map(|(short, name)| Layout { short: short.into(), name: name.into() });
            desktop.update(cx, |desktop, cx| {
                desktop.layouts = layouts.into();
                cx.notify();
            });
        }
        if two || asks.contains(&"focus-bar") {
            shell.update(cx, |shell, cx| shell.focus_bar(cx));
        }
        let mut waits = asks.contains(&"focus-dash");
        cx.observe(&desktop, move |desktop, cx| {
            if waits && desktop.read(cx).overview != Overview::Closed {
                waits = false;
                shell.update(cx, |shell, cx| shell.focus_dash(cx));
            }
            if two && desktop.read(cx).windows.len() > 1 {
                two = false;
                desktop.update(cx, |desktop, cx| {
                    desktop.layouts.pop();
                    cx.notify();
                });
            }
        })
        .detach();
    });
}
