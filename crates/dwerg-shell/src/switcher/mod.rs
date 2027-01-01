//! The switcher: what Alt+Tab and its kin go through. The compositor reads the keys, opens it and goes to the window; what
//! is here shows where it is, and lets the pointer choose.

mod shape;

use std::{
    ops::Range,
    time::{Duration, Instant},
};

use dwerg_protocol::client::dwerg_surface_v1::Curve;
use dwerg_ui::{
    gpui::{
        App, AppContext, Bounds, Context, Div, Entity, InteractiveElement, IntoElement, MouseMoveEvent, ParentElement,
        Pixels, Point, Render, Role as Name, ScrollDelta, ScrollEvent, SharedString, Stateful,
        StatefulInteractiveElement, Styled, Task, Window, canvas, div, linear_color_stop, linear_gradient,
        prelude::FluentBuilder, px, size,
    },
    style::{Style, Type},
};
use nd_adwaita::{Glyph, button::STROKE, glyph};
use nd_icons::Icon;

use self::shape::{Content, Row, Shape};
use crate::{
    apps::{Apps, one_line},
    icon::AppIcon,
    look::Look,
    model::{Desktop, SwitcherMode, Switching},
    parts::{self, Driver, Kind, Part, Stop},
    surface::{Role, Surface, SurfaceEvent, SurfaceOptions, open_surface},
    words,
};

/// Of the card and of what is selected in it.
const RADIUS: Pixels = px(28.);
const SELECTED: Pixels = px(16.);
/// How long an app is selected until its windows are there, and how long they take to come.
const THUMBNAILS_WAIT: Duration = Duration::from_millis(500);
const THUMBNAILS_FADE: u32 = 100;
/// How long the pointer is on something until that is selected, and how long it counts for nothing after a key.
const HOVER_WAITS: Duration = Duration::from_millis(200);
const KEY_RULES: Duration = Duration::from_millis(500);
/// What the ends of a list that goes on fade over.
const FADE: Pixels = px(24.);
/// The mark of an app that has several windows.
const MARK: Pixels = px(12.);

/// A tile: an app with its windows, or a window.
#[derive(Clone, Debug, PartialEq)]
struct Tile {
    name: SharedString,
    icon: SharedString,
    windows: Range<usize>,
}

/// What it shows.
#[derive(Clone, Debug, PartialEq)]
struct Shown {
    at: Switching,
    tiles: Vec<Tile>,
    /// Whether the windows of the selected app are under it.
    thumbnails: bool,
}

/// The switcher. It is kept closed while nobody switches.
pub struct Switcher {
    desktop: Entity<Desktop>,
    apps: Entity<Apps>,
    now: Option<Shown>,
    /// What is in the picture, which has no room for something larger until the window has another size.
    drawn: Option<Shown>,
    /// Until the windows of the selected app come.
    waits: Task<()>,
    /// Where the pointer was last. One that lies still under what opens or moves selects nothing.
    pointer: Option<Point<Pixels>>,
    /// What the pointer is on, and until when keys rule.
    hovered: Option<(u32, Task<()>)>,
    key_rules: Option<Instant>,
    /// The window that was selected here, so that hearing of it is no key.
    asked: Option<u32>,
    /// The update that the next picture answers.
    owes: Option<u32>,
    /// The largest card there can be.
    room: Pixels,
    is_open: bool,
    surface: Option<Surface>,
    parts: Vec<Part>,
}

impl Shown {
    /// The tile and, in it, the window that are selected.
    fn selected(&self) -> Option<(usize, usize)> {
        let place = self.at.windows.iter().position(|window| *window == self.at.window)?;
        let tile = self.tiles.iter().position(|tile| tile.windows.contains(&place))?;
        Some((tile, place - self.tiles[tile].windows.start))
    }

    /// Whether the selected app has several windows, which can be under it.
    fn has_several(&self) -> bool {
        let selected = self.selected().filter(|_| self.at.mode != SwitcherMode::Windows);
        selected.is_some_and(|(app, _)| self.tiles[app].windows.len() > 1)
    }

    /// The windows that are under the tiles.
    fn thumbnails(&self) -> Range<usize> {
        let selected = self.selected().filter(|_| self.thumbnails);
        selected.map_or(0..0, |(tile, _)| self.tiles[tile].windows.clone())
    }

