//! What X11 knows of the displays beside what Xwayland tells by itself: which one is the primary one, and what is free.

use std::{
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use dwerg_layout::{OutputId, Rect};
use smithay::{
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::{
        wayland_server::{Client, backend::GlobalId},
        x11rb::{
            self,
            connection::Connection as _,
            errors::{ConnectionError, ReplyOrIdError},
            protocol::{
                randr::{self, ConnectionExt as _},
                render::{self, ConnectionExt as _, PictureWrapper, QueryPictFormatsReply},
                xproto::{
                    AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, CreateGCAux, GcontextWrapper,
                    GetPropertyReply, ImageFormat, PixmapWrapper, PropMode,
                },
            },
            wrapper::ConnectionExt as _,
        },
    },
    utils::{Logical, Rectangle, Transform},
    xwayland::XWaylandClientData,
};

use xcursor::parser::Image;

use super::{
    arrange::{Display, Holds, Screens},
    manager::{Atoms, Manager, note},
};
use crate::State;

/// How much of the resources is read, in words of the protocol.
const MOST_RESOURCES: u32 = 16_384;

/// What was told last.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Screen {
    primary: Option<String>,
    scale: f64,
    cursor: u32,
    theme: String,
    arrow: bool,
    /// Each output with its free part, the primary one first.
    parts: Vec<(Rect, Rect)>,
}

impl Screen {
    pub fn has_primary(&self, name: Option<&str>) -> bool {
        self.primary.as_deref() == name
    }
}

/// The outputs that Xwayland sees, which nobody else does.
#[derive(Default)]
pub(super) struct Outputs(Vec<(Seen, Output, GlobalId)>);

/// What Xwayland is told of one. One with another name is another output.
#[derive(Clone, Debug, PartialEq)]
struct Seen {
    of: OutputId,
    holds: Holds,
    name: String,
    rect: Rectangle<i32, Logical>,
    refresh: i32,
}

/// Whether a client is Xwayland, whichever one runs.
pub(crate) fn is_xwayland(client: &Client) -> bool {
    client.get_data::<XWaylandClientData>().is_some()
}

fn name_file() -> io::Result<PathBuf> {
    let folder = std::env::var_os("XDG_RUNTIME_DIR").ok_or_else(|| io::Error::other("there is no XDG_RUNTIME_DIR"))?;
    Ok(Path::new(&folder).join("dwerg/x11-display"))
}

/// Leaves the name of the display where `dwerg-session` finds it, which gives it to the programs of the session.
pub(super) fn write_name(name: &str) -> io::Result<()> {
    std::fs::write(name_file()?, name)
}

