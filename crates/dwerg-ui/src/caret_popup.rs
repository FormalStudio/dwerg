//! The popup at the caret, which types into the app that has the focus: its frame, the row that shows what is typed, and
//! a list that comes to rest on whole lines.

use nd_adwaita::{
    Glyph,
    button::STROKE,
    glyph,
    shell::{MENU_RADIUS, ROW_RADIUS},
};
use nd_gesture::{DECELERATION_RATE, SpringMotion, VelocityTracker, project};
use nd_gpui::gpui::{
    AnyElement, App, Bounds, Div, Element, ElementId, FontWeight, GlobalElementId, Hsla, InspectorElementId,
    IntoElement, LayoutId, ParentElement, Pixels, Point, SharedString, Size, Styled, Window, div, px,
};

use crate::{
    spring::{MOVE, SETTLE},
    style::{Style, Type},
};

/// Between its line and what is in it.
pub const PADDING: Pixels = px(8.);
/// Of its corners.
pub const RADIUS: Pixels = MENU_RADIUS;

impl Style {
    /// The popup's surface at this size. What is in it is placed from inside the line round it.
    pub fn caret_popup(&self, size: Size<Pixels>) -> Div {
        let shell = &self.shell;
        self.text(div(), Type::Body)
            .relative()
            .w(size.width)
            .h(size.height)
            .rounded(shell.look.grid.snap(RADIUS))
            .border(shell.look.grid.hair())
            .border_color(shell.border)
            .bg(shell.surface)
            .text_color(shell.text)
    }

    /// The row with what is typed, which there is no field for: the popup has the keys whatever is done in it. The caret does
    /// not blink, since the app's does. `name` is what is selected, and `end` comes after it.
    pub fn typed_row(&self, typed: &str, hint: &'static str, name: SharedString, end: impl IntoElement) -> Div {
        let shell = &self.shell;
        let icon = glyph(Glyph::Search, self.em(16.), shell.text, STROKE);
        let caret = div().flex_none().w(px(1.)).h(self.em(18.)).bg(shell.text);
        let line = |text: SharedString| div().flex_none().whitespace_nowrap().child(text);
        let text = self.row().flex_shrink(1.).min_w_0().overflow_hidden();
        // The end of a text that is longer than the row is where the caret is.
        let text = if typed.is_empty() {
            text.child(caret).child(line(hint.into()).text_color(shell.text_second))
        } else {
            self.at_end(text).child(line(typed.to_owned().into())).child(caret)
        };
        let name =
            self.text(div(), Type::Caption).flex_1().min_w_0().truncate().text_color(shell.text_second).child(name);
        let row = self.row().h(self.em(36.)).rounded(ROW_RADIUS).bg(shell.control[0]).gap(px(9.));
        let (row, name) = if self.is_rtl() {
            (row.pr(px(11.)).pl(px(4.)), name)
        } else {
            (row.pl(px(11.)).pr(px(4.)), name.text_right())
        };
        row.child(div().flex_none().child(icon)).child(text).child(name).child(end)
    }

    /// A heading in the list, at the bottom of its line.
    pub fn caret_heading(&self, text: SharedString) -> Div {
        let heading = self.text(div(), Type::Caption).font_weight(FontWeight::BOLD).text_color(self.shell.text_second);
        let heading = heading.size_full().flex().items_end().px(px(6.)).pb(px(5.)).child(text);
        if self.is_rtl() { heading.flex_row_reverse() } else { heading }
    }

    /// What is under the selected thing in the list. It is there always, since the popup always has the keys.
    pub fn caret_selection(&self) -> Div {
        let ring = self.shell.focus_ring(false, ROW_RADIUS);
        div().absolute().size_full().rounded(ROW_RADIUS).bg(self.shell.control[0]).child(ring)
    }

    /// The colours of a small button in the popup: what is under it and its icon.
    pub fn caret_button(&self, on: bool) -> (Option<Hsla>, Hsla) {
        if on { (Some(self.shell.accent[0]), self.shell.on_accent) } else { (None, self.shell.text) }
    }
}

/// A line is as high as this to the springs, whose thresholds are in pixels.
const LINE: f64 = 40.;

