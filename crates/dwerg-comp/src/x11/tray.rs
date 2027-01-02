//! The icons of old programs. The shell has the tray that they look for (`xembed.rs` in `dwerg-services`), since the bar
//! shows them. Here the windows with these icons are kept from the desktop, and the menu that a program opens at a click on
//! its icon comes to be at the bar, with the keyboard for as long as it is open.
//!
//! The tray puts X's pointer on an icon for a click. The user's own is over the bar, of which Xwayland hears nothing, so X's
//! would stay there after the user has left, and the program would show its tip for as long. It is taken from there here.

use std::time::{Duration, Instant};

use dwerg_layout::{OutputId, Point, Rect, Size, WindowId};
use smithay::{
    reexports::{
        wayland_server::{Resource as _, protocol::wl_surface::WlSurface},
        x11rb::{
            self,
            connection::Connection as _,
            errors::ConnectionError,
            protocol::xproto::{
                ClientMessageEvent, ConfigureWindowAux, ConnectionExt as _, EventMask, GrabMode, GrabStatus,
            },
        },
    },
    xwayland::{X11Surface, xwm::WmWindowType},
};

use super::{
    manager::{note, without_shadow},
    place::hung,
    screen::rect_of,
};
use crate::{State, input::hotkeys::is_shells, surface::root_of};

/// How long after a click a program can take to open its menu.
const OPENS: Duration = Duration::from_secs(5);
/// How long after a click a program can take to ask where the pointer is, which is then still to be on its icon.
const ASKS: Duration = Duration::from_millis(500);
/// How soon this looks again whether a program holds the pointer with its menu. It takes longer each time.
const LOOKS: Duration = Duration::from_millis(50);
/// How long a menu without the keyboard keeps the focus of X when nobody says that it has been told to close.
const CLOSES: Duration = Duration::from_millis(500);
/// The button of an icon in the bar, above the point that the shell tells of it.
const BUTTON: Size = Size { width: 34., height: 32. };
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
    /// The user has clicked on an icon, and has pressed on nothing but the shell since.
    is_clicked: bool,
    /// The menu that opened last at an icon.
    menu: Option<Menu>,
    focused: Option<Focused>,
    rest: Option<Rest>,
}

/// The menu that has the focus of X. Wine lets go of X's pointer with that, and would then not hear of the press beside its
/// menu that is to close it, so the focus stays until after the press. The keyboard of Wayland has left by then.
struct Focused {
    window: u32,
    /// It hears of a press beside it.
    is_told: bool,
    /// When the keyboard left it.
    since: Option<Instant>,
}

/// What has opened at an icon, which can be a tip as well. Many a program gives both the same type of window.
struct Menu {
    id: WindowId,
    /// It says so by its type, or a program holds X's pointer, as one does for its menu and for no tip, to hear of a press
    /// beside it.
    is_menu: bool,
    keys: Keys,
}

/// Whether a menu has the keyboard. Only one that the user opened at an icon gets it.
enum Keys {
    /// It gets it once it is seen and known as a menu.
    Waits,
    /// It has it from this surface, which has it again after the menu.
    Has(Option<WlSurface>),
    /// Its program has the keyboard in another window, which would lose it to the menu, or the user has turned to something else.
    Not,
}

/// Where the last click on an icon was.
struct Rest {
    /// The button of the icon on the desktop, and the lower edge of that in X11.
    button: Rect,
    at: Point,
    on: OutputId,
    asked: Instant,
    /// When the tray said that it has done the click.
    since: Option<Instant>,
    /// X's pointer is on an icon.
    is_there: bool,
}

