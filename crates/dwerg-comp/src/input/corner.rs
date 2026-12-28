//! Actions triggered by pushing the pointer into display corners.

use std::{collections::VecDeque, time::Duration};

use dwerg_anim::{Curve, Motion, Style, Time};
use dwerg_layout::{OutputId, Point, Rect, View};
use dwerg_scene::{Color, Content, Node, NodeId, Transform, Value};
use dwerg_settings::{
    Action,
    keys::{Corner, CornerAction, HotCorner},
};

use crate::{State, desktop::Layer};

/// How far the pointer has to be pushed against the edges, and within what time.
const PUSH: f64 = 100.;
const WITHIN: Duration = Duration::from_secs(1);
/// One event counts for no more, unless it is all of [`PUSH`] by itself.
const MOST: f64 = 15.;
/// How far along the edges from the corner a push counts.
const REACH: f64 = 32.;
/// Another one so soon after is the same push, and would undo it.
const AGAIN: Duration = Duration::from_millis(500);

/// The radius of a ripple at its own size.
const RIPPLE: f64 = 52.;
const RIPPLE_COLOR: u32 = 0x33ff_ffff;
/// When each of the three begins, how long it takes, and from and to what size it goes.
const RIPPLES: [(u64, u64, f64, f64); 3] = [(0, 830, 0.25, 1.5), (50, 1000, 0., 1.25), (350, 1000, 0., 1.)];

/// The pointer is pushed against the corner.
#[derive(Debug, Default)]
pub(crate) struct Pushed {
    by: VecDeque<(Time, f64)>,
    target: Option<(OutputId, Corner, CornerAction)>,
    /// It has done so, and has not left since.
    done: Option<Time>,
}

fn corner(set: HotCorner) -> Option<Corner> {
    match set {
        HotCorner::Off => None,
        HotCorner::TopLeft => Some(Corner::TopLeft),
        HotCorner::TopRight => Some(Corner::TopRight),
        HotCorner::BottomLeft => Some(Corner::BottomLeft),
        HotCorner::BottomRight => Some(Corner::BottomRight),
    }
}

/// How much of a movement went into the edges of a corner, where so much of it was stopped. None when the pointer is not
/// there.
pub(crate) fn pushes(corner: Corner, output: Rect, at: Point, by: Point, stopped: Point) -> Option<f64> {
    let (left, top) = match corner {
        Corner::TopLeft => (true, true),
        Corner::TopRight => (false, true),
        Corner::BottomLeft => (true, false),
        Corner::BottomRight => (false, false),
    };
    // Away from the corner, and into the edge.
    let (x, by_x) = if left { (at.x - output.x, -by.x) } else { (output.x + output.width - 1. - at.x, by.x) };
    let (y, by_y) = if top { (at.y - output.y, -by.y) } else { (output.y + output.height - 1. - at.y, by.y) };
    if x > REACH || y > REACH || x > 0. && y > 0. {
        return None;
    }
    // Along an edge more than against it is a way to somewhere else.
    let across = if x <= 0. && by_x >= by_y.abs() {
        stopped.x.abs()
    } else if y <= 0. && by_y >= by_x.abs() {
        stopped.y.abs()
    } else {
        0.
    };
    Some(across)
}

impl Pushed {
    /// Whether that is enough by now.
    pub(crate) fn push(&mut self, now: Time, by: f64) -> bool {
        let by = if by >= PUSH { by } else { by.min(MOST) };
        self.by.retain(|(at, _)| now - *at < WITHIN);
        self.by.push_back((now, by));
        self.by.iter().map(|(_, by)| by).sum::<f64>() >= PUSH
    }
}

impl State {
    /// The pointer is at a place now after it was to move by this much, and so much of that was stopped at an edge.
    pub(crate) fn push_corner(&mut self, at: Point, by: Point, stopped: Point) {
        if self.ready.at_login() {
            return;
        }
        let settings = &self.settings.overview;
        let legacy = corner(settings.hot_corner);
        let push = self.output_at(at).and_then(|output| {
            let rect = self.outputs.rect(output)?;
            [
                (Corner::TopLeft, settings.top_left),
                (Corner::TopRight, settings.top_right),
                (Corner::BottomLeft, settings.bottom_left),
                (Corner::BottomRight, settings.bottom_right),
            ]
            .into_iter()
            .find_map(|(corner, choice)| {
                let action =
                    choice.unwrap_or(if legacy == Some(corner) { CornerAction::Overview } else { CornerAction::Off });
                if action == CornerAction::Off {
                    return None;
                }
                let pressure = pushes(corner, rect, at, by, stopped)?;
                self.has_corner(output, corner).then_some((output, corner, action, pressure))
            })
        });
        let Some((output, corner, action, push)) = push else {
            self.input.corner.by.clear();
            // One that has just been left still counts as pushed for a moment.
            let now = self.now();
            self.input.corner.done.take_if(|done| now - *done >= AGAIN);
            return;
        };
        let target = Some((output, corner, action));
        if self.input.corner.target != target {
            self.input.corner = Pushed { target, ..Default::default() };
        }
        let dispatch = match action {
            CornerAction::Off => return,
            CornerAction::Overview | CornerAction::Saver => Action::Overview,
            CornerAction::Apps => Action::Apps,
            CornerAction::Calendar => Action::Surface("calendar"),
            CornerAction::Quick => Action::Surface("quick-settings"),
            CornerAction::Screenshot => Action::Tell("screenshot"),
            CornerAction::Lock => Action::Lock,
        };
        let holds = self.has_button_down();
        let game = self.desktop.view() == View::Desktop && self.has_fullscreen(output);
        if push <= 0.
            || holds
            || game
            || self.is_locked()
            || !self.may_act(dispatch)
            || self.input.corner.done.is_some()
        {
            return;
        }
        let now = self.now();
        if self.input.corner.push(now, push) {
            self.input.corner = Pushed { target, by: VecDeque::new(), done: Some(now) };
            #[cfg(feature = "test-control")]
            self.input.done.push("corner".into());
            match action {
                CornerAction::Overview => {
                    self.show(if self.desktop.view() == View::Desktop { View::Windows } else { View::Desktop })
                }
                CornerAction::Saver => self.start_screensaver(output, corner),
                _ => self.act(dispatch),
            }
            self.ripple(output, corner);
        }
    }

