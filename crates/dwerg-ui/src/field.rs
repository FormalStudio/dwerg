//! A line of text to write in.
//!
//! It belongs in `nd-adwaita` as soon as that has one: nothing here is only the shell's.

use std::ops::Range;

use nd_gpui::gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementInputHandler, Entity, EntityInputHandler, EventEmitter,
    FocusHandle, Font, Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Role, ShapedLine, SharedString,
    StatefulInteractiveElement, Styled, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, canvas, div, fill,
    font, linear_color_stop, linear_gradient, point, px, size,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::{
    sight::{Letters, runs_left},
    style::{Style, Type},
};

/// Advertise the focused entry for the on-screen keyboard without giving the platform
/// a copy of the secret. Its owner handles keystrokes and wipes its own storage.
pub fn private_input(focus: &FocusHandle) -> impl IntoElement + use<> {
    let focus = focus.clone();
    canvas(|_, _, _| {}, move |bounds, _, window, cx| window.handle_input(&focus, PrivateInput(bounds), cx))
        .absolute()
        .size_full()
}

struct PrivateInput(Bounds<Pixels>);

impl nd_gpui::gpui::InputHandler for PrivateInput {
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut App) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: 0..0, reversed: false })
    }

    fn marked_text_range(&mut self, _: &mut Window, _: &mut App) -> Option<Range<usize>> {
        None
    }

    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<String> {
        None
    }

    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, _: &str, _: &mut Window, _: &mut App) {}

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        _: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut App) {}

    fn bounds_for_range(&mut self, _: Range<usize>, _: &mut Window, _: &mut App) -> Option<Bounds<Pixels>> {
        Some(self.0)
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut App) -> Option<usize> {
        None
    }
}

/// How wide the end of a text that goes on fades out.
const FADE: Pixels = px(16.);

/// How long a text can be, in bytes. The whole line is laid out for each frame, and nobody writes one like that by hand.
const MOST: usize = 1024;

/// How far a key goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum By {
    Letter,
    Word,
}

/// A text with what is selected in it, in bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Edit {
    text: String,
    /// Where the selection began and where the caret is. They are the same when nothing is selected.
    anchor: usize,
    caret: usize,
    /// What an input method has not finished yet.
    marked: Option<Range<usize>>,
}

impl Edit {
    fn selected(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    /// Puts a text in the place of a range, as many whole letters of it as there is room for, with the caret after it. A
    /// field has one line.
    fn replace(&mut self, range: Range<usize>, text: &str) -> Range<usize> {
        let room = MOST.saturating_sub(self.text.len() - range.len());
        let ends = text.grapheme_indices(true).map(|(at, letter)| at + letter.len());
        let fits = ends.take_while(|end| *end <= room).last().unwrap_or(0);
        let text = text[..fits].replace(['\n', '\r', '\t'], " ");
        self.text.replace_range(range.clone(), &text);
        self.caret = range.start + text.len();
        self.anchor = self.caret;
        self.marked = None;
        range.start..self.caret
    }

    /// Where a step from the caret ends.
    fn step(&self, by: By, on: bool) -> usize {
        let (before, after) = self.text.split_at(self.caret);
        match (by, on) {
            (By::Letter, true) => self.caret + after.graphemes(true).next().map_or(0, str::len),
            (By::Letter, false) => self.caret - before.graphemes(true).next_back().map_or(0, str::len),
            (By::Word, true) => {
                let word = after.unicode_word_indices().next();
                word.map_or(self.text.len(), |(at, word)| self.caret + at + word.len())
            }
            (By::Word, false) => before.unicode_word_indices().next_back().map_or(0, |(at, _)| at),
        }
    }

    fn go(&mut self, to: usize, extend: bool) {
        self.caret = to;
        if !extend {
            self.anchor = to;
        }
    }

    /// Selects the word at a place.
    fn select_word(&mut self, at: usize) {
        let word = self.text.split_word_bound_indices().rfind(|(start, _)| *start <= at);
        (self.anchor, self.caret) = word.map_or((0, 0), |(start, word)| (start, start + word.len()));
    }

    fn to_utf16(&self, at: usize) -> usize {
        self.text[..at].encode_utf16().count()
    }

    /// The nearest place before one in UTF-16 that a character begins at.
    fn place_at(&self, at: usize) -> usize {
        let mut units = 0;
        let place = self.text.char_indices().find(|(_, letter)| {
            units += letter.len_utf16();
            units > at
        });
        place.map_or(self.text.len(), |(place, _)| place)
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.to_utf16(range.start)..self.to_utf16(range.end)
    }

    fn range_at(&self, range: &Range<usize>) -> Range<usize> {
        let start = self.place_at(range.start);
        start..self.place_at(range.end).max(start)
    }
}

/// The text of a [`Field`] is another.
#[derive(Clone, Copy, Debug)]
pub struct Changed;

/// A line of text that the user writes. [`Style::field`] draws it.
#[derive(Debug)]
pub struct Field {
    focus: FocusHandle,
    edit: Edit,
    /// Whether the pointer selects.
    selects: bool,
    /// How far a text is moved that is longer than there is room.
    scrolled: Pixels,
    drawn: Option<As>,
}

/// How the text was drawn.
#[derive(Clone, Debug)]
struct As {
    font: Font,
    size: Pixels,
    /// Its left upper corner.
    origin: Point<Pixels>,
}

impl As {
    fn line(&self, text: &str, runs: &[TextRun], window: &Window) -> ShapedLine {
        window.text_system().shape_line(text.to_owned().into(), self.size, runs, None)
    }
}

impl EventEmitter<Changed> for Field {}

impl Field {
    /// An empty one.
    pub fn new(cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        Self { focus, edit: Edit::default(), selects: false, scrolled: px(0.), drawn: None }
    }

