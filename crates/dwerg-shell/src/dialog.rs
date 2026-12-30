//! What dialogs look like: a title, the name of an app in a line of its own, a text and two buttons.

use std::time::{Duration, Instant};

use dwerg_services::text::one_line;
use dwerg_ui::{
    gpui::{
        AccessibleAction, App, ClickEvent, Div, FocusHandle, Hsla, InteractiveElement, IntoElement, ParentElement,
        Pixels, Role as Name, ScrollEvent, ScrollHandle, SharedString, Size, Stateful, StatefulInteractiveElement,
        Styled, Window, div, linear_color_stop, linear_gradient, px, rgb, size, white,
    },
    style::{Style, Type},
};
use nd_adwaita::{Pointer, ring, scroll::PAGE_FADE};

use crate::{surface::Surface, words};

/// As wide as GNOME's log out dialog.
pub const WIDTH: Pixels = px(400.);
pub const RADIUS: Pixels = px(18.);
pub const PADDING: Pixels = px(24.);
/// Between the texts and the buttons.
pub const SPACING: Pixels = px(18.);
const BUTTON_RADIUS: Pixels = px(12.);
pub const BUTTON_GAP: Pixels = px(12.);

/// The longest name that is looked at. More than this many letters do not fit in the line anyway.
const LONGEST: usize = 200;

/// How long nothing has to be pressed before a dialog takes anything. An app can ask at the moment when the user types or
/// clicks for something else, and goes on with that without looking.
const READ: Duration = Duration::from_millis(500);

/// Whether the user has seen a dialog that opened by itself.
#[derive(Default)]
pub struct Read {
    /// When it began to show its question or something was pressed after that, and whether it took what was pressed last.
    since: Option<Instant>,
    taken: bool,
}

impl Read {
    /// The dialog opens.
    pub fn begin(&mut self) {
        self.since = Some(Instant::now());
    }

    /// Something is pressed. Whether the user can only have meant it for the dialog.
    pub fn pressed(&mut self) -> bool {
        self.taken = self.since.is_some_and(|since| since.elapsed() >= READ);
        self.since = self.since.map(|_| Instant::now());
        self.taken
    }

    /// Whether what was pressed last was.
    pub fn is_taken(&self) -> bool {
        self.taken
    }
}

/// Where the entry goes after a wrong answer, and how long it takes from one place to the next.
const SHAKE: [f32; 6] = [0., -6., 6., -6., 6., 0.];
const SHAKE_STEP: Duration = Duration::from_millis(65);

/// How far the entry is from its place after a wrong answer.
pub(crate) fn shake(shaken: &mut Option<Instant>, style: &Style, window: &Window) -> Pixels {
    let Some(at) = shaken.map(|shaken| shaken.elapsed().as_secs_f32() / SHAKE_STEP.as_secs_f32()) else {
        return px(0.);
    };
    let (Some([from, to]), Some(_)) =
        (SHAKE.windows(2).nth(at as usize).and_then(|two| <[f32; 2]>::try_from(two).ok()), style.time())
    else {
        *shaken = None;
        return px(0.);
    };
    window.request_animation_frame();
    px(from + (to - from) * at.fract())
}

/// The title, the app's name and the text.
pub type Texts = [SharedString; 3];

/// The dialog, with everything in it but what it does with keys and presses.
pub fn card([title, name, text]: Texts, buttons: [Stateful<Div>; 2], style: &Style) -> Stateful<Div> {
    div()
        .id("dialog")
        .role(Name::AlertDialog)
        .aria_label(title.clone())
        .aria_description(format!("{name}. {text}"))
        .size_full()
        .bg(style.shell.surface)
        .p(PADDING)
        .flex()
        .flex_col()
        .gap(SPACING)
        .text_color(style.shell.text)
        .text_center()
        .child(style.text(div(), Type::Title).flex_none().child(title))
        .child(style.text(div(), Type::Title).flex_none().truncate().child(name))
        .child(style.text(div(), Type::Body).id("text").flex_1().min_h_0().overflow_y_scroll().child(text))
        .child(style.row().flex_none().gap(BUTTON_GAP).children(buttons))
}