    /// The primary output has it, and every other one whose corner no display is beside.
    fn has_corner(&self, output: OutputId, corner: Corner) -> bool {
        if self.desktop.layout().primary_output() == Some(output) {
            return true;
        }
        let Some(rect) = self.outputs.rect(output) else { return false };
        let (x, beside) = match corner {
            Corner::TopLeft | Corner::BottomLeft => (rect.x + 0.5, rect.x - 0.5),
            Corner::TopRight | Corner::BottomRight => (rect.x + rect.width - 0.5, rect.x + rect.width + 0.5),
        };
        let (y, above) = match corner {
            Corner::TopLeft | Corner::TopRight => (rect.y + 0.5, rect.y - 0.5),
            Corner::BottomLeft | Corner::BottomRight => (rect.y + rect.height - 0.5, rect.y + rect.height + 0.5),
        };
        !self.is_on_output(Point::new(beside, y)) && !self.is_on_output(Point::new(x, above))
    }

    pub(crate) fn has_fullscreen(&self, output: OutputId) -> bool {
        let layout = self.desktop.layout();
        let active = layout.active_workspace(output);
        let mut windows = layout.all_windows();
        windows.any(|window| window.state.fullscreen && !window.state.minimized && Some(window.workspace) == active)
    }

    fn ripple(&mut self, output: OutputId, corner: Corner) {
        if self.settings.motion.reduced {
            return;
        }
        for (wait, takes, from, to) in RIPPLES {
            self.after(Duration::from_millis(wait), move |state| {
                if let Some(node) = state.begin_ripple(output, corner, takes, from, to) {
                    state.after(Duration::from_millis(takes), move |state| {
                        state.scene.remove(node);
                        state.redraw_all();
                    });
                }
            });
        }
    }

    fn begin_ripple(&mut self, output: OutputId, corner: Corner, takes: u64, from: f64, to: f64) -> Option<NodeId> {
        let rect = self.outputs.rect(output)?;
        let layer = self.desktop.layer(output, Layer::Osd)?;
        // A circle around the corner, of which the output shows a quarter.
        let (x, y) = match corner {
            Corner::TopLeft => (0., 0.),
            Corner::TopRight => (rect.width, 0.),
            Corner::BottomLeft => (0., rect.height),
            Corner::BottomRight => (rect.width, rect.height),
        };
        let circle = Rect::new(x - RIPPLE, y - RIPPLE, 2. * RIPPLE, 2. * RIPPLE);
        let now = self.moment();
        let motion = |from: f64, to: f64, curve| {
            let mut motion = Motion::at(from);
            motion.to(now, to, Style::new(takes as u32, curve));
            Value::Own(motion)
        };
        let content = Content::Color(Color::from_argb(RIPPLE_COLOR).into());
        let node = Node {
            transform: Transform { scale: motion(from, to, Curve::EaseOutQuad), ..Transform::default() },
            opacity: motion(1., 0., Curve::Linear),
            radius: RIPPLE.into(),
            ..Node::new(circle, content)
        };
        self.redraw_all();
        self.scene.insert(layer, node)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_jerk_is_no_push_unless_it_is_all_of_one() {
        let now = Time::from_start(Duration::from_secs(1));
        let mut pushed = Pushed::default();
        assert_eq!([40.; 7].map(|by| pushed.push(now, by)), [false, false, false, false, false, false, true]);
        assert!(!Pushed::default().push(now, 99.) && Pushed::default().push(now, 100.));
    }

    #[test]
    fn only_what_goes_into_the_edges_near_the_corner_counts() {
        let output = Rect::new(100., 0., 1000., 500.);
        let push = |corner, at: (f64, f64), by: (f64, f64)| {
            let by = Point::new(by.0, by.1);
            pushes(corner, output, Point::new(at.0, at.1), by, by)
        };
        let top_left = |at, by| push(Corner::TopLeft, at, by);
        assert_eq!(top_left((100., 0.), (-10., -4.)), Some(10.));
        assert_eq!(top_left((100., 0.), (-40., -4.)), Some(40.));
        assert_eq!(top_left((100., 0.), (-120., -4.)), Some(120.));
        assert_eq!(top_left((100., 20.), (-5., -9.)), Some(0.), "it goes along the edge");
        assert_eq!(top_left((100., 20.), (-9., -5.)), Some(9.));
        assert_eq!((top_left((100., 40.), (-9., 0.)), top_left((110., 10.), (-9., 0.))), (None, None));
        assert_eq!(push(Corner::BottomRight, (1099., 499.), (3., 8.)), Some(8.));
        assert_eq!(push(Corner::BottomRight, (1099., 499.), (-3., -8.)), Some(0.));
        // A pointer that comes from afar was not pushed for all of that way.
        let (at, by, stopped) = (Point::new(100., 0.), Point::new(-120., 0.), Point::new(-9., 0.));
        assert_eq!(pushes(Corner::TopLeft, output, at, by, stopped), Some(9.));
    }
}