    /// The pieces of the picture, for the compositor. Windows are in it as they are now.
    fn pieces(&self, shape: &Shape) -> Vec<Part> {
        let at = &self.at;
        let whole = |of: Bounds<Pixels>, stop: Stop| Part::new(Kind::Picture, Driver::Track, of.size, vec![(0, stop)]);
        let live = |window: usize, place: Bounds<Pixels>, stops: Vec<(u32, Stop)>| Part {
            target: at.windows[window],
            ..Part::new(Kind::Preview, Driver::Track, place.size, stops)
        };
        let mut pieces = Vec::new();
        if at.mode == SwitcherMode::Windows {
            pieces.push(Part::new(Kind::Frame, Driver::Track, shape.card.size, vec![(0, Stop::picture(shape.card))]));
            pieces.push(whole(shape.card, Stop::picture(shape.card)));
            let all = shape.tiles.places.iter().zip(&shape.badges).enumerate();
            let seen = all.filter(|(_, (tile, _))| shape.tiles.shows(**tile));
            for (window, (tile, badge)) in seen {
                let face = shape.face(*tile);
                pieces.push(live(window, face, vec![(0, Stop::picture(face))]));
                let on = Stop { source: badge.origin, ..Stop::picture(shape.badge(*tile)) };
                pieces.push(whole(*badge, on));
            }
        } else if self.thumbnails {
            let comes = |stop: Stop| vec![(0, stop.faint(0.)), (1, stop)];
            let frame = vec![(0, Stop::picture(shape.list)), (1, Stop::picture(shape.card))];
            pieces.push(Part::new(Kind::Frame, Driver::Track, shape.card.size, frame));
            pieces.push(whole(shape.card, Stop::picture(shape.card)));
            let all = shape.thumbnails.places.iter().enumerate();
            for (i, cell) in all.filter(|(_, cell)| shape.thumbnails.shows(**cell)) {
                let place = shape.picture(*cell);
                pieces.push(live(self.thumbnails().start + i, place, comes(Stop::picture(place))));
            }
        }
        pieces
    }
}

/// Makes the switcher, closed.
pub fn open(desktop: Entity<Desktop>, apps: Entity<Apps>, cx: &mut App) -> anyhow::Result<Entity<Switcher>> {
    let switcher = cx.new(|cx| {
        cx.subscribe(&desktop, |switcher: &mut Switcher, _, at: &Switching, cx| switcher.go(at.clone(), cx)).detach();
        cx.observe(&apps, |switcher, _, cx| switcher.name(cx)).detach();
        Switcher {
            desktop,
            apps,
            now: None,
            drawn: None,
            waits: Task::ready(()),
            pointer: None,
            hovered: None,
            key_rules: None,
            asked: None,
            owes: None,
            room: px(0.),
            is_open: false,
            surface: None,
            parts: Vec::new(),
        }
    });
    let options =
        SurfaceOptions { role: Role::Switcher, name: "switcher".into(), display: None, size: size(px(1.), px(1.)) };
    let (view, heard) = (switcher.clone(), switcher.downgrade());
    let listener = move |event, cx: &mut App| {
        heard.update(cx, |switcher, cx| switcher.hear(event, cx)).ok();
    };
    let surface = open_surface(cx, options, listener, move |_, _| view)?;
    surface.role().set_radius(RADIUS.into());
    switcher.update(cx, |switcher, _| switcher.surface = Some(surface));
    Ok(switcher)
}

impl Switcher {
    fn hear(&mut self, event: SurfaceEvent, cx: &mut Context<Self>) {
        match event {
            SurfaceEvent::Bounds(most) => {
                self.room = most.width;
                self.measure(cx);
            }
            SurfaceEvent::Update(serial) => {
                self.owes = Some(serial);
                cx.notify();
            }
            SurfaceEvent::Opened(_) => {
                self.is_open = true;
                // Until here nobody could see what is selected.
                self.wait_for_thumbnails(cx);
            }
            SurfaceEvent::Closed(_) => {
                (self.is_open, self.hovered, self.waits) = (false, None, Task::ready(()));
                self.pointer = None;
            }
            _ => {}
        }
    }

