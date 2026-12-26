//! Where each role goes on its output.

use dwerg_layout::{Point, Rect, Size};
use dwerg_protocol::server::dwerg_shell_v1::Role;
use dwerg_scene::{Color, Shadow};
use dwerg_settings::Position;

use crate::desktop::Layer;

/// What a popup or an item of the bar belongs to, in its output's coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Spot {
    /// A button of the bar.
    Under(Rect),
    /// The caret of the focused app.
    Caret { caret: Rect, above: bool },
    /// The pointer.
    At(Point),
    /// The middle of this.
    Middle(Rect),
    /// An edge or a corner of the output, over what is reserved below.
    Edge { at: Position, below: f64 },
}

/// Between a banner and the bar, and what it leaves free at the other edges.
const BANNER: (f64, f64) = (4., 12.);

impl Spot {
    /// Beside a caret: under it, or above it when there is no room for this height.
    pub fn beside(caret: Rect, height: f64, output: Size) -> Self {
        Self::Caret { caret, above: caret.y + caret.height + 8. + height > output.height - 8. }
    }
}

/// The layer of a role.
pub fn layer(role: Role) -> Layer {
    match role {
        Role::Dash | Role::GridPage | Role::Search | Role::Labels => Layer::Overview,
        Role::Banner => Layer::Banner,
        Role::Osd | Role::Switcher => Layer::Osd,
        Role::Dialog => Layer::Dialog,
        Role::DragIcon => Layer::Drag,
        Role::Lock => Layer::Lock,
        Role::Panel | Role::BarItem => Layer::Panel,
        _ => Layer::Popup,
    }
}

/// The corners a role has until the shell asks for others.
pub fn radius(role: Role) -> f64 {
    match role {
        Role::Popup => 36.,
        Role::Dash | Role::Dialog | Role::WindowDialog | Role::Switcher => 28.,
        Role::Osd => 999.,
        Role::Banner => 16.,
        _ => 0.,
    }
}

/// The largest size a role can have on an output.
pub fn bounds(role: Role, output: Size) -> (i32, i32) {
    let (w, h) = (output.width as i32, output.height as i32);
    match role {
        // With its picture there twice, for its two inks.
        Role::Panel => (w, 192.min(h)),
        // With a title that goes round in a line of its own, however narrow the output is.
        Role::BarItem => (w.max(4400), 192.min(h)),
        Role::Labels | Role::Lock => (w, h),
        Role::GridPage | Role::Search => (w, h - 200),
        _ => ((w - 24).max(1), (h - 80).max(1)),
    }
}

/// The shadow of a role, for a dark theme.
pub fn shadow(role: Role) -> Option<Shadow> {
    let shadow = |offset, blur, spread, alpha| {
        Some(Shadow { offset, blur, spread, color: Color { a: alpha, ..Color::default() } })
    };
    match role {
        Role::Popup => shadow(2., 4., 0., 0.2),
        Role::Banner => shadow(2., 4., 2., 0.2),
        Role::Switcher => shadow(8., 8., 0., 0.2),
        Role::Dialog | Role::WindowDialog => shadow(12., 8., 12., 0.03),
        _ => None,
    }
}

/// Where a role is, in the coordinates of its output, or of its window for one that belongs to that.
pub fn rect(role: Role, size: Size, output: Size, reserved: f64, spot: Option<Spot>) -> Rect {
    let across = (output.width - size.width) / 2.;
    let (x, y) = match role {
        Role::Panel | Role::Labels | Role::Lock | Role::DragIcon => (0., 0.),
        Role::BarItem => match spot {
            Some(Spot::Under(anchor)) => (anchor.x, anchor.y),
            _ => (0., 0.),
        },
        Role::Dash => (across, output.height - size.height - 12.),
        Role::Banner => {
            let (at, below) = match spot {
                Some(Spot::Edge { at, below }) => (at, below),
                _ => (Position::Top, 0.),
            };
            let x = match at {
                Position::TopLeft | Position::BottomLeft => BANNER.1,
                Position::Top | Position::Bottom => across,
                Position::TopRight | Position::BottomRight => output.width - size.width - BANNER.1,
            };
            let y = if is_low(at) { output.height - size.height - below - BANNER.1 } else { reserved + BANNER.0 };
            (x, y)
        }
        Role::Search => (across, reserved + 12.),
        Role::GridPage => (across, reserved + 100.),
        Role::Switcher if spot.is_some() => popup(size, output, reserved, spot),
        Role::Osd => (across, output.height - size.height - 59.),
        Role::Switcher | Role::Dialog | Role::WindowDialog => (across, (output.height - size.height) / 2.),
        _ => popup(size, output, reserved, spot),
    };
    Rect::new(x.round(), y.round(), size.width, size.height)
}

