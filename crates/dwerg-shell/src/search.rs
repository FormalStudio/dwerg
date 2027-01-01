//! The search entry of the overview.

use dwerg_ui::{
    field::{Changed, Field},
    gpui::{
        App, AppContext, Bounds, Context, CursorStyle, DisplayId, Entity, EventEmitter, InteractiveElement,
        IntoElement, KeyDownEvent, ParentElement, Pixels, Render, Role as Name, Size, StatefulInteractiveElement,
        Styled, Window, div, point, prelude::FluentBuilder, px, size,
    },
};
use icu_normalizer::DecomposingNormalizerBorrowed;
use nd_adwaita::{Glyph, glyph};
use nd_icons::Icon;

use crate::{
    apps::Apps,
    grid::{self, Grid},
    look::Look,
    machine::Machine,
    model::{Desktop, Overview},
    parts::{self, Driver, Kind, Part, Stop},
    results::Results,
    surface::{Role, Surface, SurfaceOptions, open_surface},
    words,
};

/// A text without capitals and accents.
pub fn folded(text: &str) -> String {
    let plain = DecomposingNormalizerBorrowed::new_nfd().normalize(&text.to_lowercase()).into_owned();
    plain.replace(|c| matches!(c, '\u{300}'..='\u{36f}'), "")
}

/// The keyboard goes on to what is after the entry.
pub struct Leaves;

/// The search entry of a display. It has the keyboard while the overview is open and nothing else took it.
pub struct Search {
    desktop: Entity<Desktop>,
    field: Entity<Field>,
    surface: Option<Surface>,
    pub(crate) results: Results,
    display: DisplayId,
    /// The display's size in logical pixels. The one that GPUI has is wrong at a fractional scale.
    screen: Option<(i32, i32)>,
    grid: Option<Entity<Grid>>,
    parts: Vec<Part>,
    input: Option<Bounds<Pixels>>,
}

impl EventEmitter<Leaves> for Search {}

// Keep the first row ready behind the entry. Resizing on the way into or out of
// the overview would make the shell commit again during the compositor's motion.
fn room(both: bool, cx: &App) -> Size<Pixels> {
    let style = &Look::of(cx).overview;
    size(px(1044.).max(style.entry_size().width), style.em(if both { 556. } else { 310. }))
}

