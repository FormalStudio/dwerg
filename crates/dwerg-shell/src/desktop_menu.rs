//! The menu of the desktop, for the workspace that is seen there.

use dwerg_ui::gpui::{App, AppContext, Context, Entity, Subscription};

use crate::{
    layouts::LAYOUTS,
    menu::Row,
    model::{Desktop, LaidOut},
    popup::{Popup, sheet},
    surface::Surface,
    words,
};

/// The menu, and what it is for.
pub struct DesktopMenu {
    popup: Entity<Popup>,
    of: Option<Of>,
}

struct Of {
    workspace: u32,
    now: LaidOut,
    _follows: Subscription,
}

impl DesktopMenu {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self { popup: cx.new(|_| Popup::default()), of: None }
    }

    /// Opens it for a workspace, in place of the one that was there. Its letters are measured in `near`, which is open.
    pub fn open(
        &mut self,
        workspace: u32,
        desktop: &Entity<Desktop>,
        near: &Surface,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        self.of = None;
        let Some(now) = desktop.read(cx).laid_out.get(&workspace).cloned() else { return Ok(()) };
        let rows = sections(workspace, &now, desktop);
        let sheet = near.window().update(cx, |_, window, cx| sheet(rows, desktop, window, cx))?;
        self.popup
            .update(cx, |popup, cx| popup.open("desktop-menu", words::DESKTOP_MENU.into(), sheet, None, true, cx))?;
        self.of = Some(Of { workspace, now, _follows: cx.observe(desktop, Self::follow) });
        Ok(())
    }

    /// The workspace can go, or be laid out in another way, while the menu is open.
    fn follow(&mut self, desktop: Entity<Desktop>, cx: &mut Context<Self>) {
        let Some(of) = &mut self.of else { return };
        let Some(now) = desktop.read(cx).laid_out.get(&of.workspace).cloned() else {
            return self.popup.read(cx).close();
        };
        if now != of.now {
            let rows = sections(of.workspace, &now, &desktop);
            of.now = now;
            self.popup.update(cx, |popup, cx| popup.set(rows, &desktop, cx));
        }
    }
}

/// What it offers.
fn sections(workspace: u32, now: &LaidOut, desktop: &Entity<Desktop>) -> Vec<Vec<Row>> {
    let row = |label: &'static str, on, layout: Option<&'static str>| {
        let desktop = desktop.clone();
        Row::one_of(label, on, move |cx: &mut App| desktop.read(cx).lay_out(workspace, layout))
    };
    let layouts = LAYOUTS.map(|(name, label, _)| row(label, now.own && now.layout == name, Some(name)));
    let title = [Row::heading(words::WINDOW_LAYOUT)];
    let display = [row(words::AS_THE_DISPLAY, !now.own, None)];
    vec![title.into_iter().chain(layouts).chain(display).collect()]
}
