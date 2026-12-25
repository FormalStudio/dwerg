//! What a display shows of the lock. GNOME's has the same things at the same places, without the motion between them.

use dwerg_ui::{
    gpui::{
        App, AppContext, Context, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent,
        MouseButton, ParentElement, Render, Role as Name, StatefulInteractiveElement, Styled, Window, black, div,
        prelude::FluentBuilder, px, white,
    },
    style::{Style, Type},
};
use nd_adwaita::{Glyph, glyph};
use nd_icons::Icon;

use super::{Lock, Stage};
use crate::{look::Look, words};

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

    fn clock(lock: &Lock, style: &Style) -> impl IntoElement {
        let now = dwerg_services::clock::now();
        let line = |size: f32, high: f32| {
            div().font_family(style.font()).text_size(style.em(size)).line_height(style.em(high))
        };
        div()
            .flex()
            .flex_col()
            .items_center()
            .child(line(96., 118.).font_weight(FontWeight::EXTRA_BOLD).child(lock.format.text(&now)))
            .child(line(26.66, 33.).mt(style.em(29.)).child(lock.format.day(&now)))
            .child(line(14.66, 31.).mt(style.em(58.)).font_weight(FontWeight::BOLD).child(words::LOCK_HINT))
    }

    fn prompt(lock: &Lock, style: &Style, caps: bool) -> impl IntoElement {
        let ink = style.shell.text;
        let faint = ink.opacity(0.7);
        let written = lock.secret.text();
        // Not the letters, and how many there are only as well as anybody can see that writes them.
        let shown = match lock.stage {
            Stage::Asks { echo: true } => written.to_owned(),
            _ => "\u{25cf}".repeat(written.chars().count()),
        };
        let empty = written.is_empty();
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
        let password = lock.waits_for().map(words::lock_waits).or_else(|| lock.notes.password.clone());
        let notes = [caps.then(|| words::CAPS_LOCK.into()), password, lock.notes.finger.clone()];
        let note = |text| style.text(div(), Type::Body).text_center().max_w(style.em(500.)).child(text);
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(style.em(12.))
            .child(style.text(div(), Type::Title).child(lock.user.clone()))
            .child(entry)
            // Its place is kept, so that nothing moves when there is something to say.
            .child(
                div().flex().flex_col().items_center().h(style.em(60.)).children(notes.into_iter().flatten().map(note)),
            )
    }
}

impl Render for Screen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).overview.on(window);
        let lock = self.lock.read(cx);
        let layout = style.text(div(), Type::Title).absolute().top(style.em(7.)).right(style.em(16.));
        let inside = if lock.prompt {
            Self::prompt(lock, &style, window.capslock().on).into_any_element()
        } else {
            Self::clock(lock, &style).into_any_element()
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
            .flex()
            .items_center()
            .justify_center()
            .bg(black())
            .text_color(white())
            .child(layout.child(lock.layout.clone()))
            .child(inside)
    }
}