/// Opens the search entry of a display.
pub fn open(
    display: DisplayId,
    desktop: Entity<Desktop>,
    apps: Entity<Apps>,
    machine: Entity<Machine>,
    cx: &mut App,
) -> anyhow::Result<Entity<Search>> {
    let search = cx.new(|cx| {
        let field = cx.new(Field::new);
        cx.subscribe(&field, |search: &mut Search, field, Changed, cx| {
            let both = search.results.has_both_sections();
            search.results.find(field.read(cx).text(), cx);
            let query = field.read(cx).text().to_owned();
            search.results.find_files(&query, cx);
            search.results.ask(cx);
            if both != search.results.has_both_sections() {
                search.measure(cx);
            }
            cx.notify();
        })
        .detach();
        cx.observe(&machine, |search, _, cx| {
            let both = search.results.has_both_sections();
            if search.results.capabilities(search.field.read(cx).text(), cx) {
                if both != search.results.has_both_sections() {
                    search.measure(cx);
                }
                cx.notify();
            }
        })
        .detach();
        cx.observe(&apps, |search, _, cx| {
            let both = search.results.has_both_sections();
            search.results.refresh(search.field.read(cx).text(), cx);
            if both != search.results.has_both_sections() {
                search.measure(cx);
            }
            if let Some(grid) = &search.grid {
                grid.update(cx, |grid, cx| grid.replace(search.results.items().to_vec(), cx));
            }
            cx.notify();
        })
        .detach();
        cx.observe(&field, |_, _, cx| cx.notify()).detach();
        let mut previous = Overview::Closed;
        let launchers = apps.clone();
        let screen = desktop.read(cx).output(display, cx).map(|(_, output)| output.size);
        cx.observe(&desktop, move |search, desktop, cx| {
            let desktop = desktop.read(cx);
            let overview = desktop.overview;
            let visible = overview != Overview::Closed || desktop.moving;
            let size = desktop.output(search.display, cx).map(|(_, output)| output.size);
            if std::mem::replace(&mut search.screen, size) != size {
                cx.notify();
            }
            if previous == Overview::Closed && overview != Overview::Closed {
                search.results.ask_capabilities(cx);
                search.results.meet(cx);
                launchers.update(cx, |apps, cx| apps.look_for_games(cx));
            }
            if search.grid.is_some() && (previous == Overview::Apps) != (overview == Overview::Apps) {
                cx.notify();
            }
            previous = overview;
            if overview == Overview::Apps && search.grid.is_none() {
                let weak = cx.weak_entity();
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |search, cx| {
                        if search.grid.is_none() && search.desktop.read(cx).overview == Overview::Apps {
                            match grid::open(search.display, cx.weak_entity(), search.results.items().to_vec(), cx) {
                                Ok(grid) => {
                                    cx.observe(&grid, |_, _, cx| cx.notify()).detach();
                                    search.grid = Some(grid);
                                }
                                Err(error) => tracing::error!("no grid: {error:#}"),
                            }
                        }
                    });
                });
            }
            if !visible {
                search.results.clear_preview(cx);
                search.field.update(cx, Field::clear);
                search.drop_grid(cx);
            }
        })
        .detach();
        Search {
            desktop: desktop.clone(),
            field,
            surface: None,
            results: Results::new(apps, desktop, machine, cx),
            display,
            screen,
            grid: None,
            parts: Vec::new(),
            input: None,
        }
    });
    let size = room(false, cx);
    let options = SurfaceOptions { role: Role::Search, name: "".into(), display: Some(display), size };
    let view = search.clone();
    let surface = open_surface(
        cx,
        options,
        |_, _| {},
        move |window, cx| {
            window.focus(&view.read(cx).field.read(cx).focus().clone(), cx);
            view
        },
    )?;
    search.update(cx, |search, _| {
        search.results.file_surface(surface.clone());
        search.surface = Some(surface);
    });
    Ok(search)
}

impl Search {
    /// What is written in it.
    pub fn field(&self) -> &Entity<Field> {
        &self.field
    }

    /// Asks again for what is written, now that others can be asked.
    pub(crate) fn ask(&mut self, cx: &mut Context<Self>) {
        self.results.ask(cx);
        cx.notify();
    }

    /// Has the size that the style gives it.
    pub fn measure(&self, cx: &mut App) {
        let Some(surface) = self.surface.clone() else { return };
        let both = self.results.has_both_sections();
        cx.defer(move |cx| {
            let wanted = room(both, cx);
            let done = surface.window().update(cx, |_, window, _| {
                surface.fit(window, wanted);
            });
            if let Err(error) = done {
                tracing::debug!("the search entry went with its display: {error}");
            }
        });
    }

    fn drop_grid(&mut self, cx: &mut App) {
        if let Some(grid) = self.grid.take() {
            cx.defer(move |cx| grid.update(cx, |grid, cx| grid.remove(cx)));
        }
    }

    fn grid_key(&mut self, event: &KeyDownEvent, rtl: bool, cx: &mut Context<Self>) -> bool {
        if !self.field.read(cx).text().is_empty() || self.desktop.read(cx).overview != Overview::Apps {
            return false;
        }
        let Some(grid) = &self.grid else { return false };
        if event.keystroke.key == "enter" {
            if let Some(id) = grid.read(cx).chosen().map(|app| app.id.clone()) {
                self.results.start(&id, event.keystroke.modifiers.control, cx);
            }
            return true;
        }
        grid.update(cx, |grid, cx| grid.key(event, rtl, cx))
    }

