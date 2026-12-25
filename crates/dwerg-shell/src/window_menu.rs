//! The menu of a window, in a popup that is made each time it is asked for.

use std::{path::PathBuf, rc::Rc};

use dwerg_settings::{Home, Windows, write_home};
use dwerg_ui::gpui::{App, AppContext, Context, Entity, SharedString, Subscription, Window, px};
use nd_adwaita::shell::MENU_RADIUS;

use crate::{
    menu::{self, Menu, Row, Sheet},
    model::{self, Desktop, WindowAction, WindowState},
    question::LONGEST_ID,
    surface::{Placement, Role, State, Surface, SurfaceEvent, SurfaceOptions, open_surface},
    words,
};

/// What of a display the highest menu leaves free.
const FREE: i32 = 80;

/// The popup, while there is one.
#[derive(Default)]
pub struct WindowMenu {
    open: Option<Open>,
}

struct Open {
    surface: Surface,
    menu: Entity<Menu>,
    window: u32,
    offers: Offers,
    said: Said,
    _follows: Subscription,
}

/// The user's file, and what it says of windows.
#[derive(Clone)]
pub struct Said {
    /// See there.
    pub windows: Rc<Windows>,
    /// Without one nothing can be written.
    pub file: Option<PathBuf>,
}

/// What its rows depend on.
#[derive(Clone, PartialEq, Eq)]
struct Offers {
    can: WindowAction,
    maximized: bool,
    above: bool,
    sticky: bool,
    /// Its app, where it is, and whether all windows of the app open there.
    home: Option<(String, Home, bool)>,
}

impl Offers {
    /// None for a window that is gone.
    fn of(id: u32, desktop: &Desktop, said: &Said) -> Option<Self> {
        let window = desktop.windows.get(&id)?;
        let &model::Window { maximized, above, sticky, .. } = window;
        let home = said.file.as_ref().and_then(|_| home(window, desktop)).map(|home| {
            let is_home = said.windows.is_home(&window.app_id, &home);
            (window.app_id.clone(), home, is_home)
        });
        Some(Self { can: desktop.can?, maximized, above, sticky, home })
    }
}

/// Where a window is, in the words of a rule. None for one that no rule can be for, or that goes with another one.
fn home(window: &model::Window, desktop: &Desktop) -> Option<Home> {
    let id = &window.app_id;
    if window.parent != 0 || id.is_empty() || id.len() > LONGEST_ID || id.contains(|c: char| c == '*' || c.is_control())
    {
        return None;
    }
    let on = desktop.workspaces.get(&window.workspace)?;
    let output = desktop.outputs.get(&on.output)?.name.clone();
    Some(Home { workspace: (!window.sticky).then_some(on.index + 1), output })
}

impl WindowMenu {
    /// Opens it for a window, in place of the one that was there. Its letters are measured in `near`, which is open.
    pub fn open(
        &mut self,
        id: u32,
        desktop: &Entity<Desktop>,
        said: Said,
        near: &Surface,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        self.remove(cx);
        let Some(offers) = Offers::of(id, desktop.read(cx), &said) else { return Ok(()) };
        let sheet = near.window().update(cx, |_, window, cx| sheet(id, &offers, desktop, &said, window, cx))?;
        let options =
            SurfaceOptions { role: Role::Popup, name: "window-menu".into(), display: None, size: sheet.size() };
        let (closes, gone) = (cx.weak_entity(), cx.weak_entity());
        let listener = move |event, cx: &mut App| {
            // Until then it can be seen.
            if event == SurfaceEvent::Settled(State::Closed) {
                gone.update(cx, |menu, cx| menu.remove(cx)).ok();
            }
        };
        let mut made = None;
        let surface = open_surface(cx, options, listener, |window, cx| {
            let close: menu::Close = Rc::new(move |_: &mut Window, cx: &mut App| {
                closes.update(cx, |menu, _| menu.close()).ok();
            });
            let menu = cx.new(|cx| Menu::new(sheet, words::WINDOW_MENU.into(), px(0.), close, true, window, cx));
            made.insert(menu).clone()
        })?;
        surface.role().set_radius(MENU_RADIUS.into());
        surface.role().set_placement(Placement::Pointer);
        let follows = cx.observe(desktop, Self::follow);
        self.open = made.map(|menu| Open { surface, menu, window: id, offers, said, _follows: follows });
        Ok(())
    }

