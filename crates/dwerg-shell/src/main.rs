//! The shell's binary. The compositor starts it and gives it its connection.

use std::process::ExitCode;

use clap::Parser;
use dwerg_services::{agents::polkit::Places, chimes::Player, media::Channels};
use dwerg_shell::{
    Shell,
    background::Background,
    chimes::Chimes,
    dialogs, greeter,
    light::Light,
    lock,
    machine::Machine,
    model::Desktop,
    notifications::{Notifications, Times},
    now_playing::NowPlaying,
    panel::{Clock, Drives, Shown, Status, Tray},
    privacy::Privacy,
    settings,
    sound::Sound,
    surroundings, upkeep,
};
use dwerg_ui::gpui::{App, AppContext, QuitMode};
use nd_gpui::gpui_platform;

/// The Dwerg desktop's shell. It does not start by itself: the compositor does that.
#[derive(Parser)]
#[command(version)]
struct Arguments {
    /// Restore the panel after the shell dies without a normal shutdown
    #[arg(long, hide = true)]
    watch_backlight: Option<u32>,
    /// Start without plugins, as the compositor does after three crashes
    #[arg(long)]
    no_plugins: bool,
    /// Show only the lock, on the connection that can end it
    #[arg(long)]
    lock: bool,
    /// Show only the login screen, on the connection that can end it
    #[arg(long)]
    greeter: bool,
    /// Hold a PAM conversation for the lock at standard input
    #[arg(long, hide = true)]
    authenticate: Option<lock::Proof>,
    /// Hold a login at greetd for the login screen at standard input
    #[arg(long, hide = true)]
    login: bool,
}

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    let arguments = Arguments::parse();
    if let Some(saved) = arguments.watch_backlight {
        return match dwerg_shell::light::watch_backlight(saved) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                tracing::error!("could not restore the panel after the shell ended: {error:#}");
                ExitCode::FAILURE
            }
        };
    }
    let conversation = arguments.authenticate.map(lock::serve).or_else(|| arguments.login.then(lock::login::serve));
    if let Some(ended) = conversation {
        return match ended {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                tracing::error!("the conversation ended: {error}");
                ExitCode::FAILURE
            }
        };
    }
    // The C library asks for huge ones on ARM, and they take three times the memory.
    if let Err(error) = dwerg_shell::memory::keep_small() {
        tracing::warn!("takes more memory than it needs: {error}");
    }
    if arguments.lock || arguments.greeter {
        lock::keep_private();
    }
    if arguments.no_plugins {
        tracing::info!("starts without plugins");
    }
    // Without a display there is no window, and the next display gets its own.
    gpui_platform::application().with_quit_mode(QuitMode::Explicit).run(move |cx: &mut App| {
        if arguments.greeter {
            return greeter::start(cx);
        }
        let file = dwerg_settings::user_file(|name| std::env::var_os(name));
        let covers = dwerg_settings::cache_folder(|name| std::env::var_os(name)).map(|folder| folder.join("covers"));
        let kept = dwerg_settings::kept_file(|name| std::env::var_os(name));
        if arguments.lock {
            let settings = file.map(|file| dwerg_settings::read_settings(&file, kept.as_deref()).0);
            return lock::start(&settings.unwrap_or_default(), cx);
        }
        let (settings, changes) = file.as_deref().map(|file| settings::read(file, kept)).unwrap_or_default();
        let (desktop, sound) = (cx.new(|_| Desktop::default()), Sound::start(cx));
        let notices = cx.new(|cx| Notifications::new(desktop.clone(), Times::default(), cx));
        Notifications::serve(&notices, None, cx);
        let shown = Shown {
            privacy: Privacy::start(&sound, &desktop, cx),
            desktop: desktop.clone(),
            clock: Clock::start(&settings.clock, cx),
            machine: Machine::start(dwerg_services::machine::Machine::desktop(), cx),
            status: Status::start(arguments.no_plugins, cx),
            sound,
            chimes: cx.new(|_| Chimes::new(Some(Player::of_session(|name| std::env::var(name).ok())))),
            light: cx.new(|_| Light::default()),
            notices,
            playing: NowPlaying::start(Channels::of_session(), covers, cx),
            tray: cx.new(|cx| Tray::new(true, cx)),
            drives: cx.new(|cx| Drives::new(true, cx)),
            background: cx.new(|cx| Background::new(true, cx)),
        };
        surroundings::start(&settings, &shown, cx);
        upkeep::start(&settings, &shown.sound, cx);
        let machine = shown.machine.clone();
        let shell = Shell::start(settings, file, shown, cx);
        changes.reach(&shell, cx);
        shell.update(cx, |shell, cx| {
            let apps = shell.apps();
            shell.after_panels(cx, move |cx| {
                if let Err(error) = dialogs::ask::start(desktop.clone(), machine, apps, cx) {
                    tracing::error!("nothing but polkit can ask the user: {error:#}");
                }
                if let Err(error) = dialogs::auth::start(desktop, Places::default(), cx) {
                    tracing::error!("no dialog for polkit: {error:#}");
                }
            })
        });
    });
    ExitCode::SUCCESS
}
