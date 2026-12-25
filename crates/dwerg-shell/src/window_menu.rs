//! The menu of a window, in a popup that is made each time it is asked for.

use std::rc::Rc;

use dwerg_ui::gpui::{App, AppContext, Context, Entity, SharedString, Window, px};
use nd_adwaita::shell::MENU_RADIUS;

use crate::{
    menu::{self, Menu, Row, Sheet},
    model::{Desktop, MenuOf, WindowAction, WindowState},
    surface::{Placement, Role, State, Surface, SurfaceEvent, SurfaceOptions, open_surface},
    words,
};

/// What of a display the highest menu leaves free.
const FREE: i32 = 80;

/// The popup, while there is one.
#[derive(Default)]
pub struct WindowMenu {
    surface: Option<Surface>,
}

impl WindowMenu {
    /// Opens it for a window, in place of the one that was there. Its letters are measured in `near`, which is open.
    pub fn open(
        &mut self,
        asked: MenuOf,
        desktop: &Entity<Desktop>,
        near: &Surface,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        self.remove(cx);
        let Some(sections) = sections(asked, desktop, cx) else { return Ok(()) };
        let room = desktop.read(cx).outputs.values().map(|output| output.size.1 - FREE).min().unwrap_or_default();
        let sheet = near.window().update(cx, |_, window, cx| {
            Sheet::new(sections, |look| &look.desktop, Box::new(move |_| px(room as f32)), window, cx)
        })?;
        let options =
            SurfaceOptions { role: Role::Popup, name: "window-menu".into(), display: None, size: sheet.size() };
        let (closes, gone) = (cx.weak_entity(), cx.weak_entity());
        let listener = move |event, cx: &mut App| {
            // Until then it can be seen.
            if event == SurfaceEvent::Settled(State::Closed) {
                gone.update(cx, |menu, cx| menu.remove(cx)).ok();
            }
        };
        let surface = open_surface(cx, options, listener, |window, cx| {
            let close: menu::Close = Rc::new(move |_: &mut Window, cx: &mut App| {
                closes.update(cx, |menu, _| menu.surface.iter().for_each(Surface::close)).ok();
            });
            cx.new(|cx| Menu::new(sheet, words::WINDOW_MENU.into(), px(0.), close, true, window, cx))
        })?;
        surface.role().set_radius(MENU_RADIUS.into());
        surface.role().set_placement(Placement::Pointer);
        self.surface = Some(surface);
        Ok(())
    }

    fn remove(&mut self, cx: &mut App) {
        let Some(surface) = self.surface.take() else { return };
        if let Err(error) = surface.window().update(cx, |_, window, _| window.remove_window()) {
            tracing::debug!("the window menu is gone already: {error}");
        }
    }
}

/// What it offers, or nothing for a window that is gone.
fn sections(MenuOf(id, can): MenuOf, desktop: &Entity<Desktop>, cx: &App) -> Option<Vec<Vec<Row>>> {
    let window = desktop.read(cx).windows.get(&id)?;
    let does = |does: fn(&Desktop, u32)| {
        let desktop = desktop.clone();
        move |cx: &mut App| does(desktop.read(cx), id)
    };
    let act = |label: &'static str, action| {
        let desktop = desktop.clone();
        let run = move |cx: &mut App| desktop.read(cx).act_on(id, action);
        Row { enabled: can.contains(action), ..Row::new(SharedString::new_static(label), run) }
    };
    let turn = |label: &'static str, state, on: bool| {
        let desktop = desktop.clone();
        let run = move |cx: &mut App| desktop.read(cx).set_state(id, state, !on);
        Row { on: Some(on), ..Row::new(SharedString::new_static(label), run) }
    };
    let size = if window.maximized { words::RESTORE } else { words::MAXIMIZE };
    let moves = [
        (words::WORKSPACE_LEFT, WindowAction::WorkspacePrevious),
        (words::WORKSPACE_RIGHT, WindowAction::WorkspaceNext),
        (words::DISPLAY_UP, WindowAction::OutputUp),
        (words::DISPLAY_DOWN, WindowAction::OutputDown),
        (words::DISPLAY_LEFT, WindowAction::OutputLeft),
        (words::DISPLAY_RIGHT, WindowAction::OutputRight),
    ];
    let above = turn(words::ON_TOP, WindowState::Above, window.above);
    Some(vec![
        vec![
            Row::new(words::HIDE, does(|desktop, id| desktop.set_state(id, WindowState::Minimized, true))),
            act(size, WindowAction::Maximize),
            act(words::MOVE, WindowAction::Move),
            act(words::RESIZE, WindowAction::Resize),
        ],
        vec![
            Row { enabled: !window.maximized, ..above },
            turn(words::ON_ALL_WORKSPACES, WindowState::Sticky, window.sticky),
        ],
        // Where there is nothing to go to there is no row.
        moves
            .into_iter()
            .filter(|(_, action)| can.contains(*action))
            .map(|(label, action)| act(label, action))
            .collect(),
        vec![Row::new(words::CLOSE, does(Desktop::close))],
    ])
}