    /// The compositor says where it is.
    fn go(&mut self, at: Switching, cx: &mut Context<Self>) {
        if self.asked.take() != Some(at.window) {
            self.key_rules = Some(Instant::now() + KEY_RULES);
            self.hovered = None;
        }
        let (before, mut waits) = (self.now.take(), false);
        let mut now = Shown { tiles: self.tiles(&at, cx), at, thumbnails: false };
        let app = |of: &Shown| (of.at.windows.clone(), of.selected().map(|(app, _)| app));
        if now.at.mode == SwitcherMode::AppWindows {
            now.thumbnails = now.has_several();
        } else if let Some(before) = before.filter(|before| self.is_open && app(before) == app(&now)) {
            now.thumbnails = before.thumbnails;
        } else {
            self.waits = Task::ready(());
            waits = self.is_open;
        }
        self.now = Some(now);
        if waits {
            self.wait_for_thumbnails(cx);
        }
        self.measure(cx);
    }

    /// The windows of the selected app come after a while, when it has several.
    fn wait_for_thumbnails(&mut self, cx: &mut Context<Self>) {
        if self.now.as_ref().is_some_and(|now| !now.thumbnails && now.has_several()) {
            self.waits = cx.spawn(async move |switcher, cx| {
                cx.background_executor().timer(THUMBNAILS_WAIT).await;
                switcher.update(cx, |switcher, cx| switcher.unfold(cx)).ok();
            });
        }
    }

    /// Shows the windows of the selected app.
    fn unfold(&mut self, cx: &mut Context<Self>) {
        if let Some(now) = &mut self.now {
            now.thumbnails = true;
            self.measure(cx);
        }
    }

    /// The names and icons of apps have changed.
    fn name(&mut self, cx: &mut Context<Self>) {
        if let Some(now) = &self.now {
            let tiles = self.tiles(&now.at, cx);
            self.now = self.now.take().map(|now| Shown { tiles, ..now });
            self.measure(cx);
        }
    }

    /// Finds the apps of the windows it goes through.
    fn tiles(&self, at: &Switching, cx: &App) -> Vec<Tile> {
        let apps = self.apps.read(cx);
        let mut start = 0;
        let tile = |count: &u32| {
            let windows = start..start + *count as usize;
            start = windows.end;
            let window = *at.windows.get(windows.clone())?.first()?;
            let app = apps.of_window(window);
            let name = app.map_or_else(|| words::UNKNOWN_APP.into(), |app| app.name.clone());
            let name = if at.mode == SwitcherMode::Windows { self.title(window, cx).unwrap_or(name) } else { name };
            let icon = app.map(|app| app.icon.clone()).unwrap_or_default();
            Some(Tile { name, icon, windows })
        };
        at.counts.iter().map_while(tile).collect()
    }

    fn title(&self, window: u32, cx: &App) -> Option<SharedString> {
        let window = self.desktop.read(cx).windows.get(&window)?;
        Some(one_line(&window.title)).filter(|title| !title.trim().is_empty())
    }

    fn shape(&self, of: &Shown, style: &Style) -> Option<Shape> {
        let (selected, window) = of.selected()?;
        let content = Content {
            tiles: of.tiles.len(),
            selected,
            windows: of.at.mode == SwitcherMode::Windows,
            thumbnails: of.thumbnails().len(),
            window,
            rtl: style.is_rtl(),
        };
        Some(Shape::new(content, self.room, style.shell.look.line_height))
    }

    /// Makes the picture as large as what is in it.
    pub fn measure(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(surface) = self.surface.clone() else { return };
        let switcher = cx.weak_entity();
        // The size is on the grid of the window, which can not be read while a window is what called this.
        cx.defer(move |cx| {
            let done = surface.window().update(cx, |_, window, cx| {
                let wanted = switcher.read_with(cx, |switcher, cx| {
                    let style = Look::of(cx).overview.on(window);
                    switcher.now.as_ref().and_then(|now| switcher.shape(now, &style)).map(|shape| shape.size)
                })?;
                if wanted.is_some_and(|wanted| surface.fit(window, wanted)) {
                    switcher.update(cx, |switcher, _| switcher.pointer = None)?;
                }
                anyhow::Ok(())
            });
            if let Err(error) = done.and_then(|done| done) {
                tracing::debug!("there is no switcher: {error}");
            }
        });
    }

