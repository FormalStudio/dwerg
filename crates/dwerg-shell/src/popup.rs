//! A menu in a popup of the compositor's that is made each time it is asked for, and opens where that was.

use std::rc::Rc;

use dwerg_ui::gpui::{App, AppContext, Bounds, Context, DisplayId, Entity, Pixels, SharedString, Window, px};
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
    /// The compositor has taken the first picture and dismissed the previous menu.
    pub(crate) opened: bool,
    /// Whether it is on its way out.
    closes: bool,
}

/// What in a bar a popup hangs from.
pub struct Under {
    /// The bar.
    pub bar: Surface,
    /// Its display.
    pub display: DisplayId,
    /// The rectangle in it.
    pub rect: Bounds<Pixels>,
}

impl Popup {
    /// Opens it in place of the one that was there: under something in a bar, or by the name that the compositor asked for and
    /// where that was. After a key its first row is the one in use, after a press none.
    pub fn open(
        &mut self,
        name: &str,
        label: SharedString,
        sheet: Sheet,
        under: Option<Under>,
        by_key: bool,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        self.remove(cx);
        let display = under.as_ref().map(|under| under.display);
        let options = SurfaceOptions { role: Role::Popup, name: name.into(), display, size: sheet.size() };
        let (closes, gone) = (cx.weak_entity(), cx.weak_entity());
        let listener = move |event, cx: &mut App| {
            let heard = |popup: &mut Self, cx: &mut Context<Self>| match event {
                SurfaceEvent::Opened(_) => {
                    popup.opened = true;
                    cx.notify();
                }
                SurfaceEvent::Closed(_) => {
                    popup.opened = false;
                    popup.closes = true;
                    cx.notify();
                }
                // Until then it can be seen.
                SurfaceEvent::Settled(State::Closed) => popup.remove(cx),
                _ => {}
            };
            gone.update(cx, heard).ok();
        };
        let mut made = None;
        let surface = open_surface(cx, options, listener, |window, cx| {
            let close: menu::Close = Rc::new(move |_: &mut Window, cx: &mut App| {
                closes.update(cx, |popup, _| popup.close()).ok();
            });
            made.insert(cx.new(|cx| Menu::new(sheet, label, Some(px(0.)), close, by_key, window, cx))).clone()
        })?;
        surface.role().set_radius(MENU_RADIUS.into());
        match under {
            Some(under) => {
                surface.set_anchor(&under.bar, under.rect);
                surface.open();
            }
            None => surface.role().set_placement(Placement::Pointer),
        }
        self.opened = false;
        self.closes = false;
        self.open = made.map(|menu| (surface, menu));
        Ok(())
    }

    /// Whether it is open and stays so.
    pub fn is_open(&self) -> bool {
        self.open.is_some() && !self.closes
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
        self.opened = false;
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
