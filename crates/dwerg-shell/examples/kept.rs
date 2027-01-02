//! The real shell and what will be kept ready beside its bar, dash, OSD, emoji picker and calendar: three surfaces of the
//! output in use. Eleven seconds after one has closed, which is past the ten that GPUI leaves a hidden window its buffers,
//! its colour changes from blue to green.

use std::{path::PathBuf, time::Duration};

use dwerg_settings::Settings;
use dwerg_shell::{
    Shell,
    background::Background,
    light::Light,
    machine::Machine,
    model::Desktop,
    nearby::Nearby,
    notifications::{Notifications, Times},
    now_playing::NowPlaying,
    panel::{Clock, Drives, Shown, Status, Tray},
    privacy::Privacy,
    sound::Sound,
    surface::{Role, State, Surface, SurfaceEvent, SurfaceOptions, open_surface},
};
use dwerg_ui::gpui::{
    App, AppContext, Context, IntoElement, ParentElement, Render, Styled, Task, Window, div, px, rgb, size, white,
};
use nd_gpui::gpui_platform;

/// As large as those of GNOME.
const KEPT: [(Role, &str, f32, f32); 1] = [(Role::Popup, "now-playing", 640., 420.)];

struct Kept {
    color: u32,
}

impl Render for Kept {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let tile = |text: &'static str| div().flex_1().h(px(48.)).rounded(px(24.)).bg(rgb(0x4a4a4f)).child(text);
        div()
            .size_full()
            .p(px(12.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .bg(rgb(self.color))
            .text_color(white())
            .font_family("Adwaita Sans")
            .text_size(px(15.))
            .child(div().flex().gap(px(12.)).child(tile("Wi-Fi")).child(tile("Bluetooth")))
    }
}

fn keep(cx: &mut App, options: SurfaceOptions) -> anyhow::Result<Surface> {
    let view = cx.new(|_| Kept { color: 0x3584e4 });
    let changes = view.clone();
    let listener = move |event: SurfaceEvent, cx: &mut App| {
        if event == SurfaceEvent::Settled(State::Closed) {
            let changes = changes.clone();
            cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_secs(11)).await;
                changes.update(cx, |kept, cx| {
                    kept.color = 0x2ec27e;
                    cx.notify();
                });
            })
            .detach();
        }
    };
    open_surface(cx, options, listener, move |_, _| view)
}

fn open(cx: &mut App) -> anyhow::Result<()> {
    let (desktop, sound) = (cx.new(|_| Desktop::default()), cx.new(|_| Sound::new(|_, _| {})));
    let shown = Shown {
        privacy: cx.new(|cx| Privacy::new(&sound, &desktop, PathBuf::new(), cx)),
        notices: cx.new(|cx| Notifications::new(desktop.clone(), Times::default(), cx)),
        nearby: cx.new(|cx| Nearby::new(&desktop, cx)),
        desktop,
        clock: Clock::start(&Settings::default().clock, cx),
        machine: cx.new(|_| Machine::new(|_, _| Task::ready(Ok(None)))),
        status: cx.new(|_| Status::default()),
        sound,
        chimes: cx.new(|_| Default::default()),
        light: cx.new(|_| Light::new(PathBuf::new(), |_, _| Box::pin(async { Ok(()) }))),
        playing: cx.new(|_| NowPlaying::default()),
        tray: cx.new(|cx| Tray::new(false, cx)),
        drives: cx.new(|cx| Drives::new(false, cx)),
        background: cx.new(|cx| Background::new(false, cx)),
    };
    Shell::start(Settings::default(), None, shown, cx);
    for (role, name, width, height) in KEPT {
        keep(cx, SurfaceOptions { role, name: name.into(), display: None, size: size(px(width), px(height)) })?;
    }
    Ok(())
}

#[allow(clippy::expect_used, reason = "the test shows the message")]
fn main() {
    tracing_subscriber::fmt().with_max_level(tracing::Level::INFO).with_writer(std::io::stderr).init();
    // As the shell's own `main` does.
    dwerg_shell::memory::keep_small().expect("small pages");
    gpui_platform::application().run(|cx: &mut App| open(cx).expect("the surfaces"));
}
