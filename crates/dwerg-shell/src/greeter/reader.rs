//! What the system says where a note has no room for it: its first line there, and all of it when that is asked for.

use dwerg_services::text::one_line;
use dwerg_ui::{
    caret_popup::scaled,
    gpui::{
        Context, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Role as Name, ScrollHandle,
        SharedString, StatefulInteractiveElement, Styled, Window, div, point, prelude::FluentBuilder, px,
    },
    style::{Style, Type},
};
use nd_adwaita::Pointer;

use super::{
    Greeter,
    view::{EDGE, MIDDLE, Paper, Screen, above, face},
};
use crate::{dialog, lock::view::places, words};

/// The most lines a note has.
const LINES: f32 = 2.;
const BELOW: Pixels = px(12.);
const BETWEEN: Pixels = px(14.);

/// What another program has written, line by line, without anything that hides or turns round. Between two paragraphs is one
/// empty line.
pub fn clean(text: &str) -> String {
    let mut clean = String::new();
    let mut has_gap = false;
    for line in text.lines().map(one_line) {
        if line.is_empty() {
            has_gap = !clean.is_empty();
            continue;
        }
        if !clean.is_empty() {
            clean.push_str(if has_gap { "\n\n" } else { "\n" });
        }
        has_gap = false;
        clean.push_str(&line);
    }
    clean
}

/// The first line of a text that a note has no room for.
pub fn first_line(text: &SharedString, wide: Pixels, style: &Style, window: &Window) -> Option<SharedString> {
    let line = style.text_height(&"A".into(), Type::Body, wide, window);
    if style.text_height(text, Type::Body, wide, window) < line * (LINES + 0.5) {
        return None;
    }
    let first = text.lines().next().unwrap_or_default();
    let whole = first.len() == text.len();
    Some(if whole { text.clone() } else { format!("{}\u{2026}", first.trim_end_matches(['.', '\u{2026}'])).into() })
}

/// The text with the places it has in its card.
pub(super) struct Page {
    paragraphs: Vec<SharedString>,
    wide: Pixels,
    top: Pixels,
    /// All of the text, and what is shown of it.
    whole: Pixels,
    shown: Pixels,
    line: Pixels,
}

impl Page {
    pub fn new(text: &str, style: &Style, window: &Window) -> Self {
        let size = window.viewport_size();
        let wide = style.em(540.).min(size.width - px(32.));
        let line = style.em(22.);
        let usual = style.text_height(&"A".into(), Type::Body, wide, window);
        let paragraphs: Vec<SharedString> = text.split("\n\n").map(|text| text.to_owned().into()).collect();
        let lines = |text| style.text_height(text, Type::Body, wide - dialog::PADDING * 2., window) / usual;
        let whole = paragraphs.iter().map(|text| line * lines(text).round() + BETWEEN).sum::<Pixels>() - BETWEEN;
        let around = dialog::PADDING * 2. + style.em(25.) + BELOW * 2. + style.em(38.);
        let (clock, _) = places(size.height, face(window), style);
        let (above, below) = (above(clock, style), size.height - EDGE);
        let shown = whole.min((below - above - around).max(line));
        let high = around + shown;
        let top = (size.height * MIDDLE - high / 2.).min(below - high).max(above);
        Self { paragraphs, wide, top, whole, shown, line }
    }

    pub fn hidden(&self) -> Pixels {
        self.whole - self.shown
    }
}

impl Screen {
    pub(super) fn page(&self, window: &Window, cx: &Context<Self>) -> Option<Page> {
        let style = crate::look::Look::of(cx).overview.on(window);
        self.greeter.read(cx).reads.as_ref().map(|text| Page::new(text, &style, window))
    }

    /// Opens all of a text.
    pub(super) fn read_all(&mut self, text: SharedString, cx: &mut Context<Self>) {
        self.scroll = ScrollHandle::new();
        self.greeter.update(cx, |greeter, cx| greeter.reads(text, cx));
    }

    /// Shows it from this share of what is hidden.
    pub(super) fn reads_from(&mut self, share: f32, cx: &mut Context<Self>) {
        let hidden = self.scroll.max_offset().y;
        self.scroll.set_offset(point(px(0.), -hidden * share));
        cx.notify();
    }

