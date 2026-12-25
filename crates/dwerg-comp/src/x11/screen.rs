//! What X11 knows of the displays beside what Xwayland tells by itself: which one is the primary one, and what is free.

use std::{io, path::Path};

use dwerg_layout::{OutputId, Rect};
use smithay::{
    reexports::x11rb::{
        connection::Connection as _,
        errors::ConnectionError,
        protocol::xproto::{AtomEnum, PropMode},
        wrapper::ConnectionExt as _,
    },
    utils::{Logical, Rectangle},
};

use super::{
    manager::{Atoms, Manager},
    place::to_x11,
};
use crate::State;

/// What was told last.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Screen {
    primary: Option<OutputId>,
    /// Each output with its free part, the primary one first.
    parts: Vec<(Rect, Rect)>,
}

/// Leaves the name of the display where `dwerg-session` finds it, which gives it to the programs of the session.
pub(super) fn write_name(name: &str) -> io::Result<()> {
    let folder = std::env::var_os("XDG_RUNTIME_DIR").ok_or_else(|| io::Error::other("there is no XDG_RUNTIME_DIR"))?;
    std::fs::write(Path::new(&folder).join("dwerg/x11-display"), name)
}

/// The one rectangle that X11 has for what is free on all outputs. Its part on the primary output is what is free there, and
/// at a side where nothing is taken it goes on to the end.
fn free(parts: &[(Rect, Rect)]) -> Rect {
    let Some((own, free)) = parts.first() else { return Rect::default() };
    let end = |rect: &Rect| (rect.x + rect.width, rect.y + rect.height);
    let least = |of: fn(&Rect) -> f64| parts.iter().map(|(rect, _)| of(rect)).fold(f64::INFINITY, f64::min);
    let most = |of: fn(&Rect) -> f64| parts.iter().map(|(rect, _)| of(rect)).fold(f64::NEG_INFINITY, f64::max);
    let left = if free.x > own.x { free.x } else { least(|rect| rect.x) };
    let top = if free.y > own.y { free.y } else { least(|rect| rect.y) };
    let right = if end(free).0 < end(own).0 { end(free).0 } else { most(|rect| rect.x + rect.width) };
    let bottom = if end(free).1 < end(own).1 { end(free).1 } else { most(|rect| rect.y + rect.height) };
    Rect::new(left, top, right - left, bottom - top)
}

fn sides(rect: Rect) -> [u32; 4] {
    let Rectangle { loc, size }: Rectangle<i32, Logical> = to_x11(rect);
    [loc.x, loc.y, size.w, size.h].map(|side| side as u32)
}

impl Manager {
    /// There is one desktop in X11, since windows of the others are hidden from no app.
    fn tell_free(&self, parts: &[(Rect, Rect)]) -> Result<(), ConnectionError> {
        let (connection, root) = (self.wm.connection(), self.root());
        let set = |name, values: &[u32]| {
            connection.change_property32(PropMode::REPLACE, root, name, AtomEnum::CARDINAL, values).map(drop)
        };
        set(self.atoms._NET_NUMBER_OF_DESKTOPS, &[1])?;
        set(self.atoms._NET_CURRENT_DESKTOP, &[0])?;
        set(self.atoms._NET_WORKAREA, &sides(free(parts)))?;
        set(self.atoms._GTK_WORKAREAS_D0, &parts.iter().flat_map(|(_, free)| sides(*free)).collect::<Vec<_>>())?;
        connection.flush()
    }

    /// Says that the names above mean something here.
    pub fn support(&self) -> Result<(), ConnectionError> {
        let Atoms {
            _NET_WORKAREA,
            _GTK_WORKAREAS,
            _NET_CURRENT_DESKTOP,
            _NET_NUMBER_OF_DESKTOPS,
            _NET_WM_USER_TIME,
            ..
        } = self.atoms;
        let names = [_NET_WORKAREA, _GTK_WORKAREAS, _NET_CURRENT_DESKTOP, _NET_NUMBER_OF_DESKTOPS, _NET_WM_USER_TIME];
        let (connection, root) = (self.wm.connection(), self.root());
        connection.change_property32(PropMode::APPEND, root, self.atoms._NET_SUPPORTED, AtomEnum::ATOM, &names)?;
        connection.flush()
    }
}

impl State {
    /// Tells X11 of the displays when something is new. At the end of each turn.
    pub(crate) fn tell_x11_screen(&mut self) {
        if self.x11.manager().is_none() {
            return;
        }
        let layout = self.desktop.layout();
        let primary = layout.primary_output();
        let mut all = self.outputs.ids();
        all.sort_by_key(|id| Some(*id) != primary);
        let parts = all.into_iter().filter_map(|id| Some((self.outputs.rect(id)?, layout.work_area(id)?))).collect();
        let screen = Screen { primary, parts };
        if self.x11.manager().is_none_or(|manager| manager.screen == screen) {
            return;
        }
        let output = primary.and_then(|id| self.outputs.output(id)).cloned();
        self.in_x11(|state| {
            let Some(manager) = state.x11.manager() else { return };
            if let Err(error) = manager.tell_free(&screen.parts) {
                tracing::debug!(%error, "X11 was not told what is free");
            }
            // It does not know a display that has just come, and says so when it does.
            if let Err(error) = manager.wm.set_randr_primary_output(output.as_ref()) {
                tracing::debug!(%error, "X11 has no primary display");
            }
            manager.screen = screen;
        });
    }

    /// Something else than the desktop has changed what X11 knows of the displays.
    pub(super) fn x11_screen_changed(&mut self) {
        if let Some(manager) = self.x11.manager() {
            manager.screen = Screen::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_free_is_exact_on_the_primary_output_and_goes_on_beside_it() {
        let (own, bar) = (Rect::new(0., 0., 1000., 800.), Rect::new(0., 30., 1000., 770.));
        assert_eq!(free(&[(own, bar)]), bar);
        let below = Rect::new(1000., 200., 500., 900.);
        assert_eq!(free(&[(own, bar), (below, below)]), Rect::new(0., 30., 1500., 1070.));
        let dock = Rect::new(60., 30., 940., 700.);
        assert_eq!(free(&[(own, dock), (below, below)]), Rect::new(60., 30., 1440., 700.));
    }
}