/// Whether a banner is at the lower edge.
fn is_low(at: Position) -> bool {
    matches!(at, Position::BottomLeft | Position::Bottom | Position::BottomRight)
}

/// How far up a banner of this rectangle is out of sight, which is down for one at the lower edge.
pub fn out_of_sight(rect: Rect, spot: Option<Spot>) -> f64 {
    match spot {
        Some(Spot::Edge { at, below }) if is_low(at) => -(rect.height + below + BANNER.1),
        _ => rect.y + rect.height,
    }
}

/// The corner of a popup, which is all on the output and under the bar.
fn popup(size: Size, output: Size, reserved: f64, spot: Option<Spot>) -> (f64, f64) {
    let within = |x: f64, y: f64, margin: f64| {
        let right = (output.width - size.width - margin).max(margin);
        // As far below the bar as GNOME's.
        let top = reserved + 6.;
        (x.clamp(margin, right), y.clamp(top, (output.height - size.height - 8.).max(top)))
    };
    match spot {
        None | Some(Spot::Edge { .. }) => within((output.width - size.width) / 2., 0., 6.),
        Some(Spot::Under(anchor)) => within(anchor.x + (anchor.width - size.width) / 2., 0., 6.),
        Some(Spot::At(point)) => within(point.x, point.y, 8.),
        Some(Spot::Middle(of)) => {
            within(of.x + (of.width - size.width) / 2., of.y + (of.height - size.height) / 2., 8.)
        }
        Some(Spot::Caret { caret, above }) => {
            let y = if above { caret.y - 8. - size.height } else { caret.y + caret.height + 8. };
            within(caret.x - 20., y, 8.)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The OSD of `docs/research/gnome/geometry.json`.
    #[test]
    fn an_osd_is_where_gnomes_is() {
        let at = rect(Role::Osd, Size::new(248., 63.), Size::new(1920., 1080.), 32., None);
        assert_eq!(at, Rect::new(836., 958., 248., 63.));
    }

    /// The banner of `docs/research/gnome/geometry.json`, and the five other places.
    #[test]
    fn a_banner_is_where_gnomes_is_or_where_the_user_wants_it() {
        let (size, output) = (Size::new(513., 102.), Size::new(1920., 1080.));
        let at = |at| rect(Role::Banner, size, output, 32., Some(Spot::Edge { at, below: 40. }));
        let corner = |at: Rect| (at.x, at.y);
        assert_eq!(corner(at(Position::Top)), (704., 36.));
        assert_eq!([Position::TopLeft, Position::TopRight].map(|to| corner(at(to))), [(12., 36.), (1395., 36.)]);
        let low = [Position::BottomLeft, Position::Bottom, Position::BottomRight].map(at);
        assert_eq!(low.map(corner), [(12., 926.), (704., 926.), (1395., 926.)]);
        // It goes the short way.
        let up = |to, below| out_of_sight(at(to), Some(Spot::Edge { at: to, below }));
        assert_eq!((up(Position::Top, 0.), up(Position::Bottom, 40.)), (138., -154.));
    }

    #[test]
    fn a_popup_is_centred_under_its_anchor_and_stays_on_the_output() {
        let output = Size::new(1920., 1080.);
        let at = |x: f64| {
            let button = Spot::Under(Rect::new(x, 0., 60., 32.));
            rect(Role::Popup, Size::new(400., 300.), output, 32., Some(button))
        };
        assert_eq!(at(930.), Rect::new(760., 38., 400., 300.));
        assert_eq!(at(1860.).x, 1514.);
        assert_eq!(at(0.).x, 6.);
    }

    #[test]
    fn the_search_stands_where_gnome_has_it() {
        let at = rect(Role::Search, Size::new(370., 37.), Size::new(1920., 1080.), 32., None);
        assert_eq!(at, Rect::new(775., 44., 370., 37.));
    }

    #[test]
    fn a_popup_at_the_caret_leaves_the_line_and_the_bar_free() {
        let (output, size) = (Size::new(1920., 1080.), Size::new(400., 300.));
        let at = |x: f64, y: f64| {
            let spot = Spot::beside(Rect::new(x, y, 2., 20.), size.height, output);
            let rect = rect(Role::Popup, size, output, 32., Some(spot));
            (rect.x, rect.y)
        };
        assert_eq!(at(500., 400.), (480., 428.));
        assert_eq!(at(500., 900.), (480., 592.), "above without room below");
        assert_eq!(at(3., 400.).0, 8.);
        assert_eq!(at(1900., 400.).0, 1512.);
        assert_eq!(at(500., 5.).1, 38.);
    }
}
