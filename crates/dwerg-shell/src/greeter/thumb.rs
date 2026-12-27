//! What says how much there is beside something that scrolls, and moves it.

use dwerg_ui::gpui::{
    Context, Div, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, Stateful, Styled, Window, black, canvas, div, px, white,
};

use super::{Who, view::Screen};

const WIDE: Pixels = px(4.);
/// Between the text or the rows and the thumb.
const BESIDE: Pixels = px(5.);
/// What is kept free at both ends of the track.
const INSET: Pixels = px(4.);
const LEAST: Pixels = px(24.);
/// How wide it is for a pointer.
const TARGET: Pixels = px(24.);

/// The thumb while a pointer holds it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grab {
    /// Where the pointer was.
    from: Pixels,
    /// How far it had gone then, of all that it can.
    at: f32,
    /// How far that is.
    way: Pixels,
}

impl Grab {
    /// How far the thumb has gone with the pointer here.
    fn to(self, pointer: Pixels) -> f32 {
        if self.way <= px(0.) { self.at } else { (self.at + (pointer - self.from) / self.way).clamp(0., 1.) }
    }
}

/// How long the thumb is and how far it can go, beside something this high of which this share is shown.
fn measures(high: Pixels, share: f32) -> (Pixels, Pixels) {
    let track = (high - INSET * 2.).max(px(0.));
    let thumb = (track * share).max(LEAST).min(track);
    (thumb, track - thumb)
}

impl Screen {
    /// Goes beside what it is for, which is this high and shows this share of what there is. `at` is how far it has scrolled.
    pub(super) fn thumb(high: Pixels, share: f32, at: f32, is_rtl: bool, cx: &mut Context<Self>) -> Div {
        let (thumb, way) = measures(high, share);
        let bar = |color| div().w(WIDE).rounded(WIDE / 2.).bg(color);
        let side = (TARGET - WIDE) / 2.;
        let held: Stateful<Div> = div().id("thumb").absolute().left_0().w_full().h(thumb).top(INSET + way * at);
        let held = held.child(bar(white().opacity(0.6)).absolute().left(side).h_full()).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |screen, event: &MouseDownEvent, _, _| {
                screen.grab = Some(Grab { from: event.position.y, at, way });
            }),
        );
        let gutter = div().absolute().top_0().h(high).w(TARGET).block_mouse_except_scroll();
        let gutter = if is_rtl { gutter.left(-BESIDE - WIDE - side) } else { gutter.right(-BESIDE - WIDE - side) };
        gutter
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(bar(black().opacity(0.13)).absolute().left(side).top(INSET).h(high - INSET * 2.))
            .child(held)
            .child(Self::hand(cx))
    }

    /// Hears of the pointer wherever it is while it holds the thumb, also over what covers all else.
    fn hand(cx: &Context<Self>) -> impl IntoElement + use<> {
        let screen = cx.entity();
        canvas(
            |_, _, _| (),
            move |_, (), window, _| {
                let dragged = screen.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, _, window, cx| {
                    dragged.update(cx, |screen, cx| screen.drag(event, window, cx));
                });
                window.on_mouse_event(move |_: &MouseUpEvent, _, _, cx| {
                    screen.update(cx, |screen, _| screen.grab = None)
                });
            },
        )
        .absolute()
        .size_0()
    }

    /// The pointer went on.
    fn drag(&mut self, event: &MouseMoveEvent, window: &Window, cx: &mut Context<Self>) {
        let Some(grab) = self.grab else { return };
        if event.pressed_button != Some(MouseButton::Left) {
            self.grab = None;
            return;
        }
        let to = grab.to(event.position.y);
        if self.greeter.read(cx).reads.is_some() {
            return self.reads_from(to, cx);
        }
        let rows = self.room(window, cx).rows;
        self.greeter.update(cx, |greeter, cx| {
            let Who::Choosing(list) = &greeter.who else { return };
            let first = (greeter.people.len().saturating_sub(rows) as f32 * to).round() as isize;
            let by = first - list.first as isize;
            if by != 0 {
                greeter.scroll(by, rows, cx);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thumb_goes_as_far_as_its_track() {
        assert_eq!(measures(px(208.), 0.5), (px(100.), px(100.)));
        assert_eq!(measures(px(208.), 0.01), (px(24.), px(176.)));
        assert_eq!(measures(px(20.), 0.5), (px(12.), px(0.)), "no room for one");
        let grab = Grab { from: px(300.), at: 0.25, way: px(100.) };
        assert_eq!([300., 350., 500., 0.].map(|y| grab.to(px(y))), [0.25, 0.75, 1., 0.]);
        assert_eq!(Grab { way: px(0.), ..grab }.to(px(400.)), 0.25);
    }
}
