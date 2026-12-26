//! What a display shows of the login screen: the time everywhere, and the prompt on one of them.

use dwerg_ui::{
    gpui::{
        App, AppContext, Context, DisplayId, Entity, FocusHandle, FontWeight, Hsla, InteractiveElement, IntoElement,
        KeyDownEvent, MouseButton, ParentElement, Render, Role as Name, StatefulInteractiveElement, Styled, Window,
        div, prelude::FluentBuilder, px, relative, rgb, white,
    },
    style::{Style, Type},
};
use nd_adwaita::{Glyph, glyph};
use nd_icons::Icon;

use super::{Greeter, Person, Stage, Who};
use crate::{
    lock::view::{Entry, clock, dots, hint, notes, places},
    look::Look,
    words,
};

/// Behind the initials of somebody without a picture, by their number.
const SWATCHES: [u32; 4] = [0x613583, 0x1a5f9e, 0x814112, 0x24604e];
const NOBODY: u32 = 0x414148;

/// The login screen on one display.
pub struct Screen {
    greeter: Entity<Greeter>,
    display: DisplayId,
    focus: FocusHandle,
}

impl Screen {
    pub fn new(greeter: Entity<Greeter>, display: DisplayId, window: &mut Window, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            cx.observe(&greeter, |_, _, cx| cx.notify()).detach();
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            cx.observe_window_activation(window, |screen: &mut Self, window, cx| {
                if window.is_window_active() {
                    let display = screen.display;
                    screen.greeter.update(cx, |greeter, cx| greeter.has_keyboard(display, cx));
                }
            })
            .detach();
            Self { greeter, display, focus }
        })
    }
}

/// The initials of somebody, or a sign for whoever is not known.
fn portrait(person: Option<&Person>, size: f32, style: &Style) -> impl IntoElement + use<> {
    let fill: Hsla = rgb(person.map_or(NOBODY, |person| SWATCHES[person.id as usize % SWATCHES.len()])).into();
    let face = div().flex_none().size(px(size)).rounded_full().bg(fill).flex().items_center().justify_center();
    let face = face.text_color(white());
    match person {
        Some(person) => face.child(
            div()
                .font_family(style.font())
                .font_weight(FontWeight::BOLD)
                .text_size(px(size * 0.375))
                .line_height(px(size * 0.5))
                .child(person.initials()),
        ),
        None => face.child(glyph(
            Glyph::symbolic(Icon::User, "avatar-default-symbolic"),
            px(size / 2.),
            white(),
            nd_adwaita::button::STROKE,
        )),
    }
}

fn prompt(greeter: &Greeter, style: &Style, caps: bool, size: f32) -> impl IntoElement + use<> {
    let written = greeter.secret.text();
    let names = greeter.who == Who::Unlisted;
    let is_secret = !names && greeter.stage != Stage::Asks { echo: true };
    let is_busy = matches!(greeter.stage, Stage::Looks | Stage::Opens);
    let shown = match greeter.stage {
        _ if !is_secret => written.to_owned(),
        // What was sent stays there until it is known to be wrong.
        Stage::Looks | Stage::Opens if written.is_empty() => dots(greeter.sent),
        _ => dots(written.chars().count()),
    };
    let icon =
        if names { (Icon::User, "avatar-default-symbolic") } else { (Icon::Lock, "system-lock-screen-symbolic") };
    let entry = Entry { question: greeter.question.clone(), shown, is_secret, is_busy, icon };
    let person = if let Who::Listed(person) = &greeter.who { Some(person) } else { None };
    let title = div().relative().child(style.text(div(), Type::Title).child(greeter.title()));
    // It hangs from the name, which stays where the lock has it.
    let face = div().absolute().bottom(relative(1.)).left_0().w_full().pb(style.em(12.)).flex().justify_center();
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(style.em(12.))
        .child(title.child(face.child(portrait(person, size, style))))
        .child(entry.show(style))
        .child(notes([(caps && is_secret).then(|| words::CAPS_LOCK.into()), greeter.note.clone()], style))
}

impl Render for Screen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).overview.on(window);
        let display = self.display;
        let greeter = self.greeter.read(cx);
        let room = window.viewport_size();
        let small = room.height < px(860.) || room.width < px(520.);
        let owns = greeter.owner == Some(display);
        let size = if small { 72. } else { 96. };
        let prompts = owns && greeter.prompt;
        let (above, below) = places(room.height, size, prompts, &style);
        let now = dwerg_services::clock::now();
        let inside = match greeter.prompt {
            true if owns => Some(prompt(greeter, &style, window.capslock().on, size).into_any_element()),
            // The last frame is the time alone, which the session begins with.
            false if owns && greeter.over.is_none() => Some(hint(&style).into_any_element()),
            _ => None,
        };
        let layout = style.text(div(), Type::Title).absolute().top(style.em(7.)).right(style.em(16.));
        let at = |top| div().absolute().top(top).left_0().w_full().flex().justify_center();
        div()
            .id("login")
            .role(Name::Group)
            .aria_label(words::LOGIN)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(move |screen, event: &KeyDownEvent, _, cx| {
                screen.greeter.update(cx, |greeter, cx| greeter.key(event, display, cx));
            }))
            .on_modifiers_changed(cx.listener(|_, _, _, cx| cx.notify()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |screen, _, _, cx| {
                    screen.greeter.update(cx, |greeter, cx| greeter.touched(display, cx));
                }),
            )
            .size_full()
            .relative()
            .text_color(white())
            .when(greeter.over.is_none(), |all| all.child(layout.child(greeter.layout.clone())))
            .children(above.map(|above| at(above).child(clock(&greeter.format, &now, &style))))
            .children(inside.map(|inside| at(below).child(inside)))
    }
}
