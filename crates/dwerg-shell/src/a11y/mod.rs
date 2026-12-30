//! Input surfaces do not take focus. The compositor places them and keeps the field in view.

mod board;
mod candidates;
mod keys;
mod sources;

use std::{os::unix::fs::PermissionsExt, path::Path, process::Command};

use dwerg_protocol::client::dwerg_desktop_v1::FieldState;
use dwerg_settings::Settings;
use dwerg_ui::gpui::{App, AppContext, Entity, EventEmitter, px, size};

use crate::{
    model::Desktop,
    surface::{self, Purpose, Role, SurfaceOptions},
};
pub(crate) use board::{Board, board_height};
pub(crate) use keys::Key;
pub(crate) use sources::{Sources, cycle, menu, sticky};

#[derive(Clone, Copy)]
pub(crate) enum Event {
    Field(FieldState, u32, Purpose),
    Zoom(u32, f64),
    Sound,
    Layout,
}
impl EventEmitter<Event> for Desktop {}

#[derive(Default)]
pub(crate) struct Access {
    field: Option<(FieldState, u32, Purpose)>,
    keyboard: Option<Entity<Board>>,
    candidates: candidates::Panel,
}

impl Access {
    pub fn start(desktop: &Entity<Desktop>, settings: &Settings, cx: &mut App) -> Self {
        if settings.accessibility.screen_reader {
            reader(true);
        }
        sources::set(desktop, settings, cx);
        Self { candidates: candidates::Panel::start(desktop, cx), ..Self::default() }
    }

    pub fn set(&mut self, desktop: &Entity<Desktop>, before: &Settings, settings: &Settings, cx: &mut App) {
        if before.accessibility.screen_reader != settings.accessibility.screen_reader {
            reader(settings.accessibility.screen_reader);
        }
        if before.keyboard.input_methods != settings.keyboard.input_methods {
            sources::set(desktop, settings, cx);
        }
        if before.keyboard.layouts != settings.keyboard.layouts
            || before.keyboard.options != settings.keyboard.options
            || before.accessibility.on_screen_keyboard != settings.accessibility.on_screen_keyboard
        {
            self.refresh(desktop, settings, cx);
        }
    }

    pub fn field(
        &mut self,
        desktop: &Entity<Desktop>,
        settings: &Settings,
        state: FieldState,
        output: u32,
        purpose: Purpose,
        cx: &mut App,
    ) {
        self.field = (state != FieldState::None).then_some((state, output, purpose));
        self.candidates.field(self.field, cx);
        self.refresh(desktop, settings, cx);
    }

    pub fn refresh(&mut self, desktop: &Entity<Desktop>, settings: &Settings, cx: &mut App) {
        if let Some(view) = self.keyboard.take()
            && let Some(surface) = view.read(cx).surface.clone()
        {
            surface.close();
            surface.window().update(cx, |_, window, _| window.remove_window()).ok();
        }
        let Some((state, output, purpose)) = self.field else { return };
        if state != FieldState::Touched && !settings.accessibility.on_screen_keyboard {
            return;
        }
        let data = desktop.read(cx);
        if data.locked {
            return;
        }
        let Some(display) = data.outputs.get(&output).and_then(|o| data.display(o, cx)).or_else(|| data.in_use(cx))
        else {
            return;
        };
        let Some((_, output)) = data.output(display, cx) else { return };
        let (width, height) = output.size;
        let size = size(px(width.min(1000) as f32), px((height * 2 / 5).clamp(196, 276) as f32));
        let options = SurfaceOptions { role: Role::Osd, name: "keyboard".into(), display: Some(display), size };
        let private = matches!(purpose, Purpose::Password | Purpose::Pin);
        let (at, many) = (data.layout, data.layouts.len() > 1 || data.sources.available());
        let Some(device) = surface::virtual_keyboard(cx) else { return };
        let view =
            cx.new(|_| Board::new(desktop.clone(), keys::Device::new(device), &settings.keyboard, at, private, many));
        match surface::open_surface(cx, options, |_, _| {}, |_, _| view.clone()) {
            Ok(surface) => {
                surface.role().set_radius(12.);
                surface.open();
                view.update(cx, |board, _| board.surface = Some(surface));
                self.keyboard = Some(view);
            }
            Err(error) => tracing::warn!("cannot open on-screen keyboard: {error}"),
        }
    }
}

fn installed() -> bool {
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path)
            .any(|p| p.join("orca").metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0))
    })
}

pub(crate) fn toggle_reader(file: Option<&Path>, cx: &App) {
    let Some(file) = file.map(Path::to_owned) else { return };
    cx.background_spawn(async move {
        if installed()
            && let Err(error) = dwerg_settings::write(&file, "accessibility.screen-reader", |v| {
                Some((!v.and_then(|v| v.as_bool()).unwrap_or_default()).into())
            })
        {
            tracing::warn!("cannot change screen reader: {error}");
        }
    })
    .detach();
}

fn reader(on: bool) {
    // When Orca stays in the foreground its wait must not occupy a GPUI worker.
    let start = std::thread::Builder::new().name("orca".into()).spawn(move || {
        if installed() {
            let action = if on { "--replace" } else { "--quit" };
            if let Err(error) = Command::new("orca").arg(action).status() {
                tracing::warn!("cannot switch Orca: {error}");
            }
        }
    });
    if let Err(error) = start {
        tracing::warn!("cannot start a screen reader: {error}");
    }
}