    /// Takes it off its display.
    pub fn remove(&mut self, cx: &mut App) {
        self.drop_grid(cx);
        let Some(surface) = self.surface.take() else { return };
        if let Err(error) = surface.window().update(cx, |_, window, _| window.remove_window()) {
            tracing::debug!("the search entry went with its display: {error}");
        }
    }

    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" if !self.field.read(cx).text().is_empty() => self.field.update(cx, Field::clear),
            "escape" => {
                let desktop = self.desktop.read(cx);
                let back = if desktop.overview == Overview::Apps { Overview::Windows } else { Overview::Closed };
                desktop.show(back);
            }
            "tab" => cx.emit(Leaves),
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl Render for Search {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).overview.on(window);
        let ink = style.shell.text;
        let faint = ink.opacity(0.7);
        let icon = |icon, name| glyph(Glyph::symbolic(icon, name), style.em(16.), faint, nd_adwaita::button::STROKE);
        let hint = words::SEARCH_HINT.into();
        let line = style.field(&self.field, hint, [ink, faint, style.entry_fill()], window, cx);
        let written = !self.field.read(cx).text().is_empty();
        let clear = style.entry_icon(icon(Icon::CircleX, "edit-clear-symbolic")).id("clear");
        let clear = clear
            .role(Name::Button)
            .aria_label(words::CLEAR)
            .cursor(CursorStyle::Arrow)
            .on_click(cx.listener(|search, _, _, cx| search.field.update(cx, Field::clear)));
        let room = window.viewport_size();
        let entry = style.entry_size();
        let left = ((room.width - entry.width) / 2.).round();
        let frame = Bounds::new(point(left, px(0.)), entry);
        // GPUI commits the Wayland surface immediately when setting the input region,
        // even when the next frame has exactly the same entry.
        let input = (!written).then_some(frame);
        if input != self.input {
            window.set_input_region(input.as_ref().map(std::slice::from_ref));
            self.input = input;
        }
        // The entry is drawn long before the overview opens, and again with other apps, another theme, size or scale.
        if !written && let Some((wide, high)) = self.screen {
            grid::read_ahead(self.results.items(), size(px(wide as f32), px(high as f32)), window, cx);
        }
        let mut pieces = vec![];
        if written {
            let picture = Stop::picture(Bounds::new(point(px(0.), px(0.)), room));
            pieces.push(Part::new(Kind::Picture, Driver::Overview, room, vec![(0, picture)]));
        } else if room != entry {
            pieces.push(Part::new(Kind::Frame, Driver::Overview, Size::default(), vec![(0, Stop::picture(frame))]));
        }
        if self.parts != pieces
            && let Some(surface) = &self.surface
        {
            parts::set(surface.role(), &pieces);
            self.parts = pieces;
        }
        let rtl = style.is_rtl();
        let root = div()
            .size_full()
            .capture_key_down(cx.listener(move |search, event, _, cx| {
                if search.grid_key(event, rtl, cx) || search.results.key(event, rtl, cx) {
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(|search, event, _, cx| search.key(event, cx)))
            .child(
                style
                    .entry()
                    .absolute()
                    .left(left)
                    .child(style.entry_icon(icon(Icon::Search, "system-search-symbolic")))
                    .child(line)
                    .when(written, |entry| entry.child(clear)),
            );
        // The icons are on another surface. Only the search surface has keyboard focus in AT-SPI.
        if window.is_a11y_active()
            && !written
            && self.desktop.read(cx).overview == Overview::Apps
            && let Some(app) = self.grid.as_ref().and_then(|grid| grid.read(cx).chosen())
        {
            let id = app.id.clone();
            let choice = div()
                .id(id.clone())
                .role(Name::Button)
                .aria_label(app.name.clone())
                .aria_selected(true)
                .aria_focused()
                .absolute()
                .size_0()
                .on_click(cx.listener(move |search, _, _, cx| search.results.start(&id, false, cx)));
            return root.child(choice);
        }
        root.when(written, |root| root.child(self.results.draw(entry.height + px(27.), &style, window, cx)))
    }
}
