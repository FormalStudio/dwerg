//! What the windows of an output wear in the overview: an icon, a title and a button that closes them. The compositor
//! hangs each on its window's preview and moves it along. It also shows titles and buttons where the pointer is.

use dwerg_ui::{
    caption::{Cell, Sheet},
    gpui::{
        App, AppContext, Bounds, Context, DisplayId, Entity, InteractiveElement, IntoElement, MouseButton,
        ParentElement, Pixels, Render, Role as Name, SharedString, Size, StatefulInteractiveElement, Styled, Window,
        canvas, div, point, px, size,
    },
    style::Style,
};
use nd_adwaita::{Fades, Glyph, ease::OUT_QUAD, fade::Held};
use nd_icons::Icon;

use crate::{
    apps::{Apps, one_line},
    icon::AppIcon,
    look::Look,
    model::{Desktop, Overview},
    parts::{self, Attach, Driver, Kind, Part, Stop},
    surface::{Role, Surface, SurfaceOptions, open_surface},
    words,
};

/// How long the button takes to its new colour.
const FADE: f64 = 0.15;

/// A window as its preview is labelled.
#[derive(Clone, Debug, PartialEq)]
struct Labelled {
    window: u32,
    title: SharedString,
    /// Its name in the icon theme or its path.
    icon: SharedString,
    /// The width of its preview, once the compositor has said it.
    preview: Option<Pixels>,
}

/// The labels of an output's windows.
pub struct Previews {
    display: DisplayId,
    desktop: Entity<Desktop>,
    apps: Entity<Apps>,
    /// What there is to show, and what the picture has room for by now.
    windows: Vec<Labelled>,
    drawn: Vec<Labelled>,
    /// The size of the output.
    room: Size<Pixels>,
    fades: Fades<u32>,
    surface: Option<Surface>,
    parts: Vec<Part>,
}

/// Opens the labels for the windows of a display.
pub fn open(
    display: DisplayId,
    desktop: Entity<Desktop>,
    apps: Entity<Apps>,
    cx: &mut App,
) -> anyhow::Result<Entity<Previews>> {
    let previews = cx.new(|cx| {
        cx.observe(&desktop, |previews: &mut Previews, _, cx| previews.refresh(cx)).detach();
        cx.observe(&apps, |previews, _, cx| previews.refresh(cx)).detach();
        Previews {
            display,
            desktop,
            apps,
            windows: Vec::new(),
            drawn: Vec::new(),
            room: Size::default(),
            fades: Fades::default(),
            surface: None,
            parts: Vec::new(),
        }
    });
    let options = SurfaceOptions { role: Role::Labels, name: "", display: Some(display), size: size(px(1.), px(1.)) };
    let view = previews.clone();
    let surface = open_surface(cx, options, |_, _| {}, move |_, _| view)?;
    previews.update(cx, |previews, cx| {
        previews.surface = Some(surface);
        previews.refresh(cx);
    });
    Ok(previews)
}

impl Previews {
    /// Follows the windows for as long as they can be seen. A title that changes all the time costs nothing before that.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let desktop = self.desktop.read(cx);
        let Some((output, of)) = desktop.output(self.display, cx) else { return };
        let room = size(px(of.size.0 as f32), px(of.size.1 as f32));
        if desktop.overview == Overview::Closed {
            return;
        }
        let apps = self.apps.read(cx);
        let there = desktop.windows.iter().filter(|(_, window)| {
            let on = desktop.workspaces.get(&window.workspace).map(|workspace| workspace.output);
            on == Some(output) && !window.minimized
        });
        let windows: Vec<_> = there
            .map(|(id, window)| {
                let app = apps.of_window(*id);
                let name = app.map_or_else(|| words::UNKNOWN_APP.into(), |app| app.name.clone());
                Labelled {
                    window: *id,
                    title: if window.title.trim().is_empty() { name } else { one_line(&window.title) },
                    icon: app.map(|app| app.icon.clone()).unwrap_or_default(),
                    preview: desktop.previews.get(id).map(|(width, _)| px(*width as f32)),
                }
            })
            .collect();
        if windows == self.windows && room == self.room {
            return;
        }
        (self.windows, self.room) = (windows, room);
        cx.notify();
        let Some(surface) = self.surface.clone() else { return };
        let previews = cx.weak_entity();
        // The width of a text needs the window, which can not be read while a window is what called this.
        cx.defer(move |cx| {
            let done = surface.window().update(cx, |_, window, cx| {
                let wanted = previews.read_with(cx, |previews, cx| {
                    let style = Look::of(cx).overview.on(window);
                    previews.sheet(&previews.windows, &style, window).0.size()
                })?;
                if window.viewport_size() != wanted {
                    window.resize(wanted);
                }
                anyhow::Ok(())
            });
            if let Err(error) = done.and_then(|done| done) {
                tracing::debug!("the labels went with their display: {error}");
            }
        });
    }

    /// The picture for these windows, and what it says of their titles.
    fn sheet(&self, windows: &[Labelled], style: &Style, window: &Window) -> (Sheet, Vec<SharedString>) {
        let most = Sheet::widest(style, windows.len(), self.room);
        let text = |of: &Labelled| style.caption_text(&of.title, of.preview, most, window);
        let (titles, widths): (Vec<_>, Vec<_>) = windows.iter().map(text).unzip();
        (Sheet::new(style, &widths, self.room), titles)
    }

    /// Has the compositor show the picture in these pieces, from the commit on that this frame ends with.
    fn cut(&mut self, parts: Vec<Part>) {
        if let Some(surface) = self.surface.as_ref().filter(|_| self.parts != parts) {
            parts::set(surface.role(), &parts);
            self.parts = parts;
        }
    }
}

