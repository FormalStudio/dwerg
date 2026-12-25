//! The mark that shows where a window in the hand goes when it is let go here.

use std::time::Duration;

use dwerg_anim::{Curve, Motion, Style};
use dwerg_layout::{Command, OutputId, Point, Rect, Spot, Tile, WindowId, WorkspaceId};
use dwerg_scene::{Color, Content, Node, NodeId, RectValue, Value};

use super::snap::{Snap, snap};
use crate::{State, TimerId};

/// How long the hand is at an edge until the mark comes, and until the upper edge stands for the upper half.
const COMES: Duration = Duration::from_millis(200);
const TURNS: Duration = Duration::from_millis(600);
const GROWS: Style = Style::new(250, Curve::EaseOutQuad);
/// GNOME's blue.
pub(super) const ACCENT: Color = Color { r: 0.208, g: 0.518, b: 0.894, a: 1. };

/// Where the window in the hand would go.
pub(super) struct Mark {
    /// The edge the hand is at.
    edge: Snap,
    /// What it stands for by now.
    pub to: Snap,
    output: OutputId,
    timer: Option<TimerId>,
    shown: Option<Shown>,
}

#[derive(Clone, Copy)]
struct Shown {
    node: NodeId,
    output: OutputId,
    /// Left, top, width and height on the output.
    rect: [Motion; 4],
    opacity: Motion,
}

impl State {
    /// The hand has a window at this point.
    pub(super) fn aim(&mut self, window: WindowId, at: Point) {
        let edge = self.output_at(at).and_then(|output| Some((output, self.edge(output, at)?)));
        let before = self.wm.mark.take();
        if before.as_ref().map(|mark| (mark.output, mark.edge)) == edge {
            self.wm.mark = before;
            return;
        }
        let (timer, shown) = before.map_or((None, None), |mark| (mark.timer, mark.shown));
        if let Some(timer) = timer {
            self.cancel(timer);
        }
        // It goes from one edge to the next of the same output.
        let stays = shown.filter(|shown| edge.is_some_and(|(output, _)| shown.output == output));
        if let Some(shown) = shown.filter(|_| stays.is_none()) {
            self.fade_mark(shown);
        }
        if let Some((output, edge)) = edge {
            let timer = Some(self.after(COMES, move |state| state.show_mark(window)));
            self.wm.mark = Some(Mark { edge, to: edge, output, timer, shown: stays });
        }
    }

    /// What the edge under the hand makes of a window. Among windows that are laid out only the panel does something.
    fn edge(&self, output: OutputId, at: Point) -> Option<Snap> {
        let layout = self.desktop.layout();
        let edge = snap(layout.output(output)?, at)?;
        let free = layout.active_workspace(output).is_some_and(|on| layout.is_free(on));
        (free || edge == Snap::Maximized).then_some(edge)
    }

    fn show_mark(&mut self, window: WindowId) {
        let Some((to, output, shown)) = self.wm.mark.as_ref().map(|mark| (mark.to, mark.output, mark.shown)) else {
            return;
        };
        let layout = self.desktop.layout();
        let on = layout.active_workspace(output).zip(self.outputs.rect(output));
        let Some((on, screen)) = on else { return };
        let Some((from, rect)) =
            layout.window(window).map(|window| window.rect).zip(self.goes_to(window, (output, on), to))
        else {
            return;
        };
        let sides = |rect: Rect| [rect.x - screen.x, rect.y - screen.y, rect.width, rect.height];
        let (now, still) = (self.now(), self.settings.motion.reduced);
        let node = shown.map(|shown| shown.node).or_else(|| {
            let color = Color { a: 0.5, ..ACCENT };
            let mark = Node { hairline: Some((ACCENT, 1.)), ..Node::new(rect, Content::Color(color.into())) };
            self.scene.insert(self.desktop.windows_of(on)?, mark)
        });
        let Some(node) = node else { return };
        let new = || (sides(from).map(Motion::at), Motion::at(0.));
        let (mut rect_now, mut opacity) = shown.map_or_else(new, |shown| (shown.rect, shown.opacity));
        for (motion, to) in rect_now.iter_mut().zip(sides(rect)) {
            if still { motion.jump(to) } else { motion.to(now, to, GROWS) }
        }
        opacity.to(now, 1., GROWS);
        let shown = Shown { node, output, rect: rect_now, opacity };
        self.draw_mark(&shown);
        let timer = (to == Snap::Maximized && self.desktop.layout().is_free(on)).then(|| {
            self.after(TURNS - COMES, move |state| {
                if let Some(mark) = &mut state.wm.mark {
                    mark.to = Snap::Tile(Tile::Top);
                    state.show_mark(window);
                }
            })
        });
        if let Some(mark) = &mut self.wm.mark {
            (mark.shown, mark.timer) = (Some(shown), timer);
        }
        self.stack_mark();
    }

    /// Where a window would be.
    fn goes_to(&self, window: WindowId, (output, on): (OutputId, WorkspaceId), to: Snap) -> Option<Rect> {
        let layout = self.desktop.layout();
        match to {
            Snap::Maximized => layout.work_area(output),
            Snap::Tile(tile) => {
                let there = layout.imagine(Command::Put { window, on, spot: Spot::Edge(tile) });
                there.window(window).map(|window| window.rect)
            }
        }
    }

    fn draw_mark(&mut self, shown: &Shown) {
        if let Some(node) = self.scene.node_mut(shown.node) {
            let [x, y, width, height] = shown.rect.map(Value::Own);
            node.rect = RectValue { x, y, width, height };
            node.opacity = Value::Own(shown.opacity);
        }
        self.redraw_all();
    }

    /// Puts it right behind the window in the hand, or before all windows where that one is not.
    pub(crate) fn stack_mark(&mut self) {
        let shown = self.wm.mark.as_ref().and_then(|mark| mark.shown);
        if let Some((shown, hold)) = shown.zip(self.wm.hold.as_ref()) {
            self.scene.restack(shown.node, self.window_node(hold.window));
        }
    }

    /// The hand is empty.
    pub(super) fn end_mark(&mut self) {
        let Some(mark) = self.wm.mark.take() else { return };
        if let Some(timer) = mark.timer {
            self.cancel(timer);
        }
        if let Some(shown) = mark.shown {
            self.fade_mark(shown);
        }
    }

    /// It goes where it is.
    fn fade_mark(&mut self, mut shown: Shown) {
        let now = self.now();
        shown.rect = shown.rect.map(|motion| Motion::at(motion.sample(now).value));
        shown.opacity.to(now, 0., GROWS);
        self.draw_mark(&shown);
        self.after(GROWS.duration, move |state| {
            state.scene.remove(shown.node);
            state.redraw_all();
        });
    }
}
