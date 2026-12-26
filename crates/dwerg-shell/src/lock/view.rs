//! What a display shows of the lock: the time, and under it a hint or the prompt. Behind it is the wallpaper, which is the
//! compositor's.

use dwerg_services::clock::ClockFormat;
use dwerg_ui::{
    gpui::{
        App, AppContext, Context, Entity, FocusHandle, FontFeatures, FontWeight, InteractiveElement, IntoElement,
        KeyDownEvent, MouseButton, ParentElement, Render, Role as Name, SharedString, StatefulInteractiveElement,
        Styled, Window, div, prelude::FluentBuilder, px, relative, white,
    },
    style::{Style, Type},
};
use nd_adwaita::{Glyph, glyph};
use nd_icons::Icon;

use super::{Lock, Stage};
use crate::{look::Look, words};

/// How far down the time and what is under it begin, as shares of the display.
pub(crate) const CLOCK: f32 = 0.14;
pub(crate) const BELOW: f32 = 0.52;

/// The lock on one display.
pub struct Screen {
    lock: Entity<Lock>,
    focus: FocusHandle,
}

impl Screen {
    pub(super) fn new(lock: Entity<Lock>, window: &mut Window, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            cx.observe(&lock, |_, _, cx| cx.notify()).detach();
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            Self { lock, focus }
        })
    }
}

/// The time with its date.
pub(crate) fn clock(format: &ClockFormat, style: &Style) -> impl IntoElement + use<> {
    let now = dwerg_services::clock::now();
    let line =
        |size: f32, high: f32| div().font_family(style.font()).text_size(style.em(size)).line_height(style.em(high));
    div()
        .flex()
        .flex_col()
        .items_center()
        .child(
            line(96., 118.)
                .font_weight(FontWeight::BOLD)
                .font_features(FontFeatures(vec![("tnum".to_owned(), 1)].into()))
                .child(format.text(&now)),
        )
        .child(line(26.66, 33.).mt(style.em(29.)).child(format.day(&now)))
}

/// What says how to begin.
pub(crate) fn hint(style: &Style) -> impl IntoElement + use<> {
    let line = div().font_family(style.font()).text_size(style.em(14.66)).line_height(style.em(31.));
    line.font_weight(FontWeight::BOLD).child(words::LOCK_HINT)
}

/// The line that is written in.
pub(crate) struct Entry {
    pub question: SharedString,
    /// What is written, or a dot for each letter of a secret.
    pub shown: String,
    pub is_secret: bool,
    /// It is looked at, and takes nothing.
    pub is_busy: bool,
    pub icon: (Icon, &'static str),
}

pub(crate) fn dots(count: usize) -> String {
    "\u{25cf}".repeat(count)
}

impl Entry {
    pub fn show(self, style: &Style) -> impl IntoElement + use<> {
        let ink = style.shell.text;
        let faint = ink.opacity(0.7);
        let empty = self.shown.is_empty();
        let line = style.text(div(), Type::Body).flex().flex_1().min_w_0().overflow_hidden().whitespace_nowrap();
        // The end is what somebody who writes looks at.
        let line = if empty { line.text_color(faint).child(self.question.clone()) } else { line.justify_end() };
        let caret = div().flex_none().w(px(1.)).h(style.em(19.)).bg(ink);
        style
            .entry()
            .id("password")
            .role(if self.is_secret { Name::PasswordInput } else { Name::TextInput })
            .aria_label(self.question)
            .when(self.is_busy, |entry| entry.opacity(0.5))
            .child(style.entry_icon(glyph(
                Glyph::symbolic(self.icon.0, self.icon.1),
                style.em(16.),
                faint,
                nd_adwaita::button::STROKE,
            )))
            .child(if empty {
                line
            } else {
                // As long as there is room the text begins at the left.
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .child(line.flex_initial().child(style.text(div(), Type::Body).flex_none().child(self.shown)))
                    .child(caret)
            })
    }
}

/// What is to be known under the entry. Its place is kept, so that nothing moves when there is something.
pub(crate) fn notes<const N: usize>(notes: [Option<SharedString>; N], style: &Style) -> impl IntoElement + use<N> {
    let note = |text| style.text(div(), Type::Body).text_center().max_w(style.em(500.)).child(text);
    let notes: Vec<_> = notes.into_iter().flatten().map(note).collect();
    div().flex().flex_col().items_center().h(style.em(60.)).children(notes)
}

fn prompt(lock: &Lock, style: &Style, caps: bool) -> impl IntoElement + use<> {
    let written = lock.secret.text();
    // Not the letters, and how many there are only as well as anybody can see that writes them.
    let shown = match lock.stage {
        Stage::Asks { echo: true } => written.to_owned(),
        // What was sent stays there until it is known to be wrong.
        Stage::Looks if written.is_empty() => dots(lock.sent),
        _ => dots(written.chars().count()),
    };
    let entry = Entry {
        question: lock.question.clone(),
        shown,
        is_secret: true,
        is_busy: lock.stage == Stage::Looks,
        icon: (Icon::Lock, "system-lock-screen-symbolic"),
    };
    let password = lock.waits_for().map(words::lock_waits).or_else(|| lock.notes.password.clone());
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(style.em(12.))
        .child(style.text(div(), Type::Title).child(lock.user.clone()))
        .child(entry.show(style))
        .child(notes([caps.then(|| words::CAPS_LOCK.into()), password, lock.notes.finger.clone()], style))
}

impl Render for Screen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).overview.on(window);
        let lock = self.lock.read(cx);
        let layout = style.text(div(), Type::Title).absolute().top(style.em(7.)).right(style.em(16.));
        let inside = if lock.prompt {
            prompt(lock, &style, window.capslock().on).into_any_element()
        } else {
            hint(&style).into_any_element()
        };
        let at = |top| div().absolute().top(relative(top)).left_0().w_full().flex().justify_center();
        let clock = clock(&lock.format, &style);
        let pressed = |screen: &mut Self, cx: &mut Context<Self>| screen.lock.update(cx, Lock::touched);
        div()
            .id("lock")
            .role(Name::Group)
            .aria_label(words::LOCK)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|screen, event: &KeyDownEvent, _, cx| {
                screen.lock.update(cx, |lock, cx| lock.key(event, cx));
            }))
            .on_modifiers_changed(cx.listener(|_, _, _, cx| cx.notify()))
            .on_mouse_down(MouseButton::Left, cx.listener(move |screen, _, _, cx| pressed(screen, cx)))
            .size_full()
            .relative()
            .text_color(white())
            .child(layout.child(lock.layout.clone()))
            .child(at(CLOCK).child(clock))
            .child(at(BELOW).child(inside))
    }
}
