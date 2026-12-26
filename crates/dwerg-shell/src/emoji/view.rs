//! How the picker is drawn.

use dwerg_ui::{
    caret_popup::{PADDING, scaled},
    gpui::{
        AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
        MouseMoveEvent, ParentElement, Pixels, Point, Render, Role as Name, ScrollEvent, SharedString, Size,
        StatefulInteractiveElement, Styled, Window, div, point, prelude::FluentBuilder, px, size,
    },
    spring::QUICK,
    style::Style,
};
use nd_adwaita::{Glyph, button::STROKE, glyph, shell::ROW_RADIUS};
use nd_icons::Icon;

use super::{
    Picker,
    list::{COLUMNS, LINES, Line, Place, SECTIONS},
    table::{Entry, Found},
    tones::{TONES, Tones},
};
use crate::{look::Look, words};

/// Between the search row, the grid and the sections.
const GAP: Pixels = px(4.);
/// From the strip of tones to its cells, and to the emoji it is of.
const STRIP: Pixels = px(6.);
/// Between that and the edge.
const STRIP_EDGE: Pixels = px(7.);

/// Without a heading, since the first section is named by its icon alone.
const ICONS: [(Icon, &str); SECTIONS] = [
    (Icon::Clock, "emoji-recent-symbolic"),
    (Icon::Smile, "emoji-people-symbolic"),
    (Icon::User, "emoji-body-symbolic"),
    (Icon::PawPrint, "emoji-nature-symbolic"),
    (Icon::Utensils, "emoji-food-symbolic"),
    (Icon::Car, "emoji-travel-symbolic"),
    (Icon::PartyPopper, "emoji-activities-symbolic"),
    (Icon::Lightbulb, "emoji-objects-symbolic"),
    (Icon::Heart, "emoji-symbols-symbolic"),
    (Icon::Flag, "emoji-flags-symbolic"),
    (Icon::Code, "accessories-character-map-symbolic"),
];

/// Where things are in the picker, from its outer edge.
#[derive(Clone, Copy, Debug)]
pub struct Measures {
    pub size: Size<Pixels>,
    /// The side of a cell.
    pub cell: Pixels,
    /// Where the cells begin.
    pub grid: Point<Pixels>,
    line: Pixels,
    /// The height of the search row and of the sections.
    row: Pixels,
    sections: Pixels,
}

impl Measures {
    pub fn of(style: &Style) -> Self {
        let (cell, row, line) = (style.em(40.), style.em(36.), style.shell.look.grid.hair());
        let edge = line + PADDING;
        let grid = point(edge + GAP, edge + row + GAP);
        let sections = grid.y + cell * LINES as f32 + px(12.);
        let size = size((grid.x) * 2. + cell * COLUMNS as f32, sections + row + edge);
        Self { size, cell, grid, line, row, sections }
    }

    /// How wide the row and the sections are.
    fn wide(&self) -> Pixels {
        self.size.width - (self.line + PADDING) * 2.
    }

    /// An element at a place that is counted from the outer edge, in a surface that counts from inside of its line.
    fn at(&self, x: Pixels, y: Pixels) -> Div {
        div().absolute().left(x - self.line).top(y - self.line)
    }
}

/// A sign in the middle of its cell.
fn sign(style: &Style, entry: &Entry, text: String) -> Div {
    let cell = div().absolute().size_full().flex().items_center().justify_center().whitespace_nowrap();
    let cell = if entry.is_emoji() {
        cell.font_family("Noto Color Emoji").text_size(style.em(26.)).line_height(style.em(32.))
    } else {
        cell.text_size(style.em(20.)).line_height(style.em(26.))
    };
    cell.child(SharedString::from(text))
}

impl Picker {
    /// The selected one by the name it was found by, with the tone that the strip is at.
    fn name(&self) -> SharedString {
        if self.copied.is_some() {
            return words::COPIED.into();
        }
        if let Some(tones) = &self.tones {
            return words::toned(tones.of.get().name(tones.of.language), &tones.named(tones.at));
        }
        self.list.selected().map(|found| found.get().name(found.language).into()).unwrap_or_default()
    }