    /// Its focus.
    pub fn focus(&self) -> &FocusHandle {
        &self.focus
    }

    /// What is written.
    pub fn text(&self) -> &str {
        &self.edit.text
    }

    /// Inline completion belongs only after a caret at the end of the line.
    pub fn at_end(&self) -> bool {
        self.edit.selected() == (self.edit.text.len()..self.edit.text.len()) && self.edit.marked.is_none()
    }

    /// Writes this after what there is, or in the place of what is selected.
    pub fn write(&mut self, text: &str, cx: &mut Context<Self>) {
        let range = self.edit.marked.clone().unwrap_or_else(|| self.edit.selected());
        self.edit.replace(range, text);
        self.changed(cx);
    }

    /// Empties it.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        if !self.edit.text.is_empty() {
            self.edit = Edit::default();
            self.changed(cx);
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(Changed);
        cx.notify();
    }

    /// The letters as they are now, which can be others than those that were drawn last.
    fn letters(&self, window: &Window) -> Letters {
        let text = &self.edit.text;
        let run = |of: &As| TextRun { len: text.len(), font: of.font.clone(), ..TextRun::default() };
        let line = self.drawn.as_ref().filter(|_| !text.is_empty()).map(|of| of.line(text, &[run(of)], window));
        Letters::of(text, &line.unwrap_or_default())
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        if modifiers.alt || modifiers.platform {
            return;
        }
        let by = if modifiers.control { By::Word } else { By::Letter };
        match (event.keystroke.key.as_str(), modifiers.control) {
            ("left", _) => self.sideways(false, by, modifiers.shift, window),
            ("right", _) => self.sideways(true, by, modifiers.shift, window),
            ("home", _) => self.edit.go(0, modifiers.shift),
            ("end", _) => self.edit.go(self.edit.text.len(), modifiers.shift),
            ("backspace", _) => return self.delete(by, false, cx),
            ("delete", _) => return self.delete(by, true, cx),
            ("a", true) => (self.edit.anchor, self.edit.caret) = (0, self.edit.text.len()),
            ("c", true) => self.copy(cx),
            ("x", true) => {
                self.copy(cx);
                return self.delete_selected(cx);
            }
            ("v", true) => {
                cx.stop_propagation();
                return self.paste(cx);
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Moves the caret to the right or left as it is seen, which is back in the text where that runs from right to left.
    fn sideways(&mut self, right: bool, by: By, extend: bool, window: &Window) {
        let letters = self.letters(window);
        let selected = self.edit.selected();
        let ends = [selected.start, selected.end];
        let on = right != letters.rtl();
        let to = match by {
            By::Letter if selected.is_empty() || extend => letters.beside(self.edit.caret, right),
            By::Letter if right == (letters.caret(ends[0]) < letters.caret(ends[1])) => ends[1],
            By::Letter => ends[0],
            By::Word if selected.is_empty() || extend => self.edit.step(by, on),
            By::Word => ends[usize::from(on)],
        };
        self.edit.go(to, extend);
    }

    fn delete(&mut self, by: By, on: bool, cx: &mut Context<Self>) {
        if self.edit.selected().is_empty() {
            self.edit.go(self.edit.step(by, on), true);
        }
        self.delete_selected(cx);
    }

    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if !self.edit.selected().is_empty() {
            self.edit.replace(self.edit.selected(), "");
            self.changed(cx);
        }
    }

    // The owner of the text can be this process, which could not answer while it waits here.
    fn paste(&mut self, cx: &mut Context<Self>) {
        let read = cx.read_from_clipboard_async();
        cx.spawn(async move |field, cx| {
            if let Ok(Some(item)) = read.await
                && let Some(text) = item.text()
            {
                field.update(cx, |field, cx| field.write(&text, cx)).ok();
            }
        })
        .detach();
    }

    fn copy(&self, cx: &mut Context<Self>) {
        let text = &self.edit.text[self.edit.selected()];
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
        }
    }

    /// How far a point is from where the text begins.
    fn along(&self, place: Point<Pixels>) -> Pixels {
        self.drawn.as_ref().map_or(px(0.), |drawn| place.x - drawn.origin.x)
    }

    fn press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let (letters, x) = (self.letters(window), self.along(event.position));
        match event.click_count {
            1 => self.edit.go(letters.place(x), event.modifiers.shift),
            2 => self.edit.select_word(letters.letter(x)),
            _ => (self.edit.anchor, self.edit.caret) = (0, self.edit.text.len()),
        }
        self.selects = event.click_count == 1;
        cx.notify();
    }

