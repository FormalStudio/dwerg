//! The menu of a window, in a popup that is made each time it is asked for.

use std::{path::PathBuf, rc::Rc};

use dwerg_settings::{Home, Windows, write_home};
use dwerg_ui::gpui::{App, AppContext, Context, Entity, SharedString, Subscription};

use crate::{
    menu::Row,
    model::{self, Desktop, WindowAction, WindowState},
    popup::{Popup, sheet},
    question::LONGEST_ID,
    surface::Surface,
    words,
};

/// The menu, and the window it is for.
pub struct WindowMenu {
    popup: Entity<Popup>,
    of: Option<Of>,
}

struct Of {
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
        let home = home(window, desktop).map(|home| {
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
    Some(Home { workspace: on.number.filter(|_| !window.sticky), output })
}

impl WindowMenu {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self { popup: cx.new(|_| Popup::default()), of: None }
    }

    /// Opens it for a window, in place of the one that was there. Its letters are measured in `near`, which is open.
    pub fn open(
        &mut self,
        id: u32,
        desktop: &Entity<Desktop>,
        said: Said,
        near: &Surface,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        self.of = None;
        let Some(offers) = Offers::of(id, desktop.read(cx), &said) else { return Ok(()) };
        let rows = sections(id, &offers, desktop, &said);
        let sheet = near.window().update(cx, |_, window, cx| sheet(rows, desktop, window, cx))?;
        self.popup
            .update(cx, |popup, cx| popup.open("window-menu", words::WINDOW_MENU.into(), sheet, None, true, cx))?;
        self.of = Some(Of { window: id, offers, said, _follows: cx.observe(desktop, Self::follow) });
        Ok(())
    }

    /// Goes with the window: it closes when that is gone or is not in use any more, and offers what can be done by now.
    fn follow(&mut self, desktop: Entity<Desktop>, cx: &mut Context<Self>) {
        let Some(of) = &mut self.of else { return };
        let now = desktop.read(cx);
        let offers = Offers::of(of.window, now, &of.said).filter(|_| now.focus == Some(of.window));
        let Some(offers) = offers else { return self.popup.read(cx).close() };
        if of.offers != offers {
            let rows = sections(of.window, &offers, &desktop, &of.said);
            of.offers = offers;
            self.popup.update(cx, |popup, cx| popup.set(rows, &desktop, cx));
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Output, Workspace, tests::with_windows};

    #[test]
    fn a_rule_can_be_for_the_own_windows_of_an_app_that_has_an_id() {
        let mut desktop = with_windows(&["org.example.Notes"]);
        let output = Output {
            name: "DP-1".into(),
            description: String::new(),
            size: (1920, 1080),
            primary: true,
            built_in: false,
        };
        desktop.outputs.insert(7, output);
        desktop.workspaces.insert(1, Workspace { output: 7, index: 0, number: Some(3), active: true });
        let is = |change: fn(&mut model::Window)| {
            let mut window = desktop.windows[&1].clone();
            change(&mut window);
            home(&window, &desktop).map(|home| (home.workspace, home.output))
        };
        assert_eq!(is(|_| {}), Some((Some(3), "DP-1".into())));
        assert_eq!(is(|window| window.sticky = true), Some((None, "DP-1".into())));
        assert!(is(|window| window.app_id = "a".repeat(LONGEST_ID)).is_some());
        assert_eq!(is(|window| window.app_id = "a".repeat(LONGEST_ID + 1)), None);
        assert_eq!(is(|window| window.app_id.clear()), None);
        assert_eq!(is(|window| window.app_id = "org.*".into()), None, "that is a pattern for others too");
        assert_eq!(is(|window| window.app_id = "org\n".into()), None);
        assert_eq!(is(|window| window.parent = 2), None);
        assert_eq!(is(|window| window.workspace = 0), None);
        desktop.workspaces.insert(1, Workspace { output: 7, index: 0, number: None, active: true });
        assert_eq!(home(&desktop.windows[&1], &desktop), Some(Home { workspace: None, output: "DP-1".into() }));
    }
}
