//! The shell's binary. The compositor starts it and gives it its connection.

use std::path::Path;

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
struct Arguments {
    /// Start without plugins, as the compositor does after three crashes
    #[arg(long)]
    no_plugins: bool,
}

/// The user's settings, and the default of each one that the file does not say or has a mistake in.
fn settings(file: &Path) -> Settings {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Settings::default(),
        Err(error) => {
            tracing::error!("{}: {error}", file.display());
            return Settings::default();
        }
    };
    let (settings, mistakes) = Settings::from_layers([(Origin::User, text)], &Settings::default());
    mistakes.iter().for_each(|mistake| tracing::error!("{}: {mistake}", file.display()));
    settings
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    // The C library asks for huge ones on ARM, and they take three times the memory.
    if let Err(error) = dwerg_services::use_small_pages() {
        tracing::warn!("keeps huge pages: {error}");
    }
    let arguments = Arguments::parse();
    if arguments.no_plugins {
        tracing::info!("starts without plugins");
    }
    gpui_platform::application().run(|cx: &mut App| {
        let file = dwerg_settings::user_file(|name| std::env::var_os(name));
        let settings = file.as_deref().map(settings).unwrap_or_default();
        let shown = Shown {
            desktop: cx.new(|_| Desktop::default()),
            clock: Clock::start(&settings.clock, cx),
            status: cx.new(|_| Status::default()),
        };
        Shell::start(settings, file, shown, cx);
    });
}
