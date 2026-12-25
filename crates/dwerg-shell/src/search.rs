//! The search entry of the overview. What it finds is not here: whoever looks for it reads [`Search::field`].

use dwerg_ui::{
    field::{Changed, Field},
    gpui::{
        App, AppContext, Context, CursorStyle, DisplayId, Entity, EventEmitter, InteractiveElement, IntoElement,
        KeyDownEvent, ParentElement, Render, Role as Name, StatefulInteractiveElement, Styled, Window, div,
        prelude::FluentBuilder,
    },
};
use nd_adwaita::{Glyph, glyph};
use nd_icons::Icon;

use crate::{
    look::Look,
    model::{Desktop, Overview},
    surface::{Role, State, Surface, SurfaceEvent, SurfaceOptions, open_surface},
    words,
};

/// The keyboard goes on to what is after the entry.
pub struct Leaves;

/// The search entry of a display. It has the keyboard while the overview is open and nothing else took it.
pub struct Search {
    desktop: Entity<Desktop>,
    field: Entity<Field>,
    surface: Option<Surface>,
}

impl EventEmitter<Leaves> for Search {}

/// Opens the search entry of a display.
pub fn open(display: DisplayId, desktop: Entity<Desktop>, cx: &mut App) -> anyhow::Result<Entity<Search>> {
    let search = cx.new(|cx| {
        let field = cx.new(Field::new);
        cx.subscribe(&field, |_, _, Changed, cx| cx.notify()).detach();
        cx.observe(&field, |_, _, cx| cx.notify()).detach();
        Search { desktop, field, surface: None }
    });
    let size = Look::of(cx).overview.entry_size();
    let options = SurfaceOptions { role: Role::Search, name: "".into(), display: Some(display), size };
    let (view, heard) = (search.clone(), search.downgrade());
    let listener = move |event, cx: &mut App| {
        // While it closes it still shows what was looked for.
        if event == SurfaceEvent::Settled(State::Closed) {
            heard.update(cx, |search, cx| search.field.update(cx, Field::clear)).ok();
        }
    };
    let surface = open_surface(cx, options, listener, move |window, cx| {
        window.focus(&view.read(cx).field.read(cx).focus().clone(), cx);
        view
    })?;
    search.update(cx, |search, _| search.surface = Some(surface));
    Ok(search)
}

impl Search {
    /// What is written in it.
    pub fn field(&self) -> &Entity<Field> {
        &self.field
    }

    /// Has the size that the style gives it.
    pub fn measure(&self, cx: &mut App) {
        let Some(surface) = self.surface.clone() else { return };
        cx.defer(move |cx| {
            let wanted = Look::of(cx).overview.entry_size();
            let done = surface.window().update(cx, |_, window, _| {
                if window.viewport_size() != wanted {
                    window.resize(wanted);
                }
            });
            if let Err(error) = done {
                tracing::debug!("the search entry went with its display: {error}");
            }
        });
    }

    /// Takes it off its display.
    pub fn remove(&mut self, cx: &mut App) {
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
        div().size_full().on_key_down(cx.listener(|search, event, _, cx| search.key(event, cx))).child(
            style
                .entry()
                .child(style.entry_icon(icon(Icon::Search, "system-search-symbolic")))
                .child(line)
                .when(written, |entry| entry.child(clear)),
        )
    }
}
