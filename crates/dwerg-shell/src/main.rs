//! The shell's binary. The compositor starts it and gives it its connection.

use std::{path::Path, process::ExitCode};

use clap::Parser;
use dwerg_settings::{Settings, read_settings};
use dwerg_shell::{
    Shell, lock,
    model::Desktop,
    panel::{Clock, Shown, Status},
};
use dwerg_ui::gpui::{App, AppContext, QuitMode};
use nd_gpui::gpui_platform;

/// The Dwerg desktop's shell. It does not start by itself: the compositor does that.
#[derive(Parser)]
#[command(version)]
struct Arguments {
    /// Start without plugins, as the compositor does after three crashes
    #[arg(long)]
    no_plugins: bool,
    /// Show only the lock, on the connection that can end it
    #[arg(long)]
    lock: bool,
    /// Hold a PAM conversation for the lock at standard input
    #[arg(long, hide = true)]
    authenticate: Option<lock::Proof>,
}

/// The user's settings, with their mistakes in the log.
fn settings(file: &Path) -> Settings {
    let kept = dwerg_settings::kept_file(|name| std::env::var_os(name));
    let (settings, mistakes) = read_settings(file, kept.as_deref());
    mistakes.iter().for_each(|mistake| tracing::error!("{}: {mistake}", file.display()));
    settings
}

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    let arguments = Arguments::parse();
    if let Some(proof) = arguments.authenticate {
        return match lock::serve(proof) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                tracing::error!("the conversation with PAM ended: {error}");
                ExitCode::FAILURE
            }
        };
    }
    // The C library asks for huge ones on ARM, and they take three times the memory.
    if let Err(error) = dwerg_services::use_small_pages() {
        tracing::warn!("keeps huge pages: {error}");
    }
    if arguments.lock {
        lock::keep_private();
    }
    if arguments.no_plugins {
        tracing::info!("starts without plugins");
    }
    // Without a display the lock has no window, and the next one gets its own.
    let quits = if arguments.lock { QuitMode::Explicit } else { QuitMode::Default };
    gpui_platform::application().with_quit_mode(quits).run(move |cx: &mut App| {
        let file = dwerg_settings::user_file(|name| std::env::var_os(name));
        let settings = file.as_deref().map(settings).unwrap_or_default();
        if arguments.lock {
            return lock::start(&settings, cx);
        }
        let shown = Shown {
            desktop: cx.new(|_| Desktop::default()),
            clock: Clock::start(&settings.clock, cx),
            status: cx.new(|_| Status::default()),
        };
        Shell::start(settings, file, shown, cx);
    });
    ExitCode::SUCCESS
}
