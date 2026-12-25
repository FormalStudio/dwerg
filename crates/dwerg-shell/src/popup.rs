//! A menu in a popup of the compositor's that is made each time it is asked for, and opens where that was.

use std::rc::Rc;

use dwerg_ui::gpui::{App, AppContext, Context, Entity, SharedString, Window, px};
use nd_adwaita::shell::MENU_RADIUS;

use crate::{
    look::Look,
    menu::{self, Menu, Row, Sheet},
    model::Desktop,
    surface::{Placement, Role, State, Surface, SurfaceEvent, SurfaceOptions, open_surface},
};

/// What of a display the highest menu leaves free.
const FREE: i32 = 80;

/// The popup, while there is one.
#[derive(Default)]
pub struct Popup {
    open: Option<(Surface, Entity<Menu>)>,
}

impl Popup {
    /// Opens it by the name that the compositor asked for, in place of the one that was there.
    pub fn open(
        &mut self,
        name: &str,
        label: SharedString,
        sheet: Sheet,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        self.remove(cx);
        let options = SurfaceOptions { role: Role::Popup, name: name.into(), display: None, size: sheet.size() };
        let (closes, gone) = (cx.weak_entity(), cx.weak_entity());
        let listener = move |event, cx: &mut App| {
            // Until then it can be seen.
            if event == SurfaceEvent::Settled(State::Closed) {
                gone.update(cx, |popup, cx| popup.remove(cx)).ok();
            }
        };
        let mut made = None;
        let surface = open_surface(cx, options, listener, |window, cx| {
            let close: menu::Close = Rc::new(move |_: &mut Window, cx: &mut App| {
                closes.update(cx, |popup, _| popup.close()).ok();
            });
            made.insert(cx.new(|cx| Menu::new(sheet, label, px(0.), close, true, window, cx))).clone()
        })?;
        surface.role().set_radius(MENU_RADIUS.into());
        surface.role().set_placement(Placement::Pointer);
        self.open = made.map(|menu| (surface, menu));
        Ok(())
    }

    pub fn close(&self) {
        self.open.iter().for_each(|(surface, _)| surface.close());
    }

    /// Offers other things while it is open.
    pub fn set(&self, sections: Vec<Vec<Row>>, desktop: &Entity<Desktop>, cx: &mut App) {
        let Some((surface, menu)) = &self.open else { return };
        let done = surface.window().update(cx, |_, window, cx| {
            let sheet = sheet(sections, desktop, window, cx);
            menu.update(cx, |menu, cx| menu.set(sheet, window, cx));
        });
        if let Err(error) = done {
            tracing::debug!("the menu is gone already: {error}");
        }
    }

    fn remove(&mut self, cx: &mut App) {
        let Some((surface, _)) = self.open.take() else { return };
        if let Err(error) = surface.window().update(cx, |_, window, _| window.remove_window()) {
            tracing::debug!("the menu is gone already: {error}");
        }
    }
}

/// What such a menu offers, measured with the letters of a window that is open.
pub fn sheet(sections: Vec<Vec<Row>>, desktop: &Entity<Desktop>, window: &Window, cx: &App) -> Sheet {
    let room = desktop.read(cx).outputs.values().map(|output| output.size.1 - FREE).min().unwrap_or_default();
    Sheet::new(sections, |look: &Look| &look.desktop, Box::new(move |_| px(room as f32)), window, cx)
}