/// The pieces of one window, for the compositor.
fn pieces(window: u32, cell: &Cell, style: &Style) -> [Part; 3] {
    let piece = |attach, driver, from: Bounds<Pixels>, stops| Part {
        attach,
        target: window,
        driver,
        ..Part::new(Kind::Picture, driver, from.size, stops)
    };
    let icon = style.caption_icon();
    let shown = |from: Bounds<Pixels>, rect| Stop { source: from.origin, ..Stop::picture(rect) };
    let gone = Stop {
        rect: Bounds { origin: icon.center(), size: Size::default() },
        source: cell.icon.origin,
        ..Stop::picture(icon)
    };
    let title = shown(cell.title, style.caption_title(cell.title.size.width));
    let side = cell.close.size;
    let corner = Bounds { origin: point(-side.width / 2., -side.height / 2.), size: side };
    let close = shown(cell.close, corner);
    let hover = |stop: Stop| vec![(0, stop.faint(0.)), (1, stop)];
    [
        // It grows as the overview opens, and is gone in the app grid.
        piece(
            Attach::WindowBottom,
            Driver::Overview,
            cell.icon,
            vec![(0, gone), (1, shown(cell.icon, icon)), (2, gone)],
        ),
        piece(Attach::WindowBottom, Driver::Hover, cell.title, hover(title)),
        piece(Attach::WindowCorner, Driver::Hover, cell.close, hover(close)),
    ]
}

impl Render for Previews {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).overview.on(window);
        // A picture of the old size has no room for the new ones yet.
        let (sheet, titles) = self.sheet(&self.windows, &style, window);
        let fits = window.viewport_size() == sheet.size();
        let (sheet, titles) = if fits {
            self.drawn = self.windows.clone();
            (sheet, titles)
        } else {
            self.sheet(&self.drawn, &style, window)
        };
        let time = style.time();
        let mut all = Vec::new();
        let mut parts = Vec::new();
        for ((of, title), cell) in self.drawn.iter().zip(titles).zip(sheet.cells()) {
            let id = of.window;
            parts.extend(pieces(id, cell, &style));
            let place = |at: Bounds<Pixels>| div().absolute().left(at.left()).top(at.top());
            let held = if window.is_window_hovered() { self.fades.pointer(id) } else { Held::default() };
            let fill = style.shell.control[match held {
                Held { pressed: true, .. } => 2,
                Held { hovered: true, .. } => 1,
                _ => 0,
            }];
            let (fill, moving) = self.fades.sample(id, fill, time.unwrap_or(0.), time.map_or(0., |_| FADE), OUT_QUAD);
            if moving {
                window.request_animation_frame();
            }
            let go = cx.listener(move |previews, _, _, cx| previews.desktop.read(cx).activate(id));
            let icon = AppIcon::new(&of.icon, cell.icon.size.width, window, cx).draw();
            let icon = div().id(("icon", id)).role(Name::Button).aria_label(of.title.clone()).on_click(go).child(icon);
            let go = cx.listener(move |previews, _, _, cx| previews.desktop.read(cx).activate(id));
            let title = style.caption_pill(title).w(cell.title.size.width).id(("title", id)).on_click(go);
            let press = |pressed| {
                cx.listener(move |previews: &mut Self, _: &_, _, cx: &mut Context<Self>| {
                    previews.fades.set_pointer(id, |held| held.pressed = pressed);
                    cx.notify();
                })
            };
            let close = style
                .caption_button(div().id(("close", id)), Glyph::symbolic(Icon::X, "window-close-symbolic"), fill)
                .role(Name::Button)
                .aria_label(words::close(&of.title))
                .on_hover(cx.listener(move |previews, hovered: &bool, _, cx| {
                    previews.fades.set_pointer(id, |held| held.hovered = *hovered);
                    cx.notify();
                }))
                .on_mouse_down(MouseButton::Left, press(true))
                .on_click(cx.listener(move |previews, _, _, cx| {
                    previews.fades.set_pointer(id, |held| held.pressed = false);
                    previews.desktop.read(cx).close(id);
                    cx.notify();
                }));
            all.extend([place(cell.icon).child(icon), place(cell.title).child(title), place(cell.close).child(close)]);
        }
        // What the window under the pointer wears is over the icons of the others.
        parts.sort_by_key(|part| part.driver == Driver::Hover);
        let previews = cx.entity();
        let cut = canvas(|_, _, _| {}, move |_, (), _, cx| previews.update(cx, |previews, _| previews.cut(parts)));
        div().relative().size_full().children(all).child(cut.absolute().size_0())
    }
}
