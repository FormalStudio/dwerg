//! The window manager: what X11 windows ask for goes to the layout, and what the layout made of it goes to them.

use std::collections::BTreeMap;

use dwerg_layout::{Command, Edges, Level, Rect, WindowId, WindowState};
use smithay::{
    input::dnd::DndGrabHandler,
    reexports::{
        wayland_server::protocol::wl_surface::WlSurface,
        x11rb::{
            self,
            connection::Connection as _,
            errors::{ConnectionError, ReplyError},
            protocol::xproto::{AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, InputFocus, PropMode},
            wrapper::ConnectionExt as _,
        },
    },
    utils::{Logical, Rectangle},
    wayland::xwayland_shell::{XWaylandShellHandler, XWaylandShellState},
    xwayland::{
        X11Surface, X11Wm, XwmHandler,
        xwm::{Reorder, ResizeEdge, WmInputModel, WmWindowProperty, XwmId},
    },
};

#[cfg(feature = "test-control")]
use crate::control::X11Fault;
#[cfg(feature = "test-control")]
use smithay::wayland::compositor::with_states;

use super::{
    place::{from_x11, reachable, to_x11},
    said::{Said, said_by},
    screen::Screen,
    typing::Bound,
};
use crate::{State, surface::root_of, xdg::Limits};

x11rb::atom_manager! {
    /// The names that Smithay's window manager does not tell.
    pub(super) Atoms: AtomsCookie {
        WM_PROTOCOLS,
        WM_TAKE_FOCUS,
        _NET_WM_USER_TIME,
        _NET_WORKAREA,
        _NET_CURRENT_DESKTOP,
        _NET_NUMBER_OF_DESKTOPS,
        _GTK_WORKAREAS,
        _GTK_WORKAREAS_D0,
        _NET_SUPPORTED,
        _NET_FRAME_EXTENTS,
    }
}

/// Smithay's window manager with its windows. All handles into the module are in here.
pub(super) struct Manager {
    pub wm: X11Wm,
    pub atoms: Atoms,
    windows: BTreeMap<u32, Window>,
    /// The window that got the keyboard last.
    focused: Option<u32>,
    pub screen: Screen,
    pub bound: Bound,
}

struct Window {
    surface: X11Surface,
    id: Option<WindowId>,
    /// It has asked for a place since it was seen last.
    asked: bool,
    /// What it was told last.
    told: Option<(Rectangle<i32, Logical>, WindowState, bool)>,
    /// The height of its title bar, as it was told that last.
    bar: Option<u32>,
}

impl Manager {
    pub fn new(wm: X11Wm) -> Result<Self, ReplyError> {
        let atoms = Atoms::new(wm.connection())?.reply()?;
        let (windows, screen, bound) = Default::default();
        let manager = Self { wm, atoms, windows, focused: None, screen, bound };
        manager.support()?;
        Ok(manager)
    }

    pub fn root(&self) -> u32 {
        self.wm.connection().setup().roots.first().map_or(x11rb::NONE, |screen| screen.root)
    }

    /// Whether an app says that the user did not ask for this window.
    fn is_silent(&self, window: u32) -> Result<bool, ReplyError> {
        let property = self.atoms._NET_WM_USER_TIME;
        let time = self.wm.connection().get_property(false, window, property, AtomEnum::CARDINAL, 0, 1)?.reply()?;
        Ok(time.value32().and_then(|mut time| time.next()) == Some(0))
    }

    /// Gives a window the keyboard as it wants it, or takes it from all.
    fn focus(&mut self, to: Option<u32>) -> Result<(), ConnectionError> {
        self.focused = to;
        let connection = self.wm.connection();
        let Some((window, surface)) = to.and_then(|to| Some((to, &self.windows.get(&to)?.surface))) else {
            connection.set_input_focus(InputFocus::NONE, x11rb::NONE, x11rb::CURRENT_TIME)?;
            return connection.flush();
        };
        let model = surface.input_model();
        if matches!(model, WmInputModel::Passive | WmInputModel::LocallyActive) {
            connection.set_input_focus(InputFocus::NONE, window, x11rb::CURRENT_TIME)?;
        }
        if matches!(model, WmInputModel::GloballyActive | WmInputModel::LocallyActive) {
            let word = [self.atoms.WM_TAKE_FOCUS, x11rb::CURRENT_TIME, 0, 0, 0];
            let event = ClientMessageEvent::new(32, window, self.atoms.WM_PROTOCOLS, word);
            connection.send_event(false, window, EventMask::NO_EVENT, event)?;
        }
        connection.flush()
    }

