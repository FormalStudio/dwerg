//! What a display shows of the lock: the time, and under it a hint or the prompt. Behind it is the wallpaper, which is the
//! compositor's.

use dwerg_services::clock::{ClockFormat, Moment};
use dwerg_ui::{
    fingerprint::Ink,
    gpui::{
        App, AppContext, ClickEvent, Context, Div, Entity, FocusHandle, FontFeatures, FontWeight, InteractiveElement,
        IntoElement, KeyDownEvent, MouseButton, ParentElement, Pixels, Render, Role as Name, SharedString, Stateful,
        StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, white,
    },
    style::{Style, Type},
};
use nd_adwaita::{Glyph, glyph};
use nd_icons::Icon;

use super::{Lock, Stage, Switch};
use crate::a11y::{Board, Key, board_height};
use crate::{look::Look, words};
use dwerg_ui::gpui::{DispatchPhase, TouchDragEvent, TouchPhase, canvas};

/// How far down the time and what is under it begin, as shares of the display.
const CLOCK: f32 = 0.14;
const BELOW: f32 = 0.52;
/// What the prompt takes with all of its notes. It begins higher where there is less room, so that it never moves for one.
const PROMPT: f32 = 210.;
const GAP: f32 = 12.;
const BUTTON: f32 = 44.;
/// What the time takes with its date, and what is kept free below it.
const TIME: f32 = 192.;

/// Where the time and what is under it begin. The way in goes before the time where there is no room for both. `face` is how
/// high the picture above the name is.
pub(crate) fn places(height: Pixels, face: f32, style: &Style) -> (Option<Pixels>, Pixels) {
    positions(height, face, style, PROMPT)
}

fn positions(height: Pixels, face: f32, style: &Style, prompt: f32) -> (Option<Pixels>, Pixels) {
    let below = (height * BELOW).min(height - style.em(prompt)).max(px(0.));
    let clock = (height * CLOCK).min(below - style.em(face) - style.em(TIME));
    ((clock >= px(0.)).then_some(clock), below)
}

/// The side of the picture above the name at the login screen.
pub(crate) fn portrait(window: &Window) -> f32 {
    let room = window.viewport_size();
    if room.height < px(860.) || room.width < px(520.) { 72. } else { 96. }
}

/// The lock on one display.
pub struct Screen {
    lock: Entity<Lock>,
    focus: FocusHandle,
    switch: FocusHandle,
    board: Option<Entity<Board>>,
    hidden: bool,
    source: usize,
}

impl Screen {
    pub(super) fn new(lock: Entity<Lock>, window: &mut Window, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            cx.observe(&lock, |_, _, cx| cx.notify()).detach();
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            let switch = cx.focus_handle();
            Self { lock, focus, switch, board: None, hidden: false, source: 0 }
        })
    }

    fn open_board(&mut self, cx: &mut Context<Self>) {
        if self.board.is_some() {
            return;
        }
        let keyboard = self.lock.read(cx).keyboard.clone();
        let count = keyboard.layouts.len();
        let board = cx.new(|_| Board::local(&keyboard, self.source, count > 1));
        cx.subscribe(&board, move |screen, _, key, cx| {
            match *key {
                Key::Hide => {
                    screen.hidden = true;
                    screen.board = None;
                }
                Key::Next if count > 1 => {
                    screen.source = (screen.source + 1) % count;
                    screen.board = None;
                    screen.open_board(cx);
                }
                key => screen.lock.update(cx, |lock, cx| lock.local_key(key, cx)),
            }
            cx.notify();
        })
        .detach();
        self.board = Some(board);
        cx.notify();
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
}

/// The time with its date.
pub(crate) fn clock(format: &ClockFormat, now: &Moment, style: &Style) -> impl IntoElement + use<> {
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
                .child(format.text(now)),
        )
        .child(line(26.66, 33.).mt(style.em(29.)).child(format.day(now)))
}

