//! A preview in the overview that a hand carries to another workspace or display, by GNOME's measures
//! (`docs/research/gnome/overview.md`).

use std::time::Duration;

use dwerg_anim::{Curve, Motion, Style};
use dwerg_layout::{Command, OutputId, Picker, Point, Rect, WindowId, WorkspaceId};
use dwerg_scene::{Content, Corners, Node, NodeId, Value};
use smithay::input::pointer::{CursorIcon, CursorImageStatus};

use crate::{State, TimerId, accent, desktop::Layer};

/// The longer side of a window in the hand, unless it is smaller already, and how much of it is seen.
const LARGEST: f64 = 256.;
const OPACITY: f64 = 100. / 255.;
const SHRINKS: Style = Style::new(250, Curve::EaseOutQuad);
/// How long it is held over another workspace until that comes to the front.
const SWITCHES: Duration = Duration::from_millis(750);
/// The line between two workspaces.
const LINE: f64 = 4.;

/// A window with its attached dialogs in the hand.
pub(super) struct Lift {
    window: WindowId,
    hand: Point,
    /// All of it on the desktop, and the point of that which the hand has.
    extent: Rect,
    grip: Point,
    /// What it is in, on this output.
    carrier: NodeId,
    on: OutputId,
    scale: Motion,
    /// Where it goes when it is let go here.
    over: Option<Over>,
    line: Option<NodeId>,
    /// The workspace that comes to the front.
    rests: Option<(WorkspaceId, TimerId)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Over {
    Workspace(WorkspaceId),
    /// In front of this one, at a point of the output that is in the middle between the two.
    Between(WorkspaceId, OutputId, Point),
}

impl State {
    /// A hand that went down on a preview goes away with it. False when it can not.
    pub(crate) fn lift_preview(&mut self, window: WindowId, from: Point, to: Point) -> bool {
        let (now, layout) = (self.now(), self.desktop.layout());
        let window = layout.whole_of(window);
        let places = layout.window(window).map(|window| window.rect).zip(layout.extent(window));
        let output = self.window_output(window).and_then(|output| self.outputs.rect(output));
        let seen = self.desktop.preview_at(&self.scene, window, now).filter(|(_, scale)| *scale > 0.);
        let (Some((rect, extent)), Some(output), Some((corner, scale))) = (places, output, seen) else { return false };
        let Some(on) = self.output_at(to) else { return false };
        // The lowest first.
        let all = layout.outputs().flat_map(|output| layout.workspaces(output.id)).flat_map(|on| &on.windows);
        let family: Vec<_> = all.copied().filter(|id| layout.whole_of(*id) == window).collect();
        let carrier = Node { group: true, opacity: OPACITY.into(), ..Node::new(Rect::default(), Content::None) };
        let layer = self.desktop.layer(on, Layer::Drag);
        let Some(carrier) = layer.and_then(|layer| self.scene.insert(layer, carrier)) else { return false };
        for id in family {
            self.desktop.lift(&mut self.scene, id, carrier, extent);
        }
        let mut size = Motion::at(scale);
        let small = scale.min(LARGEST / extent.width.max(extent.height).max(1.));
        if self.settings.motion.reduced {
            size.jump(small)
        } else {
            size.to(now, small, SHRINKS)
        }
        let grip = Point::new(
            rect.x - extent.x + (from.x - output.x - corner.x) / scale,
            rect.y - extent.y + (from.y - output.y - corner.y) / scale,
        );
        let (over, line, rests) = (None, None, None);
        self.wm.lift = Some(Lift { window, hand: to, extent, grip, carrier, on, scale: size, over, line, rests });
        self.set_cursor(CursorImageStatus::Named(CursorIcon::Grabbing));
        self.lay_labels();
        self.lifted_to(to);
        true
    }

    /// Whether a preview is in the hand, so that no surface hears of the pointer.
    pub(crate) fn has_preview(&self) -> bool {
        self.wm.lift.is_some()
    }

    /// Where the hand is that has a preview.
    pub(crate) fn preview_held_at(&self) -> Option<Point> {
        self.wm.lift.as_ref().map(|lift| lift.hand)
    }

    /// The hand went somewhere else.
    pub(crate) fn lifted_to(&mut self, hand: Point) {
        let Some(on) = self.output_at(hand).or(self.wm.lift.as_ref().map(|lift| lift.on)) else { return };
        let (Some(output), Some(layer)) = (self.outputs.rect(on), self.desktop.layer(on, Layer::Drag)) else { return };
        let Some(lift) = &mut self.wm.lift else { return };
        if std::mem::replace(&mut lift.on, on) != on {
            self.scene.reparent(lift.carrier, layer);
        }
        lift.hand = hand;
        if let Some(node) = self.scene.node_mut(lift.carrier) {
            let size = lift.extent.size();
            let (x, y) = (hand.x - output.x - lift.grip.x, hand.y - output.y - lift.grip.y);
            node.rect = Rect::new(x, y, size.width, size.height).into();
            node.transform.origin = Point::new(lift.grip.x / size.width.max(1.), lift.grip.y / size.height.max(1.));
            node.transform.scale = Value::Own(lift.scale);
        }
        self.look_below_preview();
        self.refresh_pointer();
        self.redraw_all();
    }

