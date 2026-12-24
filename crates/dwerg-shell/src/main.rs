//! The shell's binary. The compositor starts it and gives it its connection.

use std::path::PathBuf;

use clap::Parser;
use dwerg_settings::{Origin, Settings};
use dwerg_shell::{
    Shell,
    model::Desktop,
    panel::{Clock, Shown, Status},
};
use dwerg_ui::gpui::{App, AppContext};
use nd_gpui::gpui_platform;

/// The Dwerg desktop's shell. It does not start by itself: the compositor does that.
#[derive(Parser)]
#[command(version)]
struct Arguments {}

/// The user's settings, or the defaults when there are none or they are wrong.
fn settings() -> Settings {
    let home = || Some(PathBuf::from(std::env::var_os("HOME")?).join(".config"));
    let folder = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|folder| folder.is_absolute());
    let Some(file) = folder.or_else(home).map(|folder| folder.join("dwerg/settings.toml")) else {
        return Settings::default();
    };
    let text = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Settings::default(),
        Err(error) => {
            tracing::error!("{}: {error}", file.display());
            return Settings::default();
        }
    };
    Settings::from_layers([(Origin::User, text)]).unwrap_or_else(|error| {
        tracing::error!("{}: {error}", file.display());
        Settings::default()
    })
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    Arguments::parse();
    gpui_platform::application().run(|cx: &mut App| {
        let settings = settings();
        let shown = Shown {
            desktop: cx.new(|_| Desktop::default()),
            clock: Clock::start(&settings.clock, cx),
            status: cx.new(|_| Status::default()),
        };
        Shell::start(settings, shown, cx);
    });
}
