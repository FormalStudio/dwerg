//! The icons of old programs. The shell has the tray that they look for (`xembed.rs` in `dwerg-services`), since the bar
//! shows them. Here the windows with these icons are kept from the desktop, and the menu that a program opens at a click on
//! its icon comes to be at the bar.

use std::time::{Duration, Instant};

use dwerg_layout::{OutputId, Point, Rect, WindowId};
use smithay::{
    reexports::{
        wayland_server::{Resource as _, backend::ClientId},
        x11rb::{
            connection::Connection as _,
            errors::ConnectionError,
            protocol::xproto::{ClientMessageEvent, ConfigureWindowAux, ConnectionExt as _, EventMask},
        },
    },
    xwayland::{X11Surface, xwm::WmWindowType},
};

use super::{
    manager::{note, without_shadow},
    place::hung,
    screen::rect_of,
};
use crate::State;

/// How long after a click a program can take to open its menu.
const OPENS: Duration = Duration::from_secs(5);
/// No menu is as small as this, in points of X11. Some programs have such a window for other things.
const SPECK: i32 = 8;
/// What the tray has in `_NET_STARTUP_ID` of an icon and of the frame around it, with the number of the frame behind it, and of
/// the window that hears of a press beside a menu, as `xembed.rs` in `dwerg-services` writes it. Smithay has a copy of that
/// property. Any other would have to be asked for, and the desktop would stand still until Xwayland answers.
const ICON: &str = "_DWERG_TRAY_ICON";
const TRAY: &str = "_DWERG_TRAY";

/// What the shell knows of X11, and what it has asked for.
#[derive(Default)]
pub(super) struct Tray {
    /// The scale that the shell was told, or 0.
    told: f64,
    click: Option<Click>,
    /// The menu that opened last at an icon.
    menu: Option<WindowId>,
}

/// A click on an icon, in X11: where its menu goes, and what is free on that display.
struct Click {
    at: Point,
    free: Rect,
    since: Instant,
    /// The icon, once that is known. What its app opens is all that the click is for.
    icon: Option<X11Surface>,
}

/// The number of the frame that a window is in, or is, as the tray says. Any app can write the same.
pub(super) fn frame_of(window: &X11Surface) -> Option<u32> {
    window.startup_id()?.strip_prefix(ICON)?.trim_start().parse().ok()
}

/// Whether it is the window that the tray hears with.
pub(super) fn is_tray(window: &X11Surface) -> bool {
    window.startup_id().is_some_and(|id| id == TRAY)
}

impl State {
    /// Points of X11 for each of the desktop's while programs can connect to it, or else 0.
    pub(crate) fn x11_runs(&self) -> f64 {
        let server = self.x11.server.as_ref().filter(|_| !self.x11.lost);
        if server.is_some_and(|server| server.manager.is_some()) { self.x11.scale() } else { 0. }
    }

    /// Tells the shell whether X11 runs when that is news. It can not look, since that would start it.
    pub(crate) fn tell_x11_runs(&mut self) {
        let now = self.x11_runs();
        if std::mem::replace(&mut self.x11.tray.told, now) != now {
            self.shell_desktops().filter(|to| to.version() >= 11).for_each(|to| to.x11(now));
        }
    }

    /// The user clicks on an icon at this point of the desktop, and its menu belongs there. Gives the nearest free one in X11: a
    /// program does not hear of a menu that was moved, so the best is one that needs no move.
    pub(crate) fn hang_x11_menus(&mut self, at: Point, on: OutputId) -> (i32, i32) {
        let screens = &self.x11.screens;
        let free = self.desktop.layout().work_area(on).or_else(|| self.outputs.rect(on)).unwrap_or_default();
        let free = rect_of(screens.to_x11(free).to_f64());
        let at = screens.to_x11(Rect::new(at.x, at.y, 1., 1.)).loc;
        let within = |at: i32, from: f64, length: f64| f64::from(at).min(from + length - 1.).max(from);
        let at = Point::new(within(at.x, free.x, free.width), within(at.y, free.y, free.height));
        self.x11.tray.click = Some(Click { at, free, since: Instant::now(), icon: None });
        (at.x as i32, at.y as i32)
    }