#[derive(Clone, Copy, Debug)]
enum Way {
    Rest(f64),
    Spring(SpringMotion),
    /// Slows down by itself until it is there.
    Runs {
        from: f64,
        to: f64,
        start: f64,
    },
}

/// Where a list is, in lines from its top. Times are those of [`Style::time`]: without one it is at its end at once.
#[derive(Debug)]
pub struct Lines {
    way: Way,
    fingers: VelocityTracker,
    /// The part of a line that a wheel has turned and nothing has moved for yet.
    turned: f64,
}

impl Default for Lines {
    fn default() -> Self {
        Self { way: Way::Rest(0.), fingers: VelocityTracker::default(), turned: 0. }
    }
}

impl Lines {
    /// Where it is, and how fast it goes.
    fn sample(&self, now: f64) -> (f64, f64) {
        match self.way {
            Way::Rest(at) => (at, 0.),
            Way::Spring(motion) => motion.sample(now),
            Way::Runs { from, to, start } => {
                let left = (from - to) * DECELERATION_RATE.powf((now - start).max(0.) * 1000.);
                (to + left, left * DECELERATION_RATE.ln() * 1000.)
            }
        }
    }

    /// The line at the top, with how much of it is out of sight.
    pub fn at(&self, now: Option<f64>) -> f64 {
        match now {
            Some(now) if self.moves(now) => self.sample(now).0 / LINE,
            _ => self.target(),
        }
    }

    /// Where it comes to rest.
    pub fn target(&self) -> f64 {
        let target = match self.way {
            Way::Rest(at) => at,
            Way::Spring(motion) => motion.target(),
            Way::Runs { to, .. } => to,
        };
        target / LINE
    }

    /// Whether it is on its way.
    pub fn moves(&self, now: f64) -> bool {
        match self.way {
            Way::Rest(_) => false,
            Way::Spring(motion) => !motion.settled(now),
            Way::Runs { to, .. } => (self.sample(now).0 - to).abs() >= 0.5,
        }
    }

    /// Has this line at the top at once.
    pub fn jump(&mut self, line: usize) {
        *self = Self { way: Way::Rest(line as f64 * LINE), ..Self::default() };
    }

    /// Goes to a line, from wherever it is and however fast it goes.
    pub fn go(&mut self, line: usize, now: Option<f64>) {
        let Some(now) = now else { return self.jump(line) };
        let (at, speed) = self.sample(now);
        self.way = Way::Spring(MOVE.start(at, line as f64 * LINE, speed, now));
    }

    /// A wheel was turned by as many lines. There are `most` above the last ones.
    pub fn turn(&mut self, lines: f64, most: usize, now: Option<f64>) {
        self.turned += lines;
        let whole = self.turned.trunc();
        self.turned -= whole;
        if whole != 0. {
            let line = (self.target().round() + whole).clamp(0., most as f64);
            let turned = self.turned;
            self.go(line as usize, now);
            self.turned = turned;
        }
    }

    /// Fingers on a touchpad moved it by as many lines.
    pub fn follow(&mut self, lines: f64, most: usize, now: Option<f64>) {
        let at = (self.at(now) + lines).clamp(0., most as f64) * LINE;
        if !matches!(self.way, Way::Rest(_)) {
            self.fingers.reset();
        }
        self.way = Way::Rest(at);
        if let Some(now) = now {
            self.fingers.add(now, at as f32);
        }
    }

    /// The fingers are gone: it runs out as anything that is scrolled, and to a whole line.
    pub fn let_go(&mut self, most: usize, now: Option<f64>) {
        let at = self.target() * LINE;
        let speed = now.map_or(0., |now| self.fingers.velocity(now));
        self.fingers.reset();
        let end = at + f64::from(project(speed));
        let to = (end / LINE).round().clamp(0., most as f64) * LINE;
        self.way = match now {
            None => Way::Rest(to),
            Some(now) if (to - at).abs() > LINE => Way::Runs { from: at, to, start: now },
            Some(now) => Way::Spring(SETTLE.start(at, to, 0., now)),
        };
    }
}