    /// The pointer moves on something that a window stands for.
    fn hover(&mut self, window: u32, at: Point<Pixels>, cx: &mut Context<Self>) {
        if self.pointer.replace(at).is_none_or(|before| before == at) {
            return;
        }
        if self.hovered.as_ref().is_some_and(|(on, _)| *on == window) {
            return;
        }
        if self.key_rules.is_some_and(|until| Instant::now() < until) {
            return;
        }
        let waits = cx.spawn(async move |switcher, cx| {
            cx.background_executor().timer(HOVER_WAITS).await;
            switcher.update(cx, |switcher, cx| switcher.select(window, cx)).ok();
        });
        self.hovered = Some((window, waits));
    }

    fn select(&mut self, window: u32, cx: &mut Context<Self>) {
        if self.now.as_ref().is_some_and(|now| now.at.window != window) {
            self.asked = Some(window);
            self.desktop.read(cx).select(window);
        }
    }

    /// A wheel goes on by one with each of its steps.
    fn scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let ScrollDelta::Lines(lines) = event.delta else { return };
        let turned = if Look::of(cx).overview.is_rtl() { lines.y - lines.x } else { lines.y + lines.x };
        let Some((now, (tile, window))) = self.now.as_ref().and_then(|now| Some((now, now.selected()?))) else {
            return;
        };
        if turned == 0. {
            return;
        }
        let step = |at: usize, count: usize| if turned > 0. { (at + count - 1) % count } else { (at + 1) % count };
        let place = if now.at.mode == SwitcherMode::AppWindows {
            let windows = &now.tiles[tile].windows;
            windows.start + step(window, windows.len())
        } else {
            now.tiles[step(tile, now.tiles.len())].windows.start
        };
        let to = now.at.windows[place];
        self.select(to, cx);
    }

    /// Something that stands for a window and lies here in the picture.
    fn stand_in(
        &self,
        id: (&'static str, usize),
        window: u32,
        name: SharedString,
        place: Bounds<Pixels>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .role(Name::Button)
            .aria_label(name)
            .absolute()
            .left(place.left())
            .top(place.top())
            .w(place.size.width)
            .h(place.size.height)
            .cursor_default()
            .on_mouse_move(cx.listener(move |switcher, event: &MouseMoveEvent, _, cx| {
                switcher.hover(window, event.position, cx);
            }))
            .on_click(cx.listener(move |switcher, _, _, cx| switcher.desktop.read(cx).activate(window)))
    }

    /// Has the compositor show the picture in these pieces, from the commit on that this frame ends with.
    fn cut(&mut self, pieces: Vec<Part>, is_now: bool) {
        let Some(surface) = &self.surface else { return };
        if self.parts != pieces {
            let shown = |parts: &[Part]| parts.iter().any(|part| part.kind == Kind::Frame && part.stops.len() > 1);
            let (before, now) = (shown(&self.parts), shown(&pieces));
            parts::set(surface.role(), &pieces);
            if before != now {
                // It opens with what was asked for, and grows only when it can be seen.
                let time = if now && self.is_open { THUMBNAILS_FADE } else { 0 };
                surface.role().set_track(0, f64::from(u8::from(now)), time, Curve::EaseOutQuad);
            }
            self.parts = pieces;
        }
        if let Some(serial) = self.owes.take_if(|_| is_now) {
            surface.ready(serial);
        }
    }

    fn tile(
        &self,
        i: usize,
        of: &Shown,
        shape: &Shape,
        style: &Style,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let (tile, place, mode) = (&of.tiles[i], shape.tiles.in_view(i), of.at.mode);
        let ink = style.shell.on_osd;
        let is_selected = of.selected().is_some_and(|(selected, _)| selected == i);
        let share = match is_selected {
            true if mode == SwitcherMode::AppWindows && of.thumbnails => 0.1,
            true => 0.2,
            false => 0.,
        };
        let face = div().size(shape.face).flex_none();
        let (face, said, several) = match mode {
            SwitcherMode::Windows => (face, tile.name.clone(), false),
            _ => {
                let icon = AppIcon::new(&tile.icon, shape.face, window, cx).draw();
                (face.child(icon), words::app(&tile.name, tile.windows.len()), tile.windows.len() > 1)
            }
        };
        let name = style.text(div(), Type::Body).w_full().text_center().truncate().child(tile.name.clone());
        let column = div().size_full().p(px(6.)).flex().flex_col().items_center().child(face).child(name);
        let fill = column.rounded(SELECTED).bg(ink.opacity(share)).text_color(ink);
        // In the room under the tile.
        let mark = several.then(|| {
            let mark = glyph(Glyph::symbolic(Icon::ChevronDown, "pan-down-symbolic"), MARK, ink, STROKE);
            div().absolute().left((place.size.width - MARK) / 2.).top(place.size.height).size(MARK).child(mark)
        });
        let element = self.stand_in(("tile", i), of.at.windows[tile.windows.start], said, place, cx);
        let focused = is_selected && !(mode == SwitcherMode::AppWindows && of.thumbnails);
        element.aria_selected(is_selected).when(focused, |tile| tile.aria_focused()).child(fill).children(mark)
    }

    fn thumbnail(&self, i: usize, of: &Shown, shape: &Shape, style: &Style, cx: &Context<Self>) -> Stateful<Div> {
        let (windows, ink) = (of.thumbnails(), style.shell.on_osd);
        let window = of.at.windows[windows.start + i];
        let is_selected = of.at.mode == SwitcherMode::AppWindows && of.at.window == window;
        let title = self.title(window, cx).unwrap_or_else(|| words::UNKNOWN_APP.into());
        let name = style.text(div(), Type::Body).w_full().text_center().truncate().child(title.clone());
        let fill = div().size_full().px(px(6.)).pb(px(6.)).flex().flex_col().justify_end().child(name);
        let fill = fill.rounded(SELECTED).bg(ink.opacity(if is_selected { 0.2 } else { 0. })).text_color(ink);
        let element = self.stand_in(("window", i), window, title, shape.thumbnails.in_view(i), cx);
        element.aria_selected(is_selected).when(is_selected, |tile| tile.aria_focused()).child(fill)
    }
}