    pub(super) fn read_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.page(window, cx) else { return };
        let hidden = page.hidden();
        let past = -self.scroll.offset().y;
        let to = match key {
            "escape" => return self.greeter.update(cx, Greeter::reads_no_more),
            "tab" if hidden > px(0.) => {
                let next = if self.close.is_focused(window) { &self.text } else { &self.close };
                return window.focus(next, cx);
            }
            "up" => past - page.line,
            "down" => past + page.line,
            "pageup" => past - (page.shown - page.line),
            "pagedown" => past + (page.shown - page.line),
            "home" => px(0.),
            "end" => hidden,
            _ => return,
        };
        self.scroll.set_offset(point(px(0.), -to.clamp(px(0.), hidden)));
        cx.notify();
    }

    /// The text in place of the prompt.
    pub(super) fn reader(&self, page: Page, paper: &Paper, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (style, window, hidden) = (paper.style, paper.window, page.hidden());
        let is_rtl = style.is_rtl();
        let paragraph = |text| style.text(div(), Type::Body).line_height(page.line).child(text);
        let text = div().flex().flex_col().gap(BETWEEN).when(is_rtl, |text| text.text_right());
        let text = text.children(page.paragraphs.into_iter().map(paragraph));
        let screen = cx.weak_entity();
        let moved = move |_: &_, _: &mut Window, cx: &mut dwerg_ui::gpui::App| {
            screen.update(cx, |screen, cx| screen.greeter.update(cx, |greeter, cx| greeter.stays(cx))).ok();
        };
        let past = -self.scroll.offset().y;
        let thumb =
            (hidden > px(0.)).then(|| Self::thumb(page.shown, page.shown / page.whole, past / hidden, is_rtl, cx));
        // Between the letters and the thumb.
        let ring = self.text.is_focused(window).then(|| {
            let (left, right) = if is_rtl { (2., 10.) } else { (10., 2.) };
            let place = div().absolute().top(px(-4.)).bottom(px(-4.)).left(px(-left)).right(px(-right));
            place.child(style.shell.focus_ring(false, px(8.)))
        });
        let text = div()
            .id("message")
            .role(Name::Document)
            .aria_label(words::SYSTEM_MESSAGE)
            .track_focus(paper.focus(&self.text))
            .relative()
            .flex()
            .flex_col()
            .h(page.shown)
            .child(dialog::scrolled(text, &self.scroll, hidden, style, moved))
            .children(ring)
            .children(thumb);
        let high = style.em(38.);
        let fills = [0.1, 0.13, 0.16].map(|share| style.shell.text.opacity(share));
        let [rest, hover, press] = fills;
        let close = style.text(div().id("close"), Type::Title).role(Name::Button).track_focus(paper.focus(&self.close));
        let close = Pointer::Own
            .style(close.bg(rest), move |s| s.bg(hover), move |s| s.bg(press))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .h(high)
            .px(style.em(16.))
            .rounded(high / 2.)
            .child(words::CLOSE)
            .children(self.close.is_focused(window).then(|| style.shell.focus_ring(false, high / 2.)))
            .on_click(cx.listener(|screen, _, _, cx| screen.greeter.update(cx, Greeter::reads_no_more)));
        let title = style.text(div(), Type::Heading).when(is_rtl, |title| title.text_right());
        let card = style
            .shell
            .menu()
            .id("reader")
            .role(Name::Dialog)
            .aria_label(words::SYSTEM_MESSAGE)
            .w(page.wide)
            .p(dialog::PADDING)
            .gap(BELOW)
            .child(title.child(words::SYSTEM_MESSAGE))
            .child(text)
            .child(div().flex().when(!is_rtl, |row| row.justify_end()).child(close));
        let place = div().absolute().top(page.top).left_0().w_full().flex().justify_center();
        // Nothing behind it can be pressed.
        div().absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, |_, _, _| {}).child(place.child(scaled(
            paper.scale,
            point(0.5, 0.5),
            card,
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_keeps_its_lines_and_loses_what_cannot_be_seen() {
        assert_eq!(clean("\n\n one\u{202e} \t two \r\nthree\n \n\n\nfour\n\n"), "one two\nthree\n\nfour");
        assert_eq!(clean(" \n\u{7}\n"), "");
    }
}