/// A click on an icon, which is there until its menu is known: where that goes in X11, and what is free on that display.
struct Click {
    /// The button of the icon on the desktop.
    button: Rect,
    on: OutputId,
    at: Point,
    free: Rect,
    since: Instant,
    /// The icon, once that is known. What its app opens is all that the click is for. That of a program with an icon on the
    /// bus has none.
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
        let button = Rect::new(at.x - BUTTON.width / 2., at.y - BUTTON.height, BUTTON.width, BUTTON.height);
        let screens = &self.x11.screens;
        let free = self.desktop.layout().work_area(on).or_else(|| self.outputs.rect(on)).unwrap_or_default();
        let free = rect_of(screens.to_x11(free).to_f64());
        let at = screens.to_x11(Rect::new(at.x, at.y, 1., 1.)).loc;
        let within = |at: i32, from: f64, length: f64| f64::from(at).min(from + length - 1.).max(from);
        let at = Point::new(within(at.x, free.x, free.width), within(at.y, free.y, free.height));
        self.x11.tray.click = Some(Click { button, on, at, free, since: Instant::now(), icon: None });
        if let Some(rest) = &mut self.x11.tray.rest {
            rest.since = None;
            rest.asked = Instant::now() + 20 * OPENS;
        }
        eprintln!("DBG {:?} place", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis());
        (at.x as i32, at.y as i32)
    }

    /// The last click was on the icon in this window of X11.
    pub(crate) fn x11_icon_clicked(&mut self, icon: u32) {
        let icon = self.x11.manager().and_then(|manager| manager.window(icon)).cloned();
        let tray = &mut self.x11.tray;
        let Some(click) = &mut tray.click else { return };
        click.icon = icon;
        let Click { button, on, at, .. } = *click;
        let is_there = tray.rest.as_ref().is_some_and(|rest| rest.is_there);
        tray.rest = Some(Rest { button, at, on, asked: Instant::now(), since: None, is_there });
        tray.is_clicked = true;
        // X's pointer can be on the icon before this one, and the tray says nothing when this one has gone.
        self.in_real_time(OPENS, Self::look_at_x11_pointer);
    }

    /// Whether the user has just clicked on the icon of a window's app, and on nothing since.
    fn is_of_icon(&mut self, window: &X11Surface) -> bool {
        if self.is_locked() {
            return false;
        }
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
            || self.is_in_x11_menu()
            || !self.is_of_icon(window)
        {
            return None;
        }
        let &Click { at, free, .. } = self.x11.tray.click.as_ref()?;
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

    /// Whether the user's pointer is in what hangs at an icon. What opens then belongs to that, and has its place beside it.
    fn is_in_x11_menu(&self) -> bool {
        let Some(menu) = &self.x11.tray.menu else { return false };
        let under = self.seats.pointer_handle().and_then(|pointer| pointer.current_focus());
        under.is_some_and(|under| self.xdg.window(&root_of(&under)) == Some(menu.id))
    }

    pub(super) fn x11_menu_hangs(&mut self, window: &X11Surface, id: Option<WindowId>) {
        use WmWindowType::{DropdownMenu, Menu as AnyMenu, PopupMenu};
        self.x11.tray.menu = id.map(|id| Menu { id, is_menu: false, keys: Keys::Waits });
        let Some(id) = id else { return };
        if matches!(window.window_type(), Some(DropdownMenu | AnyMenu | PopupMenu)) {
            self.x11_menu_is_known();
        } else {
            self.ask_for_hold(id, Instant::now(), false);
        }
    }

    /// What hangs at an icon is the menu that the click was for.
    fn x11_menu_is_known(&mut self) {
        if let Some(menu) = &mut self.x11.tray.menu {
            menu.is_menu = true;
            self.x11.tray.click = None;
            self.refresh_focus();
        }
    }

    /// Asks whether the pointer of X is held, which only an attempt to do the same tells. It is made with a window that is not
    /// seen: then X answers that of a pointer that is free. To hold that would tell the icon below it that it has left, and
    /// the program would hide its tip.
    fn ask_for_hold(&mut self, id: WindowId, since: Instant, was_held: bool) {
        let tray = self.x11.manager().and_then(|manager| manager.tray()).unwrap_or(x11rb::NONE);
        self.ask_x11(
            move |connection, _| {
                let (how, none) = (GrabMode::ASYNC, x11rb::NONE);
                let hears = EventMask::NO_EVENT;
                let asked = connection.grab_pointer(false, tray, hears, how, how, none, none, x11rb::CURRENT_TIME)?;
                // Any app can have the mark of the tray on a window that is seen.
                connection.ungrab_pointer(x11rb::CURRENT_TIME)?;
                Ok(asked)
            },
            move |state, answer| {
                let Some(menu) = state.x11.tray.menu.as_ref().filter(|menu| menu.id == id) else { return };
                let waits = since.elapsed();
                let is_held = answer.is_some_and(|answer| answer.status == GrabStatus::ALREADY_GRABBED);
                if is_held && was_held {
                    state.x11_menu_is_known();
                } else if is_held {
                    // X can have a menu that holds the pointer before the desktop has its first picture, and this is a tip then.
                    state.in_real_time(LOOKS, move |state| state.ask_for_hold(id, since, true));
                } else if waits < OPENS && matches!(menu.keys, Keys::Waits) && state.x11_menu().is_some() {
                    state.in_real_time(LOOKS.max(waits / 4), move |state| state.ask_for_hold(id, since, false));
                }
            },
        );
    }

    /// The menu at an icon if that is to have the keyboard, which `below` would have without it. It loses it for good when
    /// that is another surface than before.
    pub(crate) fn x11_menu_focus(&mut self, below: Option<&WlSurface>) -> Option<WlSurface> {
        let Menu { id, keys, .. } = self.x11.tray.menu.as_ref().filter(|menu| menu.is_menu)?;
        let id = *id;
        let (waits, has) = match keys {
            Keys::Waits => (true, false),
            Keys::Has(from) => (false, from.as_ref() == below),
            Keys::Not => return None,
        };
        let surface = self.xdg.surface(id)?.clone();
        self.desktop.layout().window(id)?;
        let number = self.xdg.x11_window(id)?;
        // Wine closes the menu of a window that loses the keyboard.
        let leaves = self.x11.tray.focused.as_ref().is_some_and(|focused| focused.since.is_some());
        let gets = waits && self.x11.manager().is_some_and(|manager| leaves || !manager.has_keyboard(number));
        if gets {
            self.hang_keys(Keys::Has(below.cloned()));
        } else if !has {
            self.hang_keys(Keys::Not);
        }
        (gets || has).then_some(surface)
    }

    fn hang_keys(&mut self, keys: Keys) {
        if let Some(menu) = &mut self.x11.tray.menu {
            menu.keys = keys;
        }
    }

    /// Whether the menu at an icon has the keyboard that is another window's.
    pub(crate) fn x11_menu_has_keys(&self) -> bool {
        self.x11_menu().is_some() && self.x11.tray.menu.as_ref().is_some_and(|menu| matches!(menu.keys, Keys::Has(_)))
    }

    /// The user has pressed on something. A program hears nothing of a press outside of X11, so the menu at its icon would
    /// stay: the tray is told, which has a way to close it.
    pub(crate) fn pressed_beside_x11(&mut self, on: Option<&WlSurface>) {
        self.x11.tray.click = None;
        let is_x11s = on.is_some_and(|on| self.is_x11s(on));
        let is_first = !on.is_some_and(is_shells) && std::mem::take(&mut self.x11.tray.is_clicked);
        if self.x11_menu().is_none() {
            // Programs of Wine share the one that has their icons, so the menu can be of an app that is not known as the icon's.
            if is_first && !is_x11s {
                self.close_x11_menu();
            }
            return;
        }
        if !is_x11s {
            self.close_x11_menu();
        }
        let window = on.and_then(|on| self.desktop.layout().window(self.xdg.window(on)?));
        // The menus in it are windows of X11 as well, of the kind that is never in use.
        if !is_x11s || window.is_none_or(|window| window.standing.takes_focus()) {
            self.hang_keys(Keys::Not);
            self.x11_menu_is_told();
        }
    }

    fn is_x11s(&self, surface: &WlSurface) -> bool {
        surface.client().is_some_and(|client| self.x11.is_server(&client.id()))
    }

    /// Escape closes the menu at an icon. False when there is none, or when its program has the keyboard in a window of its own:
    /// that closes what is innermost by itself.
    pub(crate) fn escapes_x11_menu(&mut self) -> bool {
        let Some(menu) = self.x11_menu().filter(|_| !self.is_locked()) else { return false };
        let has_keys = self.x11_menu_has_keys();
        if self.x11.manager().is_none_or(|manager| !has_keys && manager.has_keyboard(menu)) {
            return false;
        }
        self.close_x11_menu();
        // A program that keeps it open does not get to keep the key too.
        self.x11.tray.menu = None;
        if has_keys {
            self.refresh_focus();
        }
        true
    }

    /// The window of the menu that is open at an icon.
    pub(super) fn x11_menu(&self) -> Option<u32> {
        self.xdg.x11_window(self.x11.tray.menu.as_ref()?.id)
    }

    pub(super) fn x11_menu_has_focus(&mut self, window: Option<u32>) {
        self.x11.tray.focused = window.map(|window| Focused { window, is_told: false, since: None });
    }

    fn x11_menu_is_told(&mut self) {
        if let Some(focused) = &mut self.x11.tray.focused {
            focused.is_told = true;
        }
    }

    /// Whether the focus of X stays for now at a menu that is to lose it, which is then told to close.
    pub(super) fn x11_menu_keeps_focus(&mut self) -> bool {
        let Some(&Focused { window, is_told, since }) = self.x11.tray.focused.as_ref() else { return false };
        if !self.x11.manager().is_some_and(|manager| manager.is_focus(window)) {
            return false;
        }
        if let Some(since) = since {
            return since.elapsed() < CLOSES;
        }
        self.x11.tray.focused = Some(Focused { window, is_told, since: Some(Instant::now()) });
        if !is_told {
            self.close_x11_menu();
        }
        self.in_real_time(CLOSES, Self::x11_focus_follows);
        true
    }

    fn x11_focus_follows(&mut self) {
        let focus = self.keyboard_focus();
        self.x11_focus(focus.as_ref());
    }

    /// The tray has clicked, which leaves X's pointer on an icon.
    pub(super) fn x11_pointer_rests(&mut self) {
        if self.x11.tray.focused.take_if(|focused| focused.since.is_some()).is_some() {
            self.x11_focus_follows();
        }
        let Some(rest) = &mut self.x11.tray.rest else { return };
        rest.is_there = true;
        eprintln!("DBG {:?} rests since {:?}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis(), rest.since.map(|at| at.elapsed()));
        let asks = ASKS.saturating_sub(rest.since.get_or_insert_with(Instant::now).elapsed());
        if asks.is_zero() {
            self.look_at_x11_pointer();
        } else {
            self.in_real_time(asks, Self::look_at_x11_pointer);
        }
    }

    /// Takes X's pointer from an icon once the user's own has left that.
    pub(crate) fn look_at_x11_pointer(&mut self) {
        let Some(rest) = self.x11.tray.rest.as_ref().filter(|rest| rest.is_there) else { return };
        // A menu follows the pointer, and would lose the entry that a key has chosen. A tip is to go with it.
        let has_menu = self.x11_menu().is_some() && self.x11.tray.menu.as_ref().is_some_and(|menu| menu.is_menu);
        let waits = rest.since.map_or_else(|| rest.asked.elapsed() < OPENS, |since| since.elapsed() < ASKS);
        if waits || has_menu {
            return;
        }
        let under = self.seats.pointer_handle().and_then(|pointer| pointer.current_focus());
        let is_on_bar = !self.is_locked() && under.as_ref().is_some_and(is_shells);
        let is_x11s = under.as_ref().is_some_and(|under| self.is_x11s(under));
        if is_on_bar && rest.button.contains(self.pointer()) || is_x11s {
            return;
        }
        eprintln!("DBG {:?} leaves {:?}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis(), rest.since.map(|at| at.elapsed()));
        let (at, on) = (rest.at, rest.on);
        if let Some(rest) = &mut self.x11.tray.rest {
            rest.is_there = false;
        }
        let outputs = &self.outputs;
        let screen = outputs.rect(on).or_else(|| outputs.rect(*outputs.ids().first()?)).unwrap_or_default();
        let screen = self.x11.screens.to_x11(screen);
        let moved = self.in_x11(|state| -> Result<(), ConnectionError> {
            let Some(manager) = state.x11.manager() else { return Ok(()) };
            let [x, y] = manager.bare_corner(screen, at);
            let connection = manager.wm.connection();
            connection.warp_pointer(x11rb::NONE, manager.root(), 0, 0, 0, 0, x, y)?;
            connection.flush()
        });
        note(moved);
    }

    fn close_x11_menu(&mut self) {
        self.x11_menu_is_told();
        let told = self.in_x11(|state| -> Result<(), ConnectionError> {
            let Some(manager) = state.x11.manager() else { return Ok(()) };
            let Some(tray) = manager.tray() else { return Ok(()) };
            let word = ClientMessageEvent::new(32, tray, manager.atoms._DWERG_TRAY, [0; 5]);
            let connection = manager.wm.connection();
            connection.send_event(false, tray, EventMask::NO_EVENT, word)?;
            connection.flush()
        });
        note(told);
    }
}
