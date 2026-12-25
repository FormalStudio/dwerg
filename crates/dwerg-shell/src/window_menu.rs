//! The menu of a window, in a popup that is made each time it is asked for.

use dwerg_ui::gpui::{App, AppContext, Context, Entity, SharedString, Subscription};

use crate::{
    menu::Row,
    model::{self, Desktop, WindowAction, WindowState},
    popup::{Popup, sheet},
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
    _follows: Subscription,
}

/// What its rows depend on.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Offers {
    can: WindowAction,
    maximized: bool,
    above: bool,
    sticky: bool,
}

impl Offers {
    /// None for a window that is gone.
    fn of(id: u32, desktop: &Desktop) -> Option<Self> {
        let window = desktop.windows.get(&id)?;
        let &model::Window { maximized, above, sticky, .. } = window;
        Some(Self { can: desktop.can?, maximized, above, sticky })
    }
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
        near: &Surface,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        self.of = None;
        let Some(offers) = Offers::of(id, desktop.read(cx)) else { return Ok(()) };
        let rows = sections(id, offers, desktop);
        let sheet = near.window().update(cx, |_, window, cx| sheet(rows, desktop, window, cx))?;
        self.popup.update(cx, |popup, cx| popup.open("window-menu", words::WINDOW_MENU.into(), sheet, cx))?;
        self.of = Some(Of { window: id, offers, _follows: cx.observe(desktop, Self::follow) });
        Ok(())
    }

    /// Goes with the window: it closes when that is gone or is not in use any more, and offers what can be done by now.
    fn follow(&mut self, desktop: Entity<Desktop>, cx: &mut Context<Self>) {
        let Some(of) = &mut self.of else { return };
        let now = desktop.read(cx);
        let offers = Offers::of(of.window, now).filter(|_| now.focus == Some(of.window));
        let Some(offers) = offers else { return self.popup.read(cx).close() };
        if std::mem::replace(&mut of.offers, offers) != offers {
            let rows = sections(of.window, offers, &desktop);
            self.popup.update(cx, |popup, cx| popup.set(rows, &desktop, cx));
        }
    }
}

/// What it offers.
fn sections(id: u32, offers: Offers, desktop: &Entity<Desktop>) -> Vec<Vec<Row>> {
    let Offers { can, maximized, above, sticky } = offers;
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
    vec![
        vec![
            Row::new(words::HIDE, does(|desktop, id| desktop.set_state(id, WindowState::Minimized, true))),
            act(size, resizes),
            act(words::MOVE, WindowAction::Move),
            act(words::RESIZE, WindowAction::Resize),
        ],
        vec![Row { enabled: !maximized, ..above }, turn(words::ON_ALL_WORKSPACES, WindowState::Sticky, sticky)],
        // Where there is nothing to go to there is no row.
        moves
            .into_iter()
            .filter(|(_, action)| can.contains(*action))
            .map(|(label, action)| act(label, action))
            .collect(),
        vec![Row::new(words::CLOSE, does(Desktop::close))],
    ]
}
