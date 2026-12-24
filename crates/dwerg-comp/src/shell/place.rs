//! Where each role goes on its output.

use dwerg_layout::{Rect, Size};
use dwerg_protocol::server::dwerg_shell_v1::Role;

use crate::desktop::Layer;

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
        Role::Dash | Role::Dialog | Role::Switcher => 28.,
        Role::Osd => 999.,
        Role::Banner => 24.,
        _ => 0.,
    }
}

/// The largest size a role can have on an output.
pub fn bounds(role: Role, output: Size) -> (i32, i32) {
    let (w, h) = (output.width as i32, output.height as i32);
    match role {
        Role::Panel | Role::BarItem => (w, 64.min(h)),
        Role::Labels | Role::Lock => (w, h),
        Role::GridPage | Role::Search => (w, h - 200),
        _ => ((w - 24).max(1), (h - 80).max(1)),
    }
}

/// Where a role is, in its output's coordinates. `anchor` is what it belongs to, in the same.
pub fn rect(role: Role, size: Size, output: Size, reserved: f64, anchor: Option<Rect>) -> Rect {
    let across = (output.width - size.width) / 2.;
    let (x, y) = match role {
        Role::Panel | Role::Labels | Role::Lock | Role::DragIcon => (0., 0.),
        Role::BarItem => anchor.map_or((0., 0.), |a| (a.x, a.y)),
        Role::Dash => (across, output.height - size.height - 12.),
        Role::Banner => (across, reserved + 12.),
        Role::Search => (across, reserved + 24.),
        Role::GridPage => (across, reserved + 100.),
        Role::Osd => (across, output.height * 0.75),
        Role::Switcher | Role::Dialog => (across, (output.height - size.height) / 2.),
        _ => {
            let under = anchor.map_or(output.width / 2., |a| a.x + a.width / 2.);
            let widest = (output.width - size.width - 12.).max(12.);
            ((under - size.width / 2.).clamp(12., widest), reserved + 8.)
        }
    };
    Rect::new(x.round(), y.round(), size.width, size.height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_popup_is_centred_under_its_anchor_and_stays_on_the_output() {
        let output = Size::new(1920., 1080.);
        let at = |x: f64| rect(Role::Popup, Size::new(400., 300.), output, 32., Some(Rect::new(x, 0., 60., 32.)));
        assert_eq!(at(930.), Rect::new(760., 40., 400., 300.));
        assert_eq!(at(1860.).x, 1508.);
        assert_eq!(at(0.).x, 12.);
    }
}