    /// Tells a window where it is and what it is, as far as that is news.
    fn tell(
        &mut self,
        window: u32,
        rect: Rect,
        bar: f64,
        state: WindowState,
        active: bool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let Some(known) = self.windows.get_mut(&window) else { return Ok(()) };
        let surface = &known.surface;
        let extents = surface.frame_extents();
        let mut rect = to_x11(rect);
        rect.loc -= (extents.left, extents.top).into();
        rect.size += (extents.left + extents.right, extents.top + extents.bottom).into();
        let now = (rect, state, active);
        let before = known.told.replace(now);
        let above = to_x11(Rect::new(0., 0., 0., bar)).size.h as u32;
        let above = if bar > 0. { above } else { 0 };
        if known.bar.replace(above) != Some(above) && !surface.is_override_redirect() {
            let connection = self.wm.connection();
            let sides = [0, 0, above, 0];
            connection.change_property32(
                PropMode::REPLACE,
                window,
                self.atoms._NET_FRAME_EXTENTS,
                AtomEnum::CARDINAL,
                &sides,
            )?;
            connection.flush()?;
        }
        if before == Some(now) || surface.is_override_redirect() {
            return Ok(());
        }
        if before.is_none_or(|(before, ..)| before != rect) {
            surface.configure(rect)?;
        }
        surface.set_maximized(state.maximized)?;
        surface.set_fullscreen(state.fullscreen)?;
        surface.set_hidden(state.minimized)?;
        surface.set_above(state.level != Level::Normal)?;
        surface.set_sticky(state.sticky)?;
        surface.set_activated(active)?;
        if active && before.is_none_or(|(.., before)| !before) {
            let surface = surface.clone();
            self.wm.raise_window(&surface)?;
        }
        Ok(self.wm.connection().flush()?)
    }

    /// The smallest and the largest size of a window, and what of its picture is no shadow.
    fn limits(surface: &X11Surface) -> Limits {
        let extents = surface.frame_extents();
        let around = (extents.left + extents.right, extents.top + extents.bottom);
        // What a client writes there can be anything.
        let within = |size: smithay::utils::Size<i32, Logical>| {
            ((size.w.clamp(0, i16::MAX.into()) - around.0).max(0), (size.h.clamp(0, i16::MAX.into()) - around.1).max(0))
        };
        let min = surface.min_size().map(within).unwrap_or_default();
        let max = |max: i32, min: i32| if max > 0 { max.max(min) } else { 0 };
        let own = surface.max_size().map(within).unwrap_or_default();
        Limits {
            min,
            max: (max(own.0, min.0), max(own.1, min.1)),
            shadow: [extents.left, extents.top, extents.right, extents.bottom],
        }
    }
}

/// What went wrong is mostly that the window or Xwayland is gone, which is heard of in another way.
fn note(done: Option<Result<(), impl std::fmt::Display>>) {
    if let Some(Err(error)) = done {
        tracing::debug!(%error, "X11 was not told");
    }
}

impl State {
    fn x11_window(&mut self, window: &X11Surface) -> Option<&mut Window> {
        self.x11.manager()?.windows.get_mut(&window.window_id())
    }

    /// The window of the layout, once it has a picture.
    fn laid_x11_window(&mut self, window: &X11Surface) -> Option<WindowId> {
        let id = self.x11_window(window)?.id?;
        self.desktop.layout().window(id).map(|window| window.id)
    }

    fn say_x11_window(&mut self, window: &X11Surface) -> Said {
        let asked = self.x11_window(window).is_some_and(|known| known.asked);
        let silent = self.x11.manager().is_some_and(|manager| manager.is_silent(window.window_id()).unwrap_or(false));
        said_by(window, asked, silent)
    }

    /// The layout has a window here now.
    pub(crate) fn x11_window_placed(&mut self, window: u32, rect: Rect, bar: f64, state: WindowState, active: bool) {
        let told = self.in_x11(|state_of| {
            let manager = state_of.x11.manager();
            manager.map_or(Ok(()), |manager| manager.tell(window, rect, bar, state, active))
        });
        note(told);
    }

    /// The keyboard went to a surface, or to none.
    pub(crate) fn x11_focus(&mut self, surface: Option<&WlSurface>) {
        let to = surface.and_then(|surface| self.xdg.x11_window(self.xdg.window(&root_of(surface))?));
        if self.x11.manager().is_some_and(|manager| manager.focused != to) {
            let told = self.in_x11(|state| state.x11.manager().map_or(Ok(()), |manager| manager.focus(to)));
            note(told);
        }
    }