/// Takes away the name that a compositor before this one left.
pub(super) fn forget_name() -> io::Result<()> {
    match std::fs::remove_file(name_file()?) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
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
    [rect.x, rect.y, rect.width, rect.height].map(|side| side as i32 as u32)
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

    /// One size of text holds for all displays, and toolkits read it here or in the [`resources`].
    fn tell_scale(&mut self, scale: f64, cursor: i32, theme: &str) -> Result<(), Box<dyn std::error::Error>> {
        let dots = 96. * scale;
        let whole = scale.floor().max(1.);
        let settings = [
            ("Xft/DPI", (dots * 1024.).round() as i32),
            ("Gdk/WindowScalingFactor", whole as i32),
            // GTK multiplies this one by the factor above.
            ("Gdk/UnscaledDPI", (dots * 1024. / whole).round() as i32),
            ("Gtk/CursorThemeSize", cursor),
        ];
        let sizes = settings.into_iter().map(|(name, value)| (name.to_owned(), value.into()));
        self.wm.set_xsettings(sizes.chain([("Gtk/CursorThemeName".into(), theme.to_owned().into())]))?;
        Ok(())
    }

    fn tell_resources(&self, lines: &[u8]) -> Result<(), ConnectionError> {
        let (connection, root) = (self.wm.connection(), self.root());
        let (name, kind) = (AtomEnum::RESOURCE_MANAGER, AtomEnum::STRING);
        connection.change_property8(PropMode::REPLACE, root, name, kind, lines)?;
        connection.flush()
    }

    /// Makes a picture the pointer over what has none of its own. The order of the requests is that of Smithay's
    /// `X11Wm::set_cursor` (MIT), which waits for the formats.
    fn show_arrow(&self, formats: &QueryPictFormatsReply, image: &Image) -> Result<(), ReplyOrIdError> {
        let (connection, root) = (self.wm.connection(), self.root());
        let Some(format) = formats.formats.iter().find(|format| format.depth == 32) else { return Ok(()) };
        let (width, height) = (image.width as u16, image.height as u16);
        let pixmap = PixmapWrapper::create_pixmap(connection, 32, root, width, height)?;
        let more = render::CreatePictureAux::new();
        let picture = PictureWrapper::create_picture(connection, pixmap.pixmap(), format.id, &more)?;
        let gc = GcontextWrapper::create_gc(connection, pixmap.pixmap(), &CreateGCAux::new())?;
        let (kind, pixels) = (ImageFormat::Z_PIXMAP, &image.pixels_rgba);
        connection.put_image(kind, pixmap.pixmap(), gc.gcontext(), width, height, 0, 0, 0, 32, pixels)?;
        let cursor = connection.generate_id()?;
        connection.render_create_cursor(cursor, picture.picture(), image.xhot as u16, image.yhot as u16)?;
        connection.change_window_attributes(root, &ChangeWindowAttributesAux::new().cursor(cursor))?;
        connection.free_cursor(cursor)?;
        Ok(connection.flush()?)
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

/// The X resources with the size of text and the pointer in them. The user's own lines, as xrdb leaves them there, stay.
fn resources(before: &[u8], scale: f64, cursor: u32, theme: &str) -> Vec<u8> {
    let own = |line: &&[u8]| {
        !line.starts_with(b"Xft.dpi:")
            && !line.starts_with(b"Xcursor.size:")
            && !line.starts_with(b"Xcursor.theme:")
            && !line.is_empty()
    };
    let mut lines: Vec<u8> = Vec::new();
    for line in before.split(|byte| *byte == b'\n').filter(own) {
        lines.extend_from_slice(line);
        lines.push(b'\n');
    }
    let dots = (96. * scale).round();
    lines.extend_from_slice(format!("Xft.dpi:\t{dots}\nXcursor.size:\t{cursor}\nXcursor.theme:\t{theme}\n").as_bytes());
    lines
}

impl State {
    /// Tells X11 of the displays when something is new. At the end of each turn.
    pub(crate) fn tell_x11_screen(&mut self) {
        if self.x11.display.is_none() {
            return;
        }
        self.arrange_x11();
        let layout = self.desktop.layout();
        let screens = &self.x11.screens;
        let parts = screens.displays.iter().flat_map(|display| {
            let free = layout.work_area(display.id).unwrap_or(display.rect);
            screens.parts(display.id, display.rect).into_iter().zip(screens.parts(display.id, free))
        });
        let parts = parts.map(|(own, free)| (own.to_f64(), free.to_f64()));
        let parts = parts.map(|(own, free)| (rect_of(own), rect_of(free))).collect();
        let primary = screens.primary().and_then(|screen| self.x11.outputs.of(screen.of, screen.holds)).cloned();
        let scale = screens.scale;
        let cursor = (self.cursor_size() * scale).round().max(1.) as u32;
        let theme = self
            .settings
            .appearance
            .cursor
            .as_deref()
            .filter(|name| !name.is_empty() && !name.contains(['\n', '\r', '\\', '\0']))
            .unwrap_or("default")
            .to_owned();
        let arrow = self.seats.desktop_arrow(cursor).is_some();
        let screen = Screen { primary: primary.as_ref().map(Output::name), scale, parts, cursor, theme, arrow };
        if self.x11.manager().is_none_or(|manager| manager.screen == screen) {
            return;
        }
        self.in_x11(|state| {
            let Some(manager) = state.x11.manager() else { return };
            let changed = manager.screen.cursor != cursor || manager.screen.theme != screen.theme;
            let (sized, shown) = (changed || manager.screen.scale != scale, changed || !manager.screen.arrow);
            if sized && let Err(error) = manager.tell_scale(scale, cursor as i32, &screen.theme) {
                tracing::debug!(%error, "X11 was not told the size of text");
            }
            if let Err(error) = manager.tell_free(&screen.parts) {
                tracing::debug!(%error, "X11 was not told what is free");
            }
            manager.screen = screen;
            if sized {
                state.tell_x11_resources();
            }
            if shown && arrow {
                state.show_x11_arrow();
            }
            state.tell_x11_primary(primary.as_ref().map(Output::name), 0);
            if !arrow {
                state.request_arrow(cursor);
            }
        });
    }

    fn tell_x11_resources(&mut self) {
        let (name, kind) = (AtomEnum::RESOURCE_MANAGER, AtomEnum::STRING);
        self.ask_x11(
            move |connection, root| connection.get_property(false, root, name, kind, 0, MOST_RESOURCES),
            |state, before: Option<GetPropertyReply>| {
                let told = state.in_x11(|state| {
                    let (Some(manager), Some(before)) = (state.x11.manager(), before) else { return Ok(()) };
                    let Screen { scale, cursor, theme, .. } = &manager.screen;
                    manager.tell_resources(&resources(&before.value, *scale, *cursor, theme))
                });
                note(told);
            },
        );
    }

    fn show_x11_arrow(&mut self) {
        self.ask_x11(
            |connection, _| connection.render_query_pict_formats(),
            |state, formats| {
                let shown = state.in_x11(|state| {
                    let (Some(manager), Some(formats)) = (state.x11.manager(), formats) else { return Ok(()) };
                    let image = state.seats.desktop_arrow(manager.screen.cursor).filter(|image| {
                        image.width <= 512
                            && image.height <= 512
                            && image.xhot < image.width
                            && image.yhot < image.height
                    });
                    image.map_or(Ok(()), |image| manager.show_arrow(&formats, image))
                });
                note(shown);
            },
        );
    }

    /// RandR can still lack the output we just advertised over Wayland. Its primary stays the same then,
    /// so there is no primary change event to try again on. Give Xwayland up to two seconds to catch up.
    fn tell_x11_primary(&mut self, primary: Option<String>, attempt: u32) {
        if self.x11.manager().is_none_or(|manager| !manager.screen.has_primary(primary.as_deref())) {
            return;
        }
        let Some(name) = primary else { return self.set_x11_primary(x11rb::NONE) };
        self.ask_x11(
            |connection, root| connection.randr_get_screen_resources_current(root),
            move |state, all: Option<randr::GetScreenResourcesCurrentReply>| {
                if let Some(all) = all {
                    state.look_for_x11_primary(name, all.outputs, all.config_timestamp, attempt);
                }
            },
        );
    }

    /// Looks for the output of this name among those that are left.
    fn look_for_x11_primary(&mut self, name: String, mut left: Vec<u32>, since: u32, attempt: u32) {
        if self.x11.manager().is_none_or(|manager| !manager.screen.has_primary(Some(&name))) {
            return;
        }
        let Some(output) = left.pop() else {
            if attempt < 7 {
                self.in_real_time(Duration::from_millis(16 << attempt), move |state| {
                    state.tell_x11_primary(Some(name), attempt + 1);
                });
            } else {
                tracing::debug!("X11 has no primary display");
            }
            return;
        };
        self.ask_x11(
            move |connection, _| connection.randr_get_output_info(output, since),
            move |state, info: Option<randr::GetOutputInfoReply>| match info {
                Some(info) if info.name == name.as_bytes() => state.set_x11_primary(output),
                _ => state.look_for_x11_primary(name, left, since, attempt),
            },
        );
    }

    fn set_x11_primary(&mut self, output: u32) {
        let told = self.in_x11(|state| {
            let Some(manager) = state.x11.manager() else { return Ok(()) };
            let connection = manager.wm.connection();
            connection.randr_set_output_primary(manager.root(), output)?;
            connection.flush()
        });
        note(told);
    }

    /// Arranges the displays anew when one is new, has gone or has another place. While a window of X11 is open the scale stays,
    /// since most programs read it once.
    fn arrange_x11(&mut self) {
        let primary = self.desktop.layout().primary_output();
        let mut all = self.outputs.ids();
        all.sort_by_key(|id| Some(*id) != primary);
        let display = |id: OutputId| {
            let (rect, info) = (self.outputs.rect(id)?, self.outputs.info(id)?);
            Some(Display { id, rect, size: info.size, scale: info.scale, refresh: info.refresh })
        };
        let displays: Vec<_> = all.into_iter().filter_map(display).collect();
        // With no display left everything stays where it was.
        if displays.is_empty() {
            return;
        }
        let stays = !self.xdg.x11_windows().is_empty() && self.x11.scale() > 0.;
        let scale = if stays { self.x11.scale() } else { Screens::scale_for(&displays) };
        if self.x11.screens.displays == displays && self.x11.scale() == scale {
            return;
        }
        self.x11.screens = Screens::new(displays, scale);
        self.show_x11_outputs();
        for id in self.xdg.x11_windows() {
            self.place_x11_window_anew(id);
        }
    }

    fn show_x11_outputs(&mut self) {
        let screens = &self.x11.screens;
        let seen = |screen: &super::arrange::Screen| {
            let info = self.outputs.info(screen.of)?;
            let is_only = screens.all.iter().filter(|other| other.of == screen.of).count() == 1;
            let name = if is_only || screen.holds == Holds::Games {
                info.name.clone()
            } else {
                format!("{}-windows", info.name)
            };
            Some(Seen { of: screen.of, holds: screen.holds, name, rect: screen.rect, refresh: info.refresh })
        };
        let wanted: Vec<_> = screens.all.iter().filter_map(seen).collect();
        let mut before = std::mem::take(&mut self.x11.outputs.0);
        for seen in wanted {
            let known = before.iter().position(|(known, ..)| known.name == seen.name && known.of == seen.of);
            let entry = known.map(|index| before.swap_remove(index));
            let (known, output, global) = match entry {
                Some((known, output, global)) => (Some(known), output, Some(global)),
                None => (None, self.x11_output(&seen), None),
            };
            if known.as_ref() != Some(&seen) {
                let mode = Mode { size: (seen.rect.size.w, seen.rect.size.h).into(), refresh: seen.refresh };
                output.modes().into_iter().filter(|other| *other != mode).for_each(|other| output.delete_mode(other));
                output.change_current_state(
                    Some(mode),
                    Some(Transform::Normal),
                    Some(Scale::Integer(1)),
                    Some(seen.rect.loc),
                );
                output.set_preferred(mode);
            }
            let global =
                global.unwrap_or_else(|| output.create_global_with_filter::<Self, _>(&self.display, is_xwayland));
            self.x11.outputs.0.push((seen, output, global));
        }
        before.into_iter().for_each(|(_, output, global)| self.retire(output, [global]));
    }

    fn x11_output(&self, seen: &Seen) -> Output {
        let physical = self.outputs.output(seen.of).map(Output::physical_properties);
        Output::new(
            seen.name.clone(),
            physical.unwrap_or_else(|| PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "Unknown".into(),
                model: "Unknown".into(),
                serial_number: "Unknown".into(),
            }),
        )
    }

    /// Something else than the desktop has changed what X11 knows of the displays.
    pub(super) fn x11_screen_changed(&mut self) {
        if let Some(manager) = self.x11.manager() {
            manager.screen = Screen::default();
        }
    }
}

impl Outputs {
    fn of(&self, id: OutputId, holds: Holds) -> Option<&Output> {
        self.0.iter().find(|(seen, ..)| seen.of == id && seen.holds == holds).map(|(_, output, _)| output)
    }
}

pub(super) fn rect_of(rect: Rectangle<f64, Logical>) -> Rect {
    Rect::new(rect.loc.x, rect.loc.y, rect.size.w, rect.size.h)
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