impl Render for Switcher {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).overview.on(window);
        let root = div().id("switcher").relative().size_full();
        let room = window.viewport_size();
        let fits = |of: &Shown| self.shape(of, &style).is_some_and(|shape| shape.size == room);
        let is_now = self.now.as_ref().is_some_and(fits);
        if is_now {
            self.drawn = self.now.clone();
        }
        let shape = self.drawn.as_ref().and_then(|of| Some((of, self.shape(of, &style)?)));
        let Some((of, shape)) = shape else { return root };
        let (pieces, osd) = (of.pieces(&shape), style.shell.osd);
        let switcher = cx.entity();
        let cut =
            move |_, (), _: &mut Window, cx: &mut App| switcher.update(cx, |switcher, _| switcher.cut(pieces, is_now));
        let tiles: Vec<_> = (0..of.tiles.len()).map(|i| self.tile(i, of, &shape, &style, window, cx)).collect();
        let shade = |hidden: Pixels, angle: f32| {
            let [end, start] = [linear_color_stop(osd, 0.), linear_color_stop(osd.opacity(0.), 1.)];
            let shade = div().absolute().top_0().bottom_0().w(FADE).bg(linear_gradient(angle, end, start));
            (hidden > px(0.)).then_some(shade)
        };
        let row = |row: &Row, under: Pixels, children: Vec<Stateful<Div>>| {
            let [before, after] = row.hidden();
            div()
                .absolute()
                .left(row.view.left())
                .top(row.view.top())
                .w(row.view.size.width)
                .h(row.view.size.height + under)
                .overflow_hidden()
                .children(children)
                .children(shade(before, 90.).map(Styled::left_0))
                .children(shade(after, 270.).map(Styled::right_0))
        };
        let thumbnails =
            (0..shape.thumbnails.places.len()).map(|i| self.thumbnail(i, of, &shape, &style, cx)).collect();
        // The marks are under the tiles.
        let rows = [row(&shape.tiles, MARK, tiles), row(&shape.thumbnails, px(0.), thumbnails)];
        let badges: Vec<_> = of
            .tiles
            .iter()
            .zip(&shape.badges)
            .enumerate()
            .map(|(i, (tile, place))| {
                let icon = AppIcon::new(&tile.icon, place.size.width, window, cx).draw();
                self.stand_in(("badge", i), of.at.windows[tile.windows.start], tile.name.clone(), *place, cx)
                    .child(icon)
            })
            .collect();
        let card = div().absolute().left_0().top_0().w(shape.card.size.width).h(shape.card.size.height).bg(osd);
        root.on_scroll(cx.listener(|switcher, event: &ScrollEvent, _, cx| switcher.scroll(event, cx)))
            .child(card)
            .children(rows)
            .children(badges)
            .child(canvas(|_, _, _| {}, cut).absolute().size_0())
    }
}