/// What says how to begin.
pub(crate) fn hint(style: &Style) -> impl IntoElement + use<> {
    let line = div().font_family(style.font()).text_size(style.em(14.66)).line_height(style.em(31.));
    line.font_weight(FontWeight::BOLD).child(words::LOCK_HINT)
}

/// The sign of the reader and what there is to say of it, if there is one.
fn reader(lock: &Lock, style: &Style, compact: bool) -> Option<impl IntoElement + use<>> {
    let words = lock.reading.reader.words(lock.kind?)?;
    let ink = style.shell.text;
    let sign = lock.sign.draw(Ink { rest: ink.opacity(0.78), full: ink }, false, style);
    let line = style.text(div(), Type::Body).text_center().max_w(style.em(500.)).child(words);
    let status = line.id("fingerprint").role(Name::Status);
    Some(div().flex().when(!compact, |row| row.flex_col()).items_center().gap(style.em(4.)).child(sign).child(status))
}

/// How well the entry is seen while an answer is looked at.
pub(crate) const BUSY: f32 = 0.5;

/// The line that is written in.
pub(crate) struct Entry {
    pub asks: Asked,
    /// What was asked before that and goes.
    pub before: Vec<Asked>,
    /// What is written, or a dot for each letter of a secret.
    pub shown: String,
    pub is_secret: bool,
    /// How well it is seen: less while it is looked at, and takes nothing.
    pub share: f32,
}