    /// Asks a window to close.
    pub(crate) fn close_x11_window(&mut self, window: WindowId) {
        let Some(window) = self.xdg.x11_window(window) else { return };
        let told = self.in_x11(|state| {
            let known = state.x11.manager().and_then(|manager| manager.windows.get(&window));
            known.map_or(Ok(()), |known| known.surface.close())
        });
        note(told);
    }

    /// The free parts of all outputs.
    fn free_areas(&self) -> Vec<Rect> {
        let layout = self.desktop.layout();
        self.outputs.ids().into_iter().filter_map(|id| layout.work_area(id)).collect()
    }

    /// Where a window goes that wants to be here. The top of one that is used stays in reach, unless it covers a display.
    pub(crate) fn place_for_x11(&self, own: Rect, used: bool) -> Rect {
        let covers = |rect: Rect| {
            own.x <= rect.x
                && own.y <= rect.y
                && own.x + own.width >= rect.x + rect.width
                && own.y + own.height >= rect.y + rect.height
        };
        if !used || self.outputs.ids().into_iter().filter_map(|id| self.outputs.rect(id)).any(covers) {
            return own;
        }
        reachable(own, &self.free_areas())
    }

    fn unmap_x11_window(&mut self, window: &X11Surface) {
        // The X server takes the keyboard from it, and it can come back under the same number.
        if let Some(manager) = self.x11.manager() {
            manager.focused.take_if(|focused| *focused == window.window_id());
        }
        let id = self.x11_window(window).and_then(|known| {
            known.told = None;
            known.id.take()
        });
        if let Some(id) = id {
            self.remove_x11_window(id);
        }
    }

    fn x11_window_wants(&mut self, window: &X11Surface, to: impl Fn(&mut WindowState)) {
        let Some(id) = self.x11_window(window).and_then(|known| known.id) else { return };
        // It may believe that it is that already.
        if let Some(known) = self.x11_window(window) {
            known.told = None;
        }
        self.window_wants(id, None, to);
    }

    /// A window that has answered to a press asks for the hand.
    fn x11_window_taken(&mut self, window: &X11Surface, sides: Option<Edges>) {
        let Some(id) = self.laid_x11_window(window) else { return };
        if let Some((surface, serial)) = self.xdg.surface(id).cloned().zip(self.pressed().map(|pressed| pressed.last)) {
            self.window_taken(&surface, serial, sides);
        }
    }
}

/// What is dragged by Smithay itself, which is nothing here.
impl DndGrabHandler for State {}

impl XWaylandShellHandler for State {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        &mut self.x11.shell
    }

    fn surface_associated(&mut self, _: XwmId, surface: WlSurface, window: X11Surface) {
        self.unmap_x11_window(&window);
        let said = self.say_x11_window(&window);
        let limits = Manager::limits(&window);
        let id = self.xdg.add_x11_window(surface.clone(), window.window_id(), said, limits);
        if let Some(known) = self.x11_window(&window) {
            known.id = id;
        }
        // It can have a picture already.
        self.commit_window(&surface);
    }
}

impl XwmHandler for State {
    fn xwm_state(&mut self, _: XwmId) -> &mut X11Wm {
        #[expect(clippy::panic, reason = "State::in_x11 is around this, and there is nothing to give")]
        self.x11.manager().map(|manager| &mut manager.wm).unwrap_or_else(|| panic!("the window manager is gone"))
    }

    fn dispatch(&mut self, xwm: XwmId, work: impl FnOnce(&mut Self)) {
        if self.x11.manager().is_some_and(|manager| manager.wm.id() == xwm) {
            self.in_x11(work);
        }
    }

    fn new_window(&mut self, _: XwmId, window: X11Surface) {
        if let Some(manager) = self.x11.manager() {
            let known = Window { surface: window.clone(), id: None, asked: false, told: None, bar: None };
            manager.windows.insert(window.window_id(), known);
        }
    }

    fn new_override_redirect_window(&mut self, xwm: XwmId, window: X11Surface) {
        self.new_window(xwm, window);
    }

    fn map_window_request(&mut self, _: XwmId, window: X11Surface) {
        note(Some(window.set_mapped(true)));
    }

    /// It is there with its surface.
    fn mapped_override_redirect_window(&mut self, _: XwmId, _: X11Surface) {}