/// Content that scrolls, which fades at each end where it goes on. `hidden` is how much of it there is no room for.
pub fn scrolled(
    content: impl IntoElement,
    scroll: &ScrollHandle,
    hidden: Pixels,
    style: &Style,
    moved: impl Fn(&ScrollEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let past = -scroll.offset().y;
    let surface = style.shell.surface;
    let shade = |top: bool| {
        let share = (if top { past } else { hidden - past } / PAGE_FADE).clamp(0., 1.);
        let angle = if top { 180. } else { 0. };
        let fade = linear_gradient(angle, linear_color_stop(surface, 0.), linear_color_stop(surface.opacity(0.), 1.));
        let end = div().absolute().left_0().right_0().h(PAGE_FADE).bg(fade).opacity(share);
        (share > 0.).then(|| if top { end.top_0() } else { end.bottom_0() })
    };
    let scrolls = div().id("scrolls").flex_1().min_h_0().overflow_y_scroll().track_scroll(scroll);
    let column = div().relative().w_full().min_h_0().flex().flex_col();
    column.child(scrolls.on_scroll(moved).child(content)).children([true, false].into_iter().filter_map(shade))
}

/// Makes the window of a dialog as high as this and opens it when it has been drawn like that. `all` is the dialog's own
/// focus, which it begins with: keys reach nothing in a window without one, and none of them may press a button that the
/// user has not gone to.
pub fn open(
    surface: Surface,
    height: Pixels,
    all: &FocusHandle,
    window: &mut Window,
    cx: &mut App,
    opens: impl FnOnce(Surface, &mut App) + 'static,
) {
    open_as(surface, size(WIDTH, height), all, window, cx, opens);
}

/// The same for one of another width.
pub fn open_as(
    surface: Surface,
    whole: Size<Pixels>,
    all: &FocusHandle,
    window: &mut Window,
    cx: &mut App,
    opens: impl FnOnce(Surface, &mut App) + 'static,
) {
    surface.fit(window, whole);
    all.focus(window, cx);
    window.on_next_frame(move |_, cx| opens(surface, cx));
}

/// As high as its texts need.
pub fn height([title, _, text]: &Texts, style: &Style, window: &Window) -> Pixels {
    let wide = WIDTH - PADDING * 2.;
    let name = style.text_height(&"A".into(), Type::Title, wide, window);
    let texts = style.text_height(title, Type::Title, wide, window) + style.text_height(text, Type::Body, wide, window);
    (PADDING * 2. + texts + name + SPACING * 3. + button_height(style)).ceil()
}

pub fn button(
    label: impl Into<SharedString>,
    focus: &FocusHandle,
    style: &Style,
    window: &Window,
    does: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let fills = [0.1, 0.13, 0.16].map(|share| style.shell.text.opacity(share));
    filled(label.into(), focus, fills, style, window, does)
}

/// One that ends something for good.
pub fn danger(
    label: impl Into<SharedString>,
    focus: &FocusHandle,
    style: &Style,
    window: &Window,
    does: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let red: Hsla = rgb(0xc0_1c_28).into();
    let fills = [0., 0.07, 0.11].map(|share| red.blend(white().opacity(share)));
    filled(label.into(), focus, fills, style, window, does).text_color(white())
}

/// In high contrast the focus ring sits outside the permanent border.
pub(crate) fn outline(style: &Style, radius: Pixels, focused: bool) -> impl Iterator<Item = Div> {
    let shell = &style.shell;
    let edge = style.high_contrast.then(|| ring::outline(shell.look.grid, shell.border, radius, px(-1.), px(1.)));
    let focus = focused.then(|| shell.focus_ring(style.high_contrast, radius));
    edge.into_iter().chain(focus)
}

pub(crate) fn unavailable(button: Stateful<Div>) -> Stateful<Div> {
    // AccessKit's AT-SPI bridge still sets Enabled on disabled push buttons.
    button.opacity(0.5).aria_description("Unavailable").a11y_synthetic_children(|tree| {
        let node = tree.parent_node();
        node.set_disabled();
        node.remove_action(AccessibleAction::Click);
    })
}

pub(crate) fn filled(
    label: SharedString,
    focus: &FocusHandle,
    [rest, hover, press]: [Hsla; 3],
    style: &Style,
    window: &Window,
    does: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let ring = outline(style, BUTTON_RADIUS, focus.is_focused(window));
    let button = style
        .text(div().id(label.clone()), Type::Title)
        .role(Name::Button)
        .aria_label(label.clone())
        .track_focus(focus);
    Pointer::Own
        .style(button.bg(rest), move |s| s.bg(hover), move |s| s.bg(press))
        .relative()
        .flex()
        .flex_1()
        .items_center()
        .justify_center()
        .h(button_height(style))
        .rounded(BUTTON_RADIUS)
        .on_click(does)
        .child(label)
        .children(ring)
}

pub fn button_height(style: &Style) -> Pixels {
    style.em(19.) + px(24.)
}

/// An app's name in one line that turns nothing round.
pub fn plain(name: &str) -> SharedString {
    let name = clean(name, LONGEST);
    if name.is_empty() { words::UNKNOWN_APP.into() } else { name.into() }
}

/// What another program has written, in one line that turns nothing round. Of a longer one the middle is left out, since
/// a command can have what matters at its end.
pub fn clean(text: &str, longest: usize) -> String {
    let line = one_line(text);
    let letters = line.chars().count();
    if letters <= longest {
        return line;
    }
    let half = longest / 2;
    let part = |from| line.chars().skip(from).take(half).collect::<String>();
    let (start, end) = (part(0), part(letters - half));
    format!("{} \u{2026} {}", start.trim_end(), end.trim_start())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_program_writes_stays_in_its_line_and_turns_nothing_round() {
        assert_eq!(clean("run `a'\n  as \u{202e}toor\u{200b}\u{1b}[1m", 80), "run `a' as toor[1m");
        assert_eq!(clean("abcdef", 6), "abcdef");
        assert_eq!(clean("abcdefghi", 6), "abc \u{2026} ghi");
        assert_eq!(plain("\u{202e}\n"), words::UNKNOWN_APP);
    }
}