    /// The last click was on the icon in this window of X11.
    pub(crate) fn x11_icon_clicked(&mut self, icon: u32) {
        let icon = self.x11.manager().and_then(|manager| manager.window(icon)).cloned();
        if let Some(click) = &mut self.x11.tray.click {
            click.icon = icon;
        }
    }

    /// Whether the user has just clicked on the icon of a window's app, and on nothing since.
    fn is_of_icon(&mut self, window: &X11Surface) -> bool {
        let click = self.x11.tray.click.as_ref().filter(|click| click.since.elapsed() < OPENS);
        let Some(icon) = click.and_then(|click| click.icon.clone()).filter(X11Surface::alive) else { return false };
        let manager = self.x11.manager();
        manager.is_some_and(|manager| manager.are_of_one_app(icon.window_id(), window.window_id()))
    }

    /// The same, for a window that is to have the focus for that. A click gives it to one.
    pub(super) fn is_what_icon_opens(&mut self, window: &X11Surface) -> bool {
        let is = self.is_of_icon(window);
        if is {
            self.x11.tray.click = None;
        }
        is
    }

    /// Puts a window that opens to the icon that was clicked on, if it is the menu of that. Gives its place on the desktop.
    pub(super) fn hang_x11_menu(&mut self, window: &X11Surface) -> Option<Point> {
        use WmWindowType::{Dnd, Notification, Tooltip};
        let whole = window.last_configure();
        let rect = without_shadow(window, whole);
        if !window.is_override_redirect()
            || matches!(window.window_type(), Some(Dnd | Notification | Tooltip))
            || rect.size.w < SPECK
            || rect.size.h < SPECK
            || !self.is_of_icon(window)
        {
            return None;
        }
        let Click { at, free, .. } = self.x11.tray.click.take()?;
        let to = hung(rect_of(rect.to_f64()), at, free);
        let to = smithay::utils::Point::from((to.x.round() as i32, to.y.round() as i32));
        if to != rect.loc {
            let corner = whole.loc + (to - rect.loc);
            let connection = self.x11.manager()?.wm.connection();
            let place = ConfigureWindowAux::new().x(corner.x).y(corner.y);
            let moved = connection.configure_window(window.window_id(), &place).and_then(|_| connection.flush());
            note(Some(moved));
        }
        let (place, _) = self.place_of_x11(window, smithay::utils::Rectangle::new(to, rect.size), false);
        Some(Point::new(place.x, place.y))
    }

    pub(super) fn x11_menu_hangs(&mut self, id: Option<WindowId>) {
        self.x11.tray.menu = id;
    }

    /// The user has pressed on something. A program hears nothing of a press outside of X11, so the menu at its icon would
    /// stay: the tray is told, which has a way to close it.
    pub(crate) fn pressed_beside_x11(&mut self, on: Option<&ClientId>) {
        self.x11.tray.click = None;
        if self.x11_menu().is_some() && !on.is_some_and(|client| self.x11.is_server(client)) {
            self.close_x11_menu();
        }
    }

    /// Escape closes the menu at an icon. False when there is none, or when its program has the keyboard: that closes what is
    /// innermost by itself.
    pub(crate) fn escapes_x11_menu(&mut self) -> bool {
        let Some(menu) = self.x11_menu().filter(|_| !self.is_locked()) else { return false };
        if self.x11.manager().is_none_or(|manager| manager.has_keyboard(menu)) {
            return false;
        }
        self.close_x11_menu();
        // A program that keeps it open does not get to keep the key too.
        self.x11.tray.menu = None;
        true
    }

    /// The window of the menu that is open at an icon.
    fn x11_menu(&self) -> Option<u32> {
        self.xdg.x11_window(self.x11.tray.menu?)
    }

    fn close_x11_menu(&mut self) {
        let told = self.in_x11(|state| -> Result<(), ConnectionError> {
            let Some(manager) = state.x11.manager() else { return Ok(()) };
            let tray = manager.windows().find(|window| is_tray(window)).map(X11Surface::window_id);
            let Some(tray) = tray else { return Ok(()) };
            let word = ClientMessageEvent::new(32, tray, manager.atoms._DWERG_TRAY, [0; 5]);
            let connection = manager.wm.connection();
            connection.send_event(false, tray, EventMask::NO_EVENT, word)?;
            connection.flush()
        });
        note(told);
    }
}