    fn unmapped_window(&mut self, _: XwmId, window: X11Surface) {
        self.unmap_x11_window(&window);
        // The next time it opens is another one.
        if let Some(known) = self.x11_window(&window) {
            known.asked = false;
        }
    }

    fn destroyed_window(&mut self, _: XwmId, window: X11Surface) {
        self.unmap_x11_window(&window);
        if let Some(manager) = self.x11.manager() {
            manager.windows.remove(&window.window_id());
        }
    }

    /// One that the desktop gives its place hears of that again, and one that has its own gets what it wants to the pixel.
    fn configure_request(
        &mut self,
        _: XwmId,
        window: X11Surface,
        x: Option<i32>,
        y: Option<i32>,
        w: Option<u32>,
        h: Option<u32>,
        reorder: Option<Reorder>,
    ) {
        let side = |side: Option<u32>, now: i32| side.map_or(now, |side| side.clamp(1, i16::MAX as u32) as i32);
        let Rectangle { loc, size } = window.last_configure();
        let to = (x.unwrap_or(loc.x), y.unwrap_or(loc.y));
        let rect = Rectangle::new(to.into(), (side(w, size.w), side(h, size.h)).into());
        let Some(id) = self.laid_x11_window(&window) else {
            if let Some(known) = self.x11_window(&window) {
                // GTK 4 names the place it has with every size, which is a wish for none.
                known.asked |= to != (loc.x, loc.y);
            }
            return note(Some(window.configure(rect)));
        };
        let layout = self.desktop.layout();
        if (x, y, w, h) != (None, None, None, None) && !layout.is_placed(id) && !self.is_in_hand(id) {
            let extents = window.frame_extents();
            let mut own = rect;
            own.loc += (extents.left, extents.top).into();
            own.size.w = (own.size.w - extents.left - extents.right).max(1);
            own.size.h = (own.size.h - extents.top - extents.bottom).max(1);
            let (mut own, bar) = (from_x11(own), self.told_bar(id));
            // The place that it asks for is that of its title bar, and the one it was told is its own.
            own.y -= if y.is_some() && to.1 != loc.y { 0. } else { bar };
            own.height += bar;
            let used = layout.window(id).is_some_and(|window| window.standing.takes_focus());
            let rect = self.place_for_x11(own, used);
            self.apply_for_an_app(Command::SetRect { window: id, rect });
        }
        // Only over the windows of apps in use.
        let used = self.desktop.layout().focus().is_some_and(|used| self.xdg.x11_window(used).is_some());
        if used && matches!(reorder, Some(Reorder::Top)) {
            self.apply_for_an_app(Command::Raise(id));
        }
    }

    fn configure_notify(&mut self, _: XwmId, window: X11Surface, rect: Rectangle<i32, Logical>, _: Option<u32>) {
        if window.is_override_redirect()
            && let Some(id) = self.x11_window(&window).and_then(|known| known.id)
        {
            self.x11_window_moved(id, from_x11(rect));
        }
    }

    fn property_notify(&mut self, _: XwmId, window: X11Surface, property: WmWindowProperty) {
        let Some(id) = self.x11_window(&window).and_then(|known| known.id) else { return };
        match property {
            WmWindowProperty::Title | WmWindowProperty::Class => {
                let info = said_by(&window, false, false).info;
                self.xdg.set_x11_info(id, info);
                if let Some(surface) = self.xdg.surface(id).cloned() {
                    self.window_changed(&surface);
                }
            }
            WmWindowProperty::NormalHints => self.set_x11_limits(id, Manager::limits(&window)),
            WmWindowProperty::FrameExtents => {
                self.set_x11_limits(id, Manager::limits(&window));
                self.set_x11_bar(id, said_by(&window, false, false).barred);
            }
            WmWindowProperty::MotifHints => self.set_x11_bar(id, said_by(&window, false, false).barred),
            WmWindowProperty::TransientFor => {
                let parent = said_by(&window, false, false).parent.and_then(|parent| self.xdg.of_x11_window(parent));
                self.apply_for_an_app(Command::SetParent { window: id, parent });
            }
            _ => {}
        }
    }

    fn maximize_request(&mut self, _: XwmId, window: X11Surface) {
        self.x11_window_wants(&window, |state| state.maximized = true);
    }

    fn unmaximize_request(&mut self, _: XwmId, window: X11Surface) {
        self.x11_window_wants(&window, |state| state.maximized = false);
    }

    fn fullscreen_request(&mut self, _: XwmId, window: X11Surface) {
        self.x11_window_wants(&window, |state| state.fullscreen = true);
    }