    fn close(&self) {
        self.open.iter().for_each(|open| open.surface.close());
    }

    /// Goes with the window: it closes when that is gone or is not in use any more, and offers what can be done by now.
    fn follow(&mut self, desktop: Entity<Desktop>, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else { return };
        let now = desktop.read(cx);
        let offers = Offers::of(open.window, now, &open.said).filter(|_| now.focus == Some(open.window));
        let Some(offers) = offers else { return self.close() };
        if open.offers == offers {
            return;
        }
        open.offers = offers;
        let (menu, id, offers, said) = (&open.menu, open.window, &open.offers, &open.said);
        let done = open.surface.window().update(cx, |_, window, cx| {
            let sheet = sheet(id, offers, &desktop, said, window, cx);
            menu.update(cx, |menu, cx| menu.set(sheet, window, cx));
        });
        if let Err(error) = done {
            tracing::debug!("the window menu is gone already: {error}");
        }
    }

    fn remove(&mut self, cx: &mut App) {
        let Some(Open { surface, .. }) = self.open.take() else { return };
        if let Err(error) = surface.window().update(cx, |_, window, _| window.remove_window()) {
            tracing::debug!("the window menu is gone already: {error}");
        }
    }
}

fn sheet(id: u32, offers: &Offers, desktop: &Entity<Desktop>, said: &Said, window: &Window, cx: &App) -> Sheet {
    let room = desktop.read(cx).outputs.values().map(|output| output.size.1 - FREE).min().unwrap_or_default();
    Sheet::new(
        sections(id, offers, desktop, said),
        |look| &look.desktop,
        Box::new(move |_| px(room as f32)),
        window,
        cx,
    )
}

/// What it offers.
fn sections(id: u32, offers: &Offers, desktop: &Entity<Desktop>, said: &Said) -> Vec<Vec<Row>> {
    let &Offers { can, maximized, above, sticky, ref home } = offers;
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
    let (size, resizes) =
        if maximized { (words::RESTORE, WindowAction::Restore) } else { (words::MAXIMIZE, WindowAction::Maximize) };
    let moves = [
        (words::WORKSPACE_LEFT, WindowAction::WorkspacePrevious),
        (words::WORKSPACE_RIGHT, WindowAction::WorkspaceNext),
        (words::DISPLAY_UP, WindowAction::OutputUp),
        (words::DISPLAY_DOWN, WindowAction::OutputDown),
        (words::DISPLAY_LEFT, WindowAction::OutputLeft),
        (words::DISPLAY_RIGHT, WindowAction::OutputRight),
    ];
    let above = turn(words::ON_TOP, WindowState::Above, above);
    let here = home.clone().zip(said.file.clone()).map(|((app, home, on), file)| {
        let run = move |cx: &mut App| {
            let (file, app, home) = (file.clone(), app.clone(), (!on).then(|| home.clone()));
            cx.background_spawn(async move {
                if let Err(error) = write_home(&file, &app, home.as_ref()) {
                    tracing::error!("where {app} opens is not saved in {}: {error}", file.display());
                }
            })
            .detach();
        };
        Row { on: Some(on), ..Row::new(words::OPEN_HERE, run) }
    });
    vec![
        vec![
            Row::new(words::HIDE, does(|desktop, id| desktop.set_state(id, WindowState::Minimized, true))),
            act(size, resizes),
            act(words::MOVE, WindowAction::Move),
            act(words::RESIZE, WindowAction::Resize),
        ],
        [Row { enabled: !maximized, ..above }, turn(words::ON_ALL_WORKSPACES, WindowState::Sticky, sticky)]
            .into_iter()
            .chain(here)
            .collect(),
        // Where there is nothing to go to there is no row.
        moves
            .into_iter()
            .filter(|(_, action)| can.contains(*action))
            .map(|(label, action)| act(label, action))
            .collect(),
        vec![Row::new(words::CLOSE, does(Desktop::close))],
    ]
}