/// What an entry asks while nothing is written in it.
pub(crate) struct Asked {
    pub question: SharedString,
    pub icon: (Icon, &'static str),
    pub share: f32,
}

pub(crate) fn dots(count: usize) -> String {
    "\u{25cf}".repeat(count)
}

impl Entry {
    pub fn show(self, style: &Style) -> Stateful<Div> {
        let ink = style.shell.text;
        let faint = ink.opacity(0.7);
        let empty = self.shown.is_empty();
        let seen = |div: Div, share: f32| div.when(share < 1., |div| div.opacity(share));
        // One that stays the same does not flicker.
        let others = self.before.iter().filter(|it| it.icon != self.asks.icon);
        let mut icons: Vec<_> = others.map(|it| (it.icon, it.share, true)).collect();
        icons.push((self.asks.icon, if icons.is_empty() { 1. } else { self.asks.share }, false));
        let icons = icons.into_iter().map(|((icon, name), share, goes)| {
            let icon = glyph(Glyph::symbolic(icon, name), style.em(16.), faint, nd_adwaita::button::STROKE);
            seen(div(), share).when(goes, |icon| icon.absolute().inset_0()).child(icon)
        });
        let icons = div().relative().children(icons.collect::<Vec<_>>());
        let line = style.text(div(), Type::Body).flex().flex_1().min_w_0().overflow_hidden().whitespace_nowrap();
        // The end is what somebody who writes looks at.
        let line = if empty {
            {
                let before = self.before.iter();
                let before = before.map(|it| seen(div().absolute().inset_0(), it.share).child(it.question.clone()));
                let line = line.relative().text_color(faint).children(before.collect::<Vec<_>>());
                line.child(seen(div(), self.asks.share).child(self.asks.question.clone()))
            }
        } else {
            line.justify_end()
        };
        let caret = div().flex_none().w(px(1.)).h(style.em(19.)).bg(ink);
        style
            .entry()
            .id("password")
            .role(if self.is_secret { Name::PasswordInput } else { Name::TextInput })
            .aria_label(self.asks.question)
            .when(self.share < 1., |entry| entry.opacity(self.share))
            .child(style.entry_icon(icons))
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

/// What is to be known under the entry. It begins below it and grows downwards, so that the entry never moves.
pub(crate) fn notes<const N: usize>(notes: [Option<SharedString>; N], style: &Style) -> Div {
    let note = |text| style.text(div(), Type::Body).text_center().max_w(style.em(500.)).child(text);
    let notes: Vec<_> = notes.into_iter().flatten().map(note).collect();
    div().flex().flex_col().items_center().children(notes)
}

fn prompt(lock: &Lock, style: &Style, switch: Option<Stateful<Div>>, gap: Pixels) -> impl IntoElement + use<> {
    let written = lock.secret.text();
    // Not the letters, and how many there are only as well as anybody can see that writes them.
    let shown = match lock.stage {
        Stage::Asks { echo: true } => written.to_owned(),
        // What was sent stays there until it is known to be wrong.
        Stage::Looks if written.is_empty() => dots(lock.sent),
        _ => dots(written.chars().count()),
    };
    let entry = Entry {
        asks: Asked { question: lock.question.clone(), icon: (Icon::Lock, "system-lock-screen-symbolic"), share: 1. },
        before: Vec::new(),
        shown,
        is_secret: true,
        share: if lock.stage == Stage::Looks { BUSY } else { 1. },
    };
    let password = lock.waits_for().map(words::lock_waits).or_else(|| lock.note.clone());
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(gap)
        .child(style.text(div(), Type::Title).child(lock.user.clone()))
        .child(entry.show(style))
        .children(switch)
        .when(lock.switch == Switch::Failed, |column| {
            let message = style.text(div().id("switch-error"), Type::Body).role(Name::Alert);
            column.child(message.child("Couldn’t switch users. Try again."))
        })
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .children(reader(lock, style, gap < style.em(GAP)))
                .child(notes([lock.caps.then(|| words::CAPS_LOCK.into()), password], style)),
        )
}

impl Render for Screen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).overview.on(window);
        self.share_caps(window, cx);
        let lock = self.lock.read(cx);
        if (!lock.prompt || lock.switch == Switch::Hidden) && self.switch.is_focused(window) {
            window.focus(&self.focus, cx);
        }
        if !self.lock.read(cx).prompt {
            self.board = None;
            self.hidden = false;
        } else if self.lock.read(cx).on_screen && !self.hidden && window.is_window_active() {
            self.open_board(cx);
        }
        let screen = cx.weak_entity();
        // Opening the keyboard on touch-down would move the button out from under the finger.
        let button = std::rc::Rc::new(std::cell::Cell::new(None::<dwerg_ui::gpui::Bounds<Pixels>>));
        let target = button.clone();
        let touch = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                window.on_mouse_event(move |event: &TouchDragEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble
                        && event.phase == TouchPhase::Started
                        && !target.get().is_some_and(|bounds| bounds.contains(&event.position))
                    {
                        screen
                            .update(cx, |screen, cx| {
                                if screen.board.is_none() {
                                    screen.lock.update(cx, Lock::touched);
                                    screen.open_board(cx);
                                }
                            })
                            .ok();
                    }
                });
            },
        )
        .absolute()
        .size_full();
        let lock = self.lock.read(cx);
        if lock.logging_out {
            return style
                .text(div(), Type::Title)
                .size_full()
                .flex()
                .justify_center()
                .items_center()
                .text_color(white())
                .child(words::LOGGING_OUT)
                .into_any_element();
        }
        // The time is where the login screen has it, which comes next or was there before.
        let show_face = lock.prompt && lock.profile.is_some();
        let face = if lock.picture.is_some() || show_face { portrait(window) } else { 0. };
        let height = window.viewport_size().height;
        let room = if self.board.is_some() { height - board_height(height) } else { height };
        let show_switch = lock.prompt && lock.switch != Switch::Hidden;
        let needed = if show_switch { PROMPT + GAP + BUTTON } else { PROMPT };
        let (above, below) = positions(room, face, &style, needed);
        let at = |top| div().absolute().top(top).left_0().w_full().flex().justify_center();
        let now = lock.picture.unwrap_or_else(dwerg_services::clock::now);
        let clock = above.map(|above| at(above).child(clock(&lock.format, &now, &style)));
        if lock.picture.is_some() {
            return div().relative().size_full().text_color(white()).children(clock).into_any_element();
        }
        let layout = style.text(div(), Type::Title).child(lock.layout.clone());
        // The sign that the bar has for it while the session is not locked.
        let seen = lock.seen.then(|| {
            let icon = Glyph::symbolic(Icon::Share, "screen-shared-symbolic");
            let sign = style.bar_icons([icon], dwerg_ui::bar::in_use(white()));
            sign.id("seen").role(Name::Status).aria_label(words::LOCK_SEEN)
        });
        let corner = div().absolute().top(style.em(7.)).right(style.em(16.)).flex().items_center().gap(style.em(8.));
        let switch = show_switch.then(|| {
            let busy = lock.switch == Switch::Busy;
            let label = if busy { "Switching users…" } else { words::SWITCH_USER_ASKS };
            let radius = style.em(22.);
            let ring = self.switch.is_focused(window).then(|| style.shell.focus_ring(false, radius));
            let ink = dwerg_ui::gpui::black();
            style
                .text(div().id("switch-user"), Type::Title)
                .role(Name::Button)
                .aria_label(label)
                .track_focus(&self.switch)
                .relative()
                .flex()
                .items_center()
                .h(style.em(BUTTON))
                .px(style.em(18.))
                .rounded(radius)
                .bg(ink.opacity(0.32))
                .child(canvas(move |bounds, _, _| button.set(Some(bounds)), |_, _, _, _| {}).absolute().size_full())
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .when(!busy && lock.stage != Stage::Looks, |button| {
                    button
                        .hover(move |button| button.bg(ink.opacity(0.42)))
                        .active(move |button| button.bg(ink.opacity(0.52)))
                        .on_click(cx.listener(|screen, event, _, cx| {
                            // GPUI also clicks on release after the key-down listener has already switched.
                            if !matches!(event, ClickEvent::Keyboard(_)) {
                                screen.lock.update(cx, Lock::switch_user);
                            }
                        }))
                })
                .child(label)
                .children(ring)
        });
        let inside = if lock.prompt {
            let gap = if room < style.em(needed) { style.em(4.) } else { style.em(GAP) };
            prompt(lock, &style, switch, gap).into_any_element()
        } else if let Some(reader) = reader(lock, &style, false) {
            reader.into_any_element()
        } else {
            hint(&style).into_any_element()
        };
        let top = below + style.em(if lock.takes_fingers { 124. } else { 64. });
        let rows = (!lock.prompt)
            .then(|| crate::live::lock_rows(&lock.live, window.viewport_size().height - top, &style))
            .flatten();
        div()
            .id("lock")
            .role(Name::Group)
            .aria_label(words::LOCK)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|screen, event: &KeyDownEvent, window, cx| {
                let lock = screen.lock.read(cx);
                let focused = screen.switch.is_focused(window);
                if lock.prompt && lock.switch != Switch::Hidden {
                    match event.keystroke.key.as_str() {
                        "tab" => {
                            window.focus(if focused { &screen.focus } else { &screen.switch }, cx);
                            cx.notify();
                            return;
                        }
                        "enter" | "space" if focused => {
                            if !event.is_held {
                                screen.lock.update(cx, Lock::switch_user);
                            }
                            return;
                        }
                        _ => {}
                    }
                }
                if focused {
                    window.focus(&screen.focus, cx);
                }
                screen.lock.update(cx, |lock, cx| lock.key(event, cx));
            }))
            .on_modifiers_changed(cx.listener(|_, _, _, cx| cx.notify()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|screen, _, window, cx| {
                    window.focus(&screen.focus, cx);
                    screen.lock.update(cx, Lock::touched);
                }),
            )
            .size_full()
            .relative()
            .text_color(white())
            .child(corner.children(seen).child(layout))
            .children(clock)
            .children(
                lock.profile
                    .as_ref()
                    .filter(|_| show_face && below >= style.em(face + 12.))
                    .map(|profile| at(below - style.em(face + 12.)).child(profile.draw(style.em(face), white()))),
            )
            .child(at(below).child(inside))
            .children(rows.map(|rows| at(top).child(rows)))
            .child(touch)
            .children(self.board.clone())
            .into_any_element()
    }
}