    /// Finds what the preview in the hand is over.
    fn look_below_preview(&mut self) {
        let Some((window, hand)) = self.wm.lift.as_ref().map(|lift| (lift.window, lift.hand)) else { return };
        let below = self.workspace_at(hand);
        let over = self.preview_goes(window, hand, below.map(|(_, on)| on));
        // One at the side comes to the front, also that of the window itself.
        let beside = below.filter(|(output, on)| self.desktop.layout().active_workspace(*output) != Some(*on));
        let beside = beside.map(|(_, on)| on);
        let Some(lift) = &mut self.wm.lift else { return };
        let (other, line) = (lift.over != over, lift.line.take_if(|_| lift.over != over));
        lift.over = over;
        let rests = lift.rests.take_if(|(on, _)| Some(*on) != beside).map(|(_, timer)| timer);
        let waits = lift.rests.is_some();
        if let Some(timer) = rests {
            self.cancel(timer);
        }
        if let Some(line) = line {
            self.scene.remove(line);
        }
        if let Some(on) = beside.filter(|_| !waits) {
            let timer = self.after(SWITCHES, move |state| {
                if let Some(lift) = &mut state.wm.lift {
                    lift.rests = None;
                }
                state.apply(Command::ActivateWorkspace(on));
            });
            if let Some(lift) = &mut self.wm.lift {
                lift.rests = Some((on, timer));
            }
        }
        if let Some(Over::Between(_, output, at)) = over.filter(|_| other) {
            self.show_line(output, at);
        }
    }

    fn preview_goes(&self, window: WindowId, hand: Point, below: Option<WorkspaceId>) -> Option<Over> {
        let layout = self.desktop.layout();
        let (own, output) = (layout.window(window)?.workspace, self.output_at(hand)?);
        // One on every workspace has none to go to.
        if layout.stays(window) {
            return None;
        }
        if let Some(on) = below {
            return (on != own).then_some(Over::Workspace(on));
        }
        let (active, rect) = (layout.active_workspace(output)?, self.outputs.rect(output)?);
        let at = Point::new(hand.x - rect.x, hand.y - rect.y);
        let row = layout.placement_at(output, self.desktop.view(), active, Picker::Gnome).workspaces;
        let between = row.windows(2).find_map(|two| {
            let [(_, left), (next, right)] = two else { return None };
            if right.y > left.y + left.height {
                let (from, to) = (left.y + left.height, right.y);
                let there = (from..to).contains(&at.y) && (left.x..left.x + left.width).contains(&at.x);
                return there.then(|| Over::Between(*next, output, Point::new(left.center().x, (from + to) / 2.)));
            }
            let (from, to) = (left.x + left.width, right.x);
            let there = (from..to).contains(&at.x) && (left.y..left.y + left.height).contains(&at.y);
            there.then(|| Over::Between(*next, output, Point::new((from + to) / 2., left.y + left.height / 2.)))
        });
        between.or_else(|| (self.window_output(window) != Some(output)).then_some(Over::Workspace(active)))
    }

    /// Shows that there will be a new workspace.
    fn show_line(&mut self, output: OutputId, at: Point) {
        let vertical = self.desktop.vertical(output)
            && !(self.desktop.view() == dwerg_layout::View::Apps
                && self.desktop.layout().primary_output() == Some(output));
        let (width, height) = if vertical { (LARGEST, LINE) } else { (LINE, LARGEST) };
        let rect = Rect::new((at.x - width / 2.).round(), (at.y - height / 2.).round(), width, height);
        let line = Node {
            radius: Corners::from(LINE / 2.),
            ..Node::new(rect, Content::Color(accent::of(&self.settings.appearance).into()))
        };
        let line = self.desktop.layer(output, Layer::Overview).and_then(|layer| self.scene.insert(layer, line));
        if let Some(lift) = &mut self.wm.lift {
            lift.line = line;
        }
    }

    /// The hand has let go, or something else ends it and the preview goes back. False when there is none in the hand.
    pub(crate) fn set_preview_down(&mut self, lands: bool) -> bool {
        // It may be somewhere else than when the hand moved last.
        self.look_below_preview();
        let Some(lift) = self.wm.lift.take() else { return false };
        let now = self.now();
        if let Some((_, timer)) = lift.rests {
            self.cancel(timer);
        }
        let scale = lift.scale.sample(now).value;
        let layout = self.desktop.layout();
        let family = layout.all_windows().filter(|window| self.desktop.is_lifted(window.id));
        let family: Vec<_> = family.map(|window| (window.id, window.rect)).collect();
        for (id, rect) in family {
            let output = self.window_output(id).and_then(|output| self.outputs.rect(output)).unwrap_or_default();
            let away = |hand: f64, output: f64, from: f64, grip: f64| hand - output + (from - grip) * scale;
            let at = Point::new(
                away(lift.hand.x, output.x, rect.x - lift.extent.x, lift.grip.x),
                away(lift.hand.y, output.y, rect.y - lift.extent.y, lift.grip.y),
            );
            self.desktop.set_down(&mut self.scene, id, (at, scale), now);
            self.shows_again(id, OPACITY, SHRINKS);
        }
        self.scene.remove(lift.carrier);
        lift.line.into_iter().for_each(|line| self.scene.remove(line));
        self.set_cursor(CursorImageStatus::default_named());
        let window = lift.window;
        match lift.over.filter(|_| lands) {
            Some(Over::Workspace(workspace)) => self.apply(Command::MoveToWorkspace { window, workspace }),
            Some(Over::Between(before, ..)) => self.apply(Command::MoveToNewWorkspace { window, before }),
            None => {}
        }
        self.arrange();
        self.refresh_pointer();
        self.redraw_all();
        true
    }
}
