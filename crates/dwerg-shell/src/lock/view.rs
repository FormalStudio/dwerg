//! What a display shows of the lock: the time, and under it a hint or the prompt. Behind it is the wallpaper, which is the
//! compositor's.

use std::{cell::Cell, rc::Rc};

use dwerg_ui::{
    gpui::{
        App, AppContext, Bounds, Context, DisplayId, Entity, FocusHandle, FontFeatures, FontWeight, InteractiveElement,
        IntoElement, KeyDownEvent, MouseButton, ParentElement, Pixels, Render, Role as Name, Size,
        StatefulInteractiveElement, Styled, Window, canvas, div, point, prelude::FluentBuilder, px, relative, white,
    },
    style::{Style, Type},
};
use nd_adwaita::{Glyph, glyph};
use nd_icons::Icon;

use super::{Lock, Stage};
use crate::{
    look::Look,
    panel::place,
    parts::{self, Driver, Kind, Part, Stop, around, on_pixels},
    words,
};

/// How far down the time and what is under it begin, as shares of the display.
const CLOCK: f32 = 0.14;
const BELOW: f32 = 0.52;

/// The lock on one display.
pub struct Screen {
    lock: Entity<Lock>,
    display: DisplayId,
    focus: FocusHandle,
    /// The line of the time, and what the compositor was told of it.
    clock: Rc<Cell<Option<Bounds<Pixels>>>>,
    parts: Vec<Part>,
}

impl Screen {
    pub fn new(lock: Entity<Lock>, display: DisplayId, window: &mut Window, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            cx.observe(&lock, |_, _, cx| cx.notify()).detach();
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            Self { lock, display, focus, clock: Rc::default(), parts: Vec::new() }
        })
    }

    /// Has the compositor draw the time by itself, since it comes from the bar and goes there.
    fn cut(&mut self, size: Size<Pixels>, scale: f32, cx: &App) {
        let Some(surface) = self.lock.read(cx).screens.get(&self.display) else { return };
        let clock = self.clock.get().map(|line| on_pixels(line, scale));
        let part =
            |kind, rect: Bounds<Pixels>| Part::new(kind, Driver::Track, rect.size, vec![(0, Stop::picture(rect))]);
        let rest = around(Bounds { origin: point(px(0.), px(0.)), size }, clock);
        let rest = rest.into_iter().map(|rect| part(Kind::Picture, rect));
        let parts: Vec<_> = rest.chain(clock.map(|rect| part(Kind::Clock, rect))).collect();
        if parts != self.parts {
            parts::set(surface.role(), &parts);
            self.parts = parts;
        }
    }

    fn clock(&self, lock: &Lock, style: &Style) -> impl IntoElement + use<> {
        let now = dwerg_services::clock::now();
        let line = |size: f32, high: f32| {
            div().font_family(style.font()).text_size(style.em(size)).line_height(style.em(high))
        };
        div()
            .flex()
            .flex_col()
            .items_center()
            .child(
                // The letters are the bar's, since the one becomes the other: the compositor has these sizes as well.
                line(96., 118.)
                    .font_weight(FontWeight::BOLD)
                    .font_features(FontFeatures(vec![("tnum".to_owned(), 1)].into()))
                    .relative()
                    .child(lock.format.text(&now))
                    .child(place(&self.clock)),
            )
            .child(line(26.66, 33.).mt(style.em(29.)).child(lock.format.day(&now)))
    }

    fn hint(style: &Style) -> impl IntoElement + use<> {
        let line = div().font_family(style.font()).text_size(style.em(14.66)).line_height(style.em(31.));
        line.font_weight(FontWeight::BOLD).child(words::LOCK_HINT)
    }

    fn prompt(lock: &Lock, style: &Style, caps: bool) -> impl IntoElement {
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
            Self::hint(&style).into_any_element()
        };
        let at = |top| div().absolute().top(relative(top)).left_0().w_full().flex().justify_center();
        let clock = self.clock(lock, &style);
        let (screen, scale) = (cx.entity(), window.scale_factor());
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
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, (), _, cx| screen.update(cx, |screen, cx| screen.cut(bounds.size, scale, cx)),
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
    }
}