/// Draws an element at this scale, about a point that is as far in its place as `about` says, from 0 to 1.
pub fn scaled(by: f32, about: Point<f32>, element: impl IntoElement) -> Scaled {
    Scaled { by, about, inner: element.into_any_element() }
}

/// See [`scaled`].
pub struct Scaled {
    by: f32,
    about: Point<f32>,
    inner: AnyElement,
}

impl Scaled {
    fn origin(&self, bounds: Bounds<Pixels>) -> Point<Pixels> {
        let Bounds { origin, size } = bounds;
        nd_gpui::gpui::point(origin.x + size.width * self.about.x, origin.y + size.height * self.about.y)
    }
}

impl IntoElement for Scaled {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for Scaled {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.inner.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let origin = self.origin(bounds);
        window.with_element_scale(self.by, origin, |window| self.inner.prepaint(window, cx));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let origin = self.origin(bounds);
        window.with_element_scale(self.by, origin, |window| self.inner.paint(window, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where it is at each of the next milliseconds.
    fn path(lines: &Lines, from: f64) -> Vec<f64> {
        (0..3000).map(|ms| lines.at(Some(from + f64::from(ms) / 1000.))).collect()
    }

    #[test]
    fn a_jump_can_be_turned_round_on_its_way() {
        let mut lines = Lines::default();
        lines.go(100, Some(0.));
        let (before, there) = (lines.at(Some(0.049)), lines.at(Some(0.05)));
        assert!(there > 10. && there < 90.);
        lines.go(0, Some(0.05));
        let next = lines.at(Some(0.051));
        assert!(next > there && next - there < (there - before) * 1.1, "it goes on for a moment");
        assert_eq!(path(&lines, 0.05).last(), Some(&0.));
    }

    #[test]
    fn a_wheel_goes_by_whole_lines_and_adds_up() {
        let mut lines = Lines::default();
        lines.turn(3., 20, Some(0.));
        lines.turn(3., 20, Some(0.01));
        assert_eq!(lines.target(), 6.);
        for _ in 0..4 {
            lines.turn(0.25, 20, Some(0.02));
        }
        assert_eq!(lines.target(), 7.);
        lines.turn(-30., 20, Some(0.03));
        assert_eq!(lines.target(), 0.);
        lines.turn(90., 20, None);
        assert_eq!(lines.at(None), 20.);
    }

    /// Fingers that move as many lines a second for 100 ms.
    fn swiped(speed: f64) -> Lines {
        let mut lines = Lines::default();
        (0..=10).for_each(|i| lines.follow(speed / 100., 200, Some(f64::from(i) / 100.)));
        lines
    }

    #[test]
    fn a_swipe_runs_out_to_a_whole_line_without_a_step_in_its_speed() {
        let mut lines = swiped(60.);
        let at = lines.at(Some(0.1));
        assert!((at - 6.6).abs() < 1e-6);
        lines.let_go(200, Some(0.1));
        let path = path(&lines, 0.1);
        assert!(path.is_sorted() && (path[0] - at).abs() < 1e-6);
        // A line more or less at the end is a few in a hundred of the speed.
        assert!(((path[1] - path[0]) * 1000. / 60. - 1.).abs() < 0.05, "{}", (path[1] - path[0]) * 1000.);
        assert_eq!(path.last().unwrap().fract(), 0.);
    }

    #[test]
    fn slow_fingers_leave_the_nearest_line() {
        let mut lines = Lines::default();
        lines.follow(2.4, 200, Some(0.));
        lines.let_go(200, Some(1.));
        assert!(path(&lines, 1.).is_sorted_by(|a, b| a >= b));
        assert_eq!(lines.target(), 2.);
        lines.follow(-9., 200, Some(3.));
        assert_eq!(lines.at(Some(3.)), 0., "nothing is over the first line");
    }

    #[test]
    fn with_reduced_motion_it_is_there() {
        let mut lines = Lines::default();
        lines.go(9, None);
        assert_eq!(lines.at(None), 9.);
        lines.follow(0.7, 200, None);
        assert_eq!(lines.at(None), 9.7);
        lines.let_go(200, None);
        assert_eq!(lines.at(None), 10.);
    }
}