    /// Lays the text out, with the caret in sight.
    fn lay_out(&mut self, bounds: Bounds<Pixels>, style: &Style, ink: Hsla, window: &Window) -> Drawn {
        let look = &style.shell.look;
        let mut drawn = As { font: font(style.font()), size: look.text_size, origin: bounds.origin };
        let run = |range: Range<usize>, marked: bool| TextRun {
            len: range.len(),
            font: drawn.font.clone(),
            color: ink,
            background_color: None,
            underline: marked.then(|| UnderlineStyle { color: Some(ink), thickness: px(1.), wavy: false }),
            strikethrough: None,
        };
        let (text, marked) = (&self.edit.text, self.edit.marked.clone().unwrap_or(0..0));
        let runs = [run(0..marked.start, false), run(marked.clone(), true), run(marked.end..text.len(), false)];
        let runs: Vec<_> = runs.into_iter().filter(|run| run.len > 0).collect();
        let line = drawn.line(text, &runs, window);
        let letters = Letters::of(text, &line);
        // The caret is after the text too.
        let caret_wide = look.grid.snap(px(1.));
        let (room, long) = (bounds.size.width - caret_wide, line.width);
        let hidden = (long - room).max(px(0.));
        let caret = letters.caret(self.edit.caret);
        self.scrolled = self.scrolled.max(caret + FADE - room).min(caret - FADE).clamp(px(0.), hidden);
        // A text begins where it is read from, whichever way the rest of the shell runs.
        let from_right = runs_left(text).unwrap_or(style.is_rtl());
        let from = if from_right && hidden == px(0.) { room - long } else { -self.scrolled };
        let origin = point(look.grid.round(bounds.left() + from), bounds.top());
        drawn.origin = origin;
        self.drawn = Some(drawn);
        let place = |[from, to]: [Pixels; 2]| Bounds {
            origin: point(origin.x + from, origin.y),
            size: size(to - from, bounds.size.height),
        };
        let selected = self.edit.selected();
        let selection = letters.spans(&selected).into_iter().map(place).collect();
        let caret = selected.is_empty().then(|| place([caret, caret + caret_wide]));
        let fades = [self.scrolled, hidden - self.scrolled].map(|past| (past / FADE).clamp(0., 1.));
        Drawn { line, origin, selection, caret, fades }
    }
}

