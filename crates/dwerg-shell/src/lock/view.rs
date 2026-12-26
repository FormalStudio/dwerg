//! What a display shows of the lock: the time, and under it a hint or the prompt. Behind it is the wallpaper, which is the
//! compositor's.

use dwerg_ui::{
    fingerprint::Ink,
    gpui::{
        App, AppContext, Context, Entity, FocusHandle, FontFeatures, FontWeight, InteractiveElement, IntoElement,
        KeyDownEvent, MouseButton, ParentElement, Render, Role as Name, StatefulInteractiveElement, Styled, Window,
        div, prelude::FluentBuilder, px, white,
    },
    style::{Style, Type},
};
use nd_adwaita::{Glyph, glyph};
use nd_icons::Icon;

use super::{Lock, Stage};
use crate::{look::Look, words};

/// How far down the time and what is under it begin, as shares of the display.
const CLOCK: f32 = 0.14;
const BELOW: f32 = 0.52;
/// What the prompt takes with all of its notes. It begins higher where there is less room, so that it never moves for one.
const PROMPT: f32 = 210.;
/// What the time takes with its date, and what is kept free below it.
const TIME: f32 = 192.;

/// The lock on one display.
pub struct Screen {
    lock: Entity<Lock>,
    focus: FocusHandle,
}

impl Screen {
    pub fn new(lock: Entity<Lock>, window: &mut Window, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            cx.observe(&lock, |_, _, cx| cx.notify()).detach();
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            Self { lock, focus }
        })
    }

    fn picture_at_rest(lock: &Lock, style: &Style) -> impl IntoElement + use<> {
        let now = lock.picture.unwrap_or_else(dwerg_services::clock::now);
        let line = |size: f32, high: f32| {
            div().font_family(style.font()).text_size(style.em(size)).line_height(style.em(high))
        };
        div()
            .flex()
            .flex_col()
            .items_center()
            .child(
                line(96., 118.)
                    .font_weight(FontWeight::BOLD)
                    .font_features(FontFeatures(vec![("tnum".to_owned(), 1)].into()))
                    .child(lock.format.text(&now)),
            )
            .child(line(26.66, 33.).mt(style.em(29.)).child(lock.format.day(&now)))
    }

    /// Tells the other displays what this one hears of Caps Lock while it has the keyboard.
    fn share_caps(&self, window: &Window, cx: &mut Context<Self>) {
        let caps = window.capslock().on;
        if window.is_window_active() && self.lock.read(cx).caps != caps {
            let lock = self.lock.clone();
            cx.defer(move |cx| {
                lock.update(cx, |lock, cx| {
                    lock.caps = caps;
                    cx.notify();
                });
            });
        }
    }

    /// The sign of the reader and what there is to say of it, if there is one.
    fn reader(lock: &Lock, style: &Style) -> Option<impl IntoElement + use<>> {
        let words = lock.reading.reader.words(lock.kind?)?;
        let ink = style.shell.text;
        let sign = lock.sign.draw(Ink { rest: ink.opacity(0.78), full: ink }, false, style);
        let line = style.text(div(), Type::Body).text_center().max_w(style.em(500.)).child(words);
        let status = line.id("fingerprint").role(Name::Status);
        Some(div().flex().flex_col().items_center().gap(style.em(4.)).child(sign).child(status))
    }

    fn hint(style: &Style) -> impl IntoElement + use<> {
        let line = div().font_family(style.font()).text_size(style.em(14.66)).line_height(style.em(31.));
        line.font_weight(FontWeight::BOLD).child(words::LOCK_HINT)
    }

    fn prompt(lock: &Lock, style: &Style) -> impl IntoElement {
        let ink = style.shell.text;
        let faint = ink.opacity(0.7);
        let written = lock.secret.text();
        let dots = |count| "\u{25cf}".repeat(count);
        // Not the letters, and how many there are only as well as anybody can see that writes them.
        let shown = match lock.stage {
            Stage::Asks { echo: true } => written.to_owned(),
            // What was sent stays there until it is known to be wrong.
            Stage::Looks if written.is_empty() => dots(lock.sent),
            _ => dots(written.chars().count()),
        };
        let empty = shown.is_empty();
        let line = style.text(div(), Type::Body).flex().flex_1().min_w_0().overflow_hidden().whitespace_nowrap();
        // The end is what somebody who writes looks at.
        let line = if empty { line.text_color(faint).child(lock.question.clone()) } else { line.justify_end() };
        let caret = div().flex_none().w(px(1.)).h(style.em(19.)).bg(ink);
        let entry = style
            .entry()
            .id("password")
            .role(Name::PasswordInput)
            .aria_label(lock.question.clone())
            .when(lock.stage == Stage::Looks, |entry| entry.opacity(0.5))
            .child(style.entry_icon(glyph(
                Glyph::symbolic(Icon::Lock, "system-lock-screen-symbolic"),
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
                    .child(line.flex_initial().child(style.text(div(), Type::Body).flex_none().child(shown)))
                    .child(caret)
            });
        let password = lock.waits_for().map(words::lock_waits).or_else(|| lock.note.clone());
        let notes = [lock.caps.then(|| words::CAPS_LOCK.into()), password];
        let note = |text| style.text(div(), Type::Body).text_center().max_w(style.em(500.)).child(text);
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(style.em(12.))
            .child(style.text(div(), Type::Title).child(lock.user.clone()))
            .child(entry)
            // It begins below the entry and grows downwards, so that the entry never moves.
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .min_h(style.em(60.))
                    .children(Self::reader(lock, style))
                    .children(notes.into_iter().flatten().map(note)),
            )
    }
}

impl Render for Screen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).overview.on(window);
        self.share_caps(window, cx);
        let lock = self.lock.read(cx);
        let height = window.viewport_size().height;
        let at = |top| div().absolute().top(top).left_0().w_full().flex().justify_center();
        let below = (height * BELOW).min(height - style.em(PROMPT));
        let above = (height * CLOCK).min(below - style.em(TIME)).max(px(0.));
        let has_room = above + style.em(TIME) <= below;
        let clock = at(above).child(Self::picture_at_rest(lock, &style));
        if lock.picture.is_some() {
            return div().relative().size_full().text_color(white()).child(clock).into_any_element();
        }
        let layout = style.text(div(), Type::Title).absolute().top(style.em(7.)).right(style.em(16.));
        let inside = if lock.prompt {
            Self::prompt(lock, &style).into_any_element()
        } else if let Some(reader) = Self::reader(lock, &style) {
            reader.into_any_element()
        } else {
            Self::hint(&style).into_any_element()
        };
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
            // The way in goes before the time where there is no room for both.
            .children(has_room.then_some(clock))
            .child(at(below).child(inside))
            .into_any_element()
    }
}