    fn unfullscreen_request(&mut self, _: XwmId, window: X11Surface) {
        self.x11_window_wants(&window, |state| state.fullscreen = false);
    }

    fn minimize_request(&mut self, _: XwmId, window: X11Surface) {
        self.x11_window_wants(&window, |state| state.minimized = true);
    }

    fn unminimize_request(&mut self, _: XwmId, window: X11Surface) {
        self.x11_window_wants(&window, |state| state.minimized = false);
    }

    fn above_request(&mut self, _: XwmId, window: X11Surface) {
        self.x11_window_wants(&window, |state| state.level = state.level.max(Level::Above));
    }

    fn unabove_request(&mut self, _: XwmId, window: X11Surface) {
        self.x11_window_wants(&window, |state| state.level = Level::Normal);
    }

    fn stick_request(&mut self, _: XwmId, window: X11Surface) {
        self.x11_window_wants(&window, |state| state.sticky = true);
    }

    fn unstick_request(&mut self, _: XwmId, window: X11Surface) {
        self.x11_window_wants(&window, |state| state.sticky = false);
    }

    fn modal_request(&mut self, _: XwmId, window: X11Surface) {
        self.x11_window_is_modal(&window, true);
    }

    fn unmodal_request(&mut self, _: XwmId, window: X11Surface) {
        self.x11_window_is_modal(&window, false);
    }

    fn demands_attention_request(&mut self, _: XwmId, window: X11Surface) {
        if let Some(id) = self.laid_x11_window(&window) {
            self.ask_for_attention(id);
        }
    }

    fn resize_request(&mut self, _: XwmId, window: X11Surface, _: u32, edge: ResizeEdge) {
        use ResizeEdge::{Bottom, BottomLeft, BottomRight, Left, Right, Top, TopLeft, TopRight};
        let sides = Edges {
            left: matches!(edge, Left | TopLeft | BottomLeft),
            right: matches!(edge, Right | TopRight | BottomRight),
            top: matches!(edge, Top | TopLeft | TopRight),
            bottom: matches!(edge, Bottom | BottomLeft | BottomRight),
        };
        self.x11_window_taken(&window, Some(sides));
    }

    fn move_request(&mut self, _: XwmId, window: X11Surface, _: u32) {
        self.x11_window_taken(&window, None);
    }

    /// All X11 apps are one Wayland client, so one of them may bring a window to the front while any of them is in use.
    fn active_window_request(&mut self, _: XwmId, window: X11Surface, _: u32, _: Option<X11Surface>) {
        let Some(id) = self.laid_x11_window(&window) else { return };
        let used = self.desktop.layout().focus();
        if used.is_none_or(|used| self.xdg.x11_window(used).is_some()) {
            self.apply_for_an_app(Command::ActivateWindow(id));
        } else {
            self.ask_for_attention(id);
        }
    }

    fn randr_primary_output_change(&mut self, _: XwmId, _: Option<String>) {
        self.x11_screen_changed();
    }

    fn disconnected(&mut self, _: XwmId) {
        self.lose_x11();
    }
}

impl State {
    fn x11_window_is_modal(&mut self, window: &X11Surface, modal: bool) {
        note(Some(window.set_modal(modal)));
        if let Some(id) = self.laid_x11_window(window) {
            self.apply_for_an_app(Command::SetModal { window: id, modal });
        }
    }

    /// The place on the desktop of a window that has moved itself.
    fn x11_window_moved(&mut self, id: WindowId, to: Rect) {
        let now = self.desktop.layout().window(id).map(|window| window.rect.size());
        if now == Some(to.size()) {
            self.xdg.set_x11_next(id, None);
            self.apply_for_an_app(Command::SetRect { window: id, rect: to });
        } else {
            // Its picture of that size comes a moment later, and until then the old one stays where it is.
            self.xdg.set_x11_next(id, Some(to));
        }
    }
}

#[cfg(feature = "test-control")]
impl State {
    pub(crate) fn break_x11(&mut self, how: X11Fault) {
        if how == X11Fault::NextRequest {
            self.x11.breaks = true;
            return;
        }
        let id = self.xdg.x11_windows().first().copied();
        let surface = id.and_then(|id| self.xdg.surface(id)).cloned();
        self.in_x11(|state| {
            if how == X11Fault::Hang {
                state.x11.manager().map(|manager| manager.is_silent(manager.root()));
            } else if let Some(surface) = surface {
                #[expect(clippy::panic, reason = "it is planted")]
                with_states(&surface, |_| panic!("planted by a test"));
            }
        });
    }
}