/// What a frame shows of a field.
struct Drawn {
    line: ShapedLine,
    origin: Point<Pixels>,
    selection: Vec<Bounds<Pixels>>,
    caret: Option<Bounds<Pixels>>,
    /// How much of the text goes on past the left and the right end.
    fades: [f32; 2],
}

impl EntityInputHandler for Field {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.edit.range_at(&range);
        *adjusted = Some(self.edit.range_to_utf16(&range));
        Some(self.edit.text[range].to_owned())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let range = self.edit.range_to_utf16(&self.edit.selected());
        Some(UTF16Selection { range, reversed: self.edit.caret < self.edit.anchor })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.edit.marked.as_ref().map(|range| self.edit.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.edit.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(range) = range {
            let range = self.edit.range_at(&range);
            self.edit.replace(range, text);
            self.changed(cx);
        } else {
            self.write(text, cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range.map(|range| self.edit.range_at(&range)).or(self.edit.marked.clone());
        let written = self.edit.replace(range.unwrap_or_else(|| self.edit.selected()), text);
        if let Some(selected) = selected {
            let start = self.edit.to_utf16(written.start);
            let selected = self.edit.range_at(&(start + selected.start..start + selected.end));
            // Of a text that was cut the end may be missing.
            (self.edit.anchor, self.edit.caret) = (selected.start.min(written.end), selected.end.min(written.end));
        }
        self.edit.marked = (!written.is_empty()).then_some(written);
        self.changed(cx);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (range, letters) = (self.edit.range_at(&range), self.letters(window));
        let origin = self.drawn.as_ref()?.origin.x;
        let spans = letters.spans(&range);
        let caret = letters.caret(range.start);
        let [from, to] = [spans.first().map_or(caret, |first| first[0]), spans.last().map_or(caret, |last| last[1])];
        Some(Bounds::from_corners(point(origin + from, bounds.top()), point(origin + to, bounds.bottom())))
    }

    fn character_index_for_point(
        &mut self,
        place: Point<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.edit.to_utf16(self.letters(window).place(self.along(place))))
    }
}

impl Style {
    /// The line of a field in this colour, on a surface that is `under` it. `hint` is there while nothing is written.
    pub fn field(
        &self,
        field: &Entity<Field>,
        hint: SharedString,
        [ink, faint, under]: [Hsla; 3],
        window: &Window,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let state = field.read(cx);
        let empty = state.edit.text.is_empty();
        let high = self.shell.look.line_height;
        let (style, drawn, painted, focus) = (self.clone(), field.clone(), field.clone(), state.focus.clone());
        let line = canvas(
            move |bounds, window, cx| drawn.update(cx, |field, _| field.lay_out(bounds, &style, ink, window)),
            move |bounds, drawn, window, cx| paint(&painted, &focus, bounds, drawn, [ink, under], window, cx),
        );
        let hinted = self.text(div(), Type::Body).absolute().inset_0().truncate().text_color(faint);
        let hinted = if self.is_rtl() { hinted.text_right() } else { hinted };
        div()
            .id("field")
            .role(Role::TextInput)
            .aria_label(hint.clone())
            .track_focus(&state.focus)
            .on_key_down(window.listener_for(field, Field::key))
            .on_mouse_down(MouseButton::Left, window.listener_for(field, Field::press))
            .cursor(CursorStyle::IBeam)
            .relative()
            .flex_1()
            .min_w_0()
            .h(high)
            .children(empty.then(|| hinted.child(hint)))
            .child(line.size_full())
    }
}

fn paint(
    field: &Entity<Field>,
    focus: &FocusHandle,
    bounds: Bounds<Pixels>,
    drawn: Drawn,
    [ink, under]: [Hsla; 2],
    window: &mut Window,
    cx: &mut App,
) {
    window.handle_input(focus, ElementInputHandler::new(bounds, field.clone()), cx);
    if focus.is_focused(window) {
        // An input method and the emoji picker open at the caret.
        window.invalidate_character_coordinates();
    }
    let written = !field.read(cx).edit.text.is_empty();
    window.with_content_mask(Some(nd_gpui::gpui::ContentMask { bounds }), |window| {
        drawn.selection.into_iter().for_each(|part| window.paint_quad(fill(part, ink.opacity(0.25))));
        // A glyph that can not be drawn is left out.
        drawn.line.paint(drawn.origin, bounds.size.height, TextAlign::Left, None, window, cx).ok();
        // Between the hint and the icon it would only be in the way.
        let caret = drawn.caret.filter(|_| written && focus.is_focused(window) && window.is_window_active());
        caret.into_iter().for_each(|caret| window.paint_quad(fill(caret, ink)));
        for (share, angle, left) in [(drawn.fades[0], 90., true), (drawn.fades[1], 270., false)] {
            if share > 0. {
                let x = if left { bounds.left() } else { bounds.right() - FADE };
                let over = Bounds { origin: point(x, bounds.top()), size: size(FADE, bounds.size.height) };
                let stops = [linear_color_stop(under.opacity(share), 0.), linear_color_stop(under.opacity(0.), 1.)];
                window.paint_quad(fill(over, linear_gradient(angle, stops[0], stops[1])));
            }
        }
    });
    let moved = field.downgrade();
    window.on_mouse_event(move |event: &MouseMoveEvent, _, window, cx| {
        let selects = |field: &mut Field, cx: &mut Context<Field>| {
            if field.selects {
                field.edit.go(field.letters(window).place(field.along(event.position)), true);
                cx.notify();
            }
        };
        moved.update(cx, selects).ok();
    });
    let ended = field.downgrade();
    window.on_mouse_event(move |_: &MouseUpEvent, _, _, cx| {
        ended.update(cx, |field, _| field.selects = false).ok();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str, caret: usize) -> Edit {
        Edit { text: text.into(), anchor: caret, caret, marked: None }
    }

    #[test]
    fn a_step_is_a_whole_letter_or_word() {
        // A letter with an accent of its own, and a flag, which is two characters.
        let edit = at("e\u{301} \u{1f1f3}\u{1f1f1}", 0);
        assert_eq!(edit.step(By::Letter, true), 3);
        assert_eq!(at(&edit.text, 4).step(By::Letter, true), edit.text.len());
        assert_eq!(at(&edit.text, edit.text.len()).step(By::Letter, false), 4);
        assert_eq!([edit.step(By::Letter, false), at("a", 1).step(By::Letter, true)], [0, 1]);

        let words = "one, two  three";
        assert_eq!([0, 3, 8].map(|from| at(words, from).step(By::Word, true)), [3, 8, 15]);
        assert_eq!([15, 10, 2].map(|from| at(words, from).step(By::Word, false)), [10, 5, 0]);
    }

    #[test]
    fn a_text_takes_the_place_of_what_is_selected_in_one_line() {
        let mut edit = Edit { anchor: 4, ..at("one two", 7) };
        let written = edit.replace(edit.selected(), "a\nb");
        assert_eq!((edit.text.as_str(), written, edit.caret, edit.anchor), ("one a b", 4..7, 7, 7));
        edit.select_word(1);
        assert_eq!(edit.selected(), 0..3);
        edit.select_word(6);
        assert_eq!(edit.selected(), 6..7);
    }

    #[test]
    fn a_text_that_is_too_long_is_cut_after_a_whole_letter() {
        // Three bytes each, of which no number fills it to the last byte.
        let long = "e\u{301}".repeat(50_000);
        let mut edit = at("ab", 1);
        assert_eq!(edit.replace(1..1, &long), 1..1 + 340 * 3);
        assert_eq!((edit.text.len(), edit.caret, edit.text.ends_with("\u{301}b")), (1022, 1021, true));
        edit.replace(1..1, "cde");
        assert_eq!((edit.text.len(), &edit.text[..4]), (MOST, "acde"));
        edit.replace(2..2, "f");
        assert_eq!((edit.text.len(), edit.caret), (MOST, 2), "it is full");
        edit.replace(0..MOST, &long);
        assert_eq!(edit.text.len(), 341 * 3, "what is replaced makes room");
    }

    #[test]
    fn places_of_an_input_method_are_never_inside_of_a_letter() {
        let edit = at("a\u{1f600}b", 0);
        assert_eq!([0, 1, 2, 3, 4, 9].map(|place| edit.place_at(place)), [0, 1, 1, 5, 6, 6]);
        assert_eq!(edit.range_to_utf16(&(1..5)), 1..3);
    }
}