    fn pin(&self, style: &Style, cx: &Context<Self>) -> impl IntoElement {
        let on = self.pinned || self.shift;
        let (fill, ink) = style.caret_button(on);
        let hover = style.shell.control[1];
        let icon = glyph(Glyph::symbolic(Icon::Pin, "view-pin-symbolic"), style.em(16.), ink, STROKE);
        div()
            .id("pin")
            .role(Name::Button)
            .aria_label(words::KEEP_OPEN)
            .aria_toggled(on.into())
            .flex_none()
            .size(style.em(28.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .map(|pin| match fill {
                Some(fill) => pin.bg(fill),
                None => pin.hover(move |pin| pin.bg(hover)),
            })
            .on_click(cx.listener(|picker, _, _, cx| {
                picker.pinned = !picker.pinned;
                cx.notify();
            }))
            .child(icon)
    }

    fn cell(&self, at: Place, found: Found, number: Option<usize>, style: &Style, cx: &Context<Self>) -> AnyElement {
        let entry = found.get();
        let tone = self.habits.tone(entry.emoji);
        let name = entry.name(self.language);
        let has_tone = entry.has_tones() && tone != [0, 0];
        let label = if has_tone { words::toned(name, &Tones::new(found, tone, None).named(tone)) } else { name.into() };
        let is_selected = self.list.at == at;
        let shell = &style.shell;
        let more = || {
            let side = style.em(4.);
            div().absolute().right(side).bottom(side).size(side).rounded_full().bg(shell.text_second)
        };
        let badge = |number: usize| {
            let side = style.em(14.);
            let badge = div().absolute().right(px(2.)).bottom(px(2.)).size(side).rounded_full();
            let badge = badge.bg(shell.text).text_color(shell.surface).flex().items_center().justify_center();
            badge.text_size(style.em(10.)).line_height(side).font_weight(FontWeight::BOLD).child(number.to_string())
        };
        div()
            .id(("cell", at.line * COLUMNS + at.cell))
            .role(Name::GridCell)
            .aria_label(label)
            .aria_selected(is_selected)
            .aria_column_index(at.cell)
            .when(is_selected && self.tones.is_none(), |cell| cell.aria_focused())
            .relative()
            .flex_none()
            .size_full()
            .w(style.em(40.))
            .rounded(ROW_RADIUS)
            .cursor_default()
            .on_mouse_down(MouseButton::Left, cx.listener(move |picker, _, _, cx| picker.press(at, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |picker, _: &MouseDownEvent, _, cx| {
                    picker.select(at, cx);
                    picker.open_tones(cx);
                }),
            )
            .on_click(cx.listener(move |picker, _, _, cx| picker.click(at, cx)))
            .when(is_selected, |cell| cell.child(style.caret_selection()))
            .child(sign(style, entry, entry.toned(tone)))
            .when(is_selected && entry.has_tones() && number.is_none(), |cell| cell.child(more()))
            .children(number.map(badge))
            .into_any_element()
    }

    /// The lines in view. One that crosses an edge is as faint as little of it is inside.
    fn grid(&self, at: f64, measures: &Measures, style: &Style, cx: &Context<Self>) -> Vec<AnyElement> {
        let numbered = self.alt.then(|| self.numbered());
        let first = at.floor() as usize;
        let lines = self.list.lines.iter().enumerate().skip(first).take(LINES + 1);
        let line = |(i, line): (usize, &Line)| {
            let top = i as f64 - at;
            let inside = (top + 1.).min(LINES as f64 - top).clamp(0., 1.) as f32;
            if inside == 0. {
                return None;
            }
            let row = div().absolute().left_0().top(style.shell.look.grid.snap(measures.cell * top as f32));
            let row = row.w_full().h(measures.cell).opacity(inside);
            Some(match line {
                Line::Heading(section) => {
                    let name = words::EMOJI_SECTIONS[*section];
                    let row = row.id(("line", i)).role(Name::Heading).aria_label(name);
                    row.child(style.caret_heading(name.into())).into_any_element()
                }
                Line::Cells(cells) => {
                    let cell = |(cell, found): (usize, &Found)| {
                        let number = numbered.filter(|line| *line == i).map(|_| cell + 1);
                        self.cell(Place { line: i, cell }, *found, number, style, cx)
                    };
                    let row = row.id(("line", i)).role(Name::Row).aria_row_index(i).flex();
                    row.children(cells.iter().enumerate().map(cell)).into_any_element()
                }
            })
        };
        lines.filter_map(line).collect()
    }

    fn sections(&self, at: f64, measures: &Measures, style: &Style, cx: &Context<Self>) -> Div {
        let on = if self.typed.is_empty() { self.section(at) } else { None };
        let (wide, shell) = (style.em(32.), &style.shell);
        let apart = (measures.wide() - wide) / (SECTIONS - 1) as f32;
        let hover = (shell.control[0], shell.text);
        let sections = ICONS.into_iter().enumerate().map(move |(i, (icon, name))| {
            let is_on = on == Some(i);
            let ink = if is_on { shell.text } else { shell.text_second };
            let icon = glyph(Glyph::symbolic(icon, name), style.em(16.), ink, STROKE);
            div()
                .id(("section", i))
                .role(Name::Tab)
                .aria_label(words::EMOJI_SECTIONS[i])
                .aria_selected(is_on)
                .absolute()
                .left(shell.look.grid.snap(apart * i as f32))
                .top_0()
                .w(wide)
                .h_full()
                .rounded(ROW_RADIUS)
                .flex()
                .items_center()
                .justify_center()
                .when(is_on, |section| section.bg(hover.0))
                .hover(move |section| section.bg(hover.0))
                .on_click(cx.listener(move |picker, _, _, cx| {
                    picker.go(i, cx);
                    cx.notify();
                }))
                .child(icon)
        });
        measures
            .at(measures.line + PADDING, measures.sections)
            .w(measures.wide())
            .h(measures.row)
            .child(div().id("sections").role(Name::TabList).relative().size_full().children(sections))
    }

    /// The strip under the selected emoji, or over it where there is no room, and whether it is still growing.
    fn strip(
        &self,
        tones: &Tones,
        at: f64,
        measures: &Measures,
        style: &Style,
        cx: &Context<Self>,
    ) -> (impl IntoElement + use<>, bool) {
        let shell = &style.shell;
        let cell = measures.cell;
        let entry = tones.of.get();
        let people = if entry.is_two() { 2 } else { 1 };
        let wide = cell * f32::from(TONES) + STRIP * 2.;
        let high = cell * people as f32 + STRIP * 2.;
        let place = self.list.at;
        let middle = measures.grid.x + cell * (place.cell as f32 + 0.5);
        let top = measures.grid.y + cell * (place.line as f64 - at) as f32;
        let is_below = top + cell + GAP + high <= measures.grid.y + cell * LINES as f32;
        let edge = measures.line + STRIP_EDGE;
        let left = (middle - wide / 2.).clamp(edge, measures.size.width - edge - wide);
        let y = if is_below { top + cell + GAP } else { top - GAP - high };

        let choice = |person: usize, tone: u8| {
            let (with, is_at) = (tones.with(person, tone), tones.at[person] == tone);
            let is_live = is_at && person == tones.person;
            let pressed =
                cx.listener(move |picker: &mut Self, _: &dwerg_ui::gpui::ClickEvent, _, cx| picker.pick(with, cx));
            let hover = shell.control[1];
            div()
                .id(("tone", person * usize::from(TONES) + usize::from(tone)))
                .role(Name::MenuItemRadio)
                .aria_label(words::SKIN_TONES[usize::from(tone)])
                .aria_toggled(is_at.into())
                .when(is_live, |choice| choice.aria_focused())
                .relative()
                .flex_none()
                .size(cell)
                .rounded(ROW_RADIUS)
                .when(is_at && !is_live, |choice| choice.bg(hover))
                .hover(move |choice| choice.bg(hover))
                .on_click(pressed)
                .when(is_live, |choice| choice.child(style.caret_selection()))
                .child(sign(style, entry, entry.toned(with)))
        };
        let person = |person: usize| {
            let name = match (people, person) {
                (1, _) => words::SKIN_TONE,
                (_, 0) => words::LEFT_PERSON,
                _ => words::RIGHT_PERSON,
            };
            let line = div().id(("person", person)).role(Name::Group).aria_label(name).flex();
            line.children((0..TONES).map(move |tone| choice(person, tone)))
        };
        let strip = div()
            .id("tones")
            .role(Name::Menu)
            .aria_label(words::SKIN_TONE)
            .occlude()
            .w(wide)
            .h(high)
            .p(STRIP)
            .rounded(px(18.))
            .bg(shell.card)
            .shadow_md()
            .children((0..people).map(person));

        let time = style.time();
        let grows = tones.since.zip(time).map(|(since, now)| (QUICK.start(0., 1., 0., since), now));
        // A spring is at its end half a pixel before it, and this one goes from 0 to 1.
        let shown = grows.map_or(1., |(spring, now)| spring.sample(now).0.clamp(0., 1.) as f32);
        let shown = if shown > 0.995 { 1. } else { shown };
        let about = point((middle - left) / wide, if is_below { 0. } else { 1. });
        let strip = scaled(0.96 + 0.04 * shown, about, strip);
        (measures.at(left, y).w(wide).h(high).opacity(shown).child(strip), shown < 1.)
    }
}

impl Render for Picker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).desktop.on(window);
        let measures = Measures::of(&style);
        let time = style.time();
        let at = self.lines.at(time);
        let mut moves = time.is_some_and(|now| self.lines.moves(now));
        let nothing = (!self.typed.is_empty() && self.list.lines.is_empty()).then(|| {
            let text = div().px(px(12.)).text_color(style.shell.text_second).text_center();
            let text = text.child(words::nothing_found(self.typed.trim()));
            div().absolute().size_full().flex().items_center().justify_center().child(text)
        });
        let strip = self.tones.map(|tones| {
            let (strip, grows) = self.strip(&tones, at, &measures, &style, cx);
            moves |= grows;
            strip
        });
        if moves {
            window.request_animation_frame();
        }
        let row = style.typed_row(&self.typed, words::SEARCH, self.name(), self.pin(&style, cx));
        let row = measures
            .at(measures.line + PADDING, measures.line + PADDING)
            .w(measures.wide())
            .child(row.id("search").role(Name::SearchInput).aria_label(words::SEARCH).aria_value(self.typed.clone()));
        let grid = measures
            .at(measures.grid.x, measures.grid.y)
            .w(measures.cell * COLUMNS as f32)
            .h(measures.cell * LINES as f32)
            .overflow_hidden()
            .id("grid")
            .role(Name::Grid)
            .aria_label(words::EMOJI)
            .aria_column_count(COLUMNS)
            .aria_row_count(self.list.lines.len())
            .children(self.grid(at, &measures, &style, cx))
            .children(nothing);
        style
            .caret_popup(measures.size)
            .id("emoji")
            .role(Name::Dialog)
            .aria_label(words::EMOJI)
            .on_mouse_move(cx.listener(move |picker, event: &MouseMoveEvent, _, cx| {
                picker.point(event.position, &measures, cx);
            }))
            .on_scroll(cx.listener(move |picker, event: &ScrollEvent, _, cx| {
                picker.scroll(event, &measures, cx);
            }))
            .child(row)
            .child(grid)
            .child(self.sections(at, &measures, &style, cx))
            .children(strip)
    }
}
