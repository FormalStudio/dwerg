//! The bar at the lower edge that shows the columns of a strip and which of them are in view, while the strip moves.

use std::time::Duration;

use dwerg_anim::{Curve, Motion, Style, Time};
use dwerg_layout::{Extent, OutputId, Rect, Scroll, WindowId, WorkspaceId};
use dwerg_scene::{Color, Content, Node, NodeId, ProgressId, Value};

use crate::{State, TimerId, desktop::Layer, shell::rests_at};

/// How long it stays after the strip has come to rest.
const STAYS: Duration = Duration::from_secs(1);
const COMES: Style = Style::new(150, Curve::EaseOutQuad);
const GOES: Style = Style::new(250, Curve::EaseOutQuad);

const HEIGHT: f64 = 12.;
/// Its share of the area, and what it is at most.
const SHARE: f64 = 0.4;
const WIDEST: f64 = 480.;
/// From the lower edge of the work area.
const UP: f64 = 8.;
/// From its edge to the columns, and between two of them.
const INSET: f64 = 4.;
const APART: f64 = 2.;

const BACK: Color = Color { r: 0.08, g: 0.08, b: 0.09, a: 0.72 };
const VIEW: Color = Color { r: 1., g: 1., b: 1., a: 0.5 };
const COLUMN: Color = Color { r: 1., g: 1., b: 1., a: 0.45 };
/// GNOME's blue, a little lighter on the dark bar.
const NEW: Color = Color { r: 0.384, g: 0.627, b: 0.918, a: 1. };

/// The bar of the workspace that a display shows.
#[derive(Debug)]
pub(super) struct Bar {
    workspace: WorkspaceId,
    /// With the columns and the part in view as its children.
    node: NodeId,
    /// How far the strip is from its place.
    left: ProgressId,
    opacity: Motion,
    ends: Option<TimerId>,
    drawn: Option<Drawn>,
    /// A window that opened out of view.
    new: Option<WindowId>,
}

/// What its nodes were made for.
#[derive(Clone, Debug, PartialEq)]
struct Drawn {
    area: Rect,
    strip: Scroll,
    new: Option<WindowId>,
}

/// From the first column to the last.
fn length(strip: &Scroll) -> f64 {
    strip.columns.last().map_or(0., |column| column.x + column.width)
}

impl Drawn {
    /// Where the bar is on its output.
    fn rect(&self) -> Rect {
        let width = (self.area.width * SHARE).min(WIDEST).round();
        let x = self.area.x + ((self.area.width - width) / 2.).round();
        Rect::new(x, self.area.y + self.area.height - UP - HEIGHT, width, HEIGHT)
    }

    /// What one pixel of the strip is in the bar.
    fn scale(&self) -> f64 {
        (self.rect().width - 2. * INSET) / length(&self.strip)
    }

    fn column(&self, column: &Extent) -> Rect {
        let width = (column.width * self.scale() - APART).max(1.);
        Rect::new(INSET + column.x * self.scale() + APART / 2., INSET, width, HEIGHT - 2. * INSET)
    }

    /// The part in view, whose left edge follows how far the strip is from its place, and stays in the bar.
    fn view(&self, left: ProgressId) -> Node {
        let width = self.area.width * self.scale() + INSET;
        let last = length(&self.strip) - self.area.width;
        let start = INSET / 2.;
        let stops = vec![
            (self.strip.view - last, Motion::at(start + last * self.scale())),
            (self.strip.view, Motion::at(start)),
        ];
        let mut node = Node::new(Rect::new(0., INSET / 2., width, HEIGHT - INSET), Content::Color(VIEW.into()));
        node.rect.x = Value::Shared { progress: left, stops };
        node.radius = ((HEIGHT - INSET) / 2.).into();
        node
    }
}

impl State {
    /// A strip moves, or fingers have it. The bar comes, and goes once the strip has been at rest for a while.
    pub(super) fn show_bar(&mut self, workspace: WorkspaceId) {
        let shows = self.bar_of(workspace);
        let Some((output, drawn)) = shows else { return };
        if self.strips.bars.get(&output).is_some_and(|bar| bar.workspace != workspace) {
            self.end_bar(output);
        }
        if !self.strips.bars.contains_key(&output) {
            let mut node = Node::new(drawn.rect(), Content::Color(BACK.into()));
            (node.radius, node.opacity) = ((HEIGHT / 2.).into(), 0.0.into());
            let layer = self.desktop.layer(output, Layer::LayerTop);
            let Some(node) = layer.and_then(|layer| self.scene.insert(layer, node)) else { return };
            let left = self.scene.add_progress(Motion::at(0.));
            let opacity = Motion::at(0.);
            self.strips.bars.insert(output, Bar { workspace, node, left, opacity, ends: None, drawn: None, new: None });
        }
        let (now, still) = (self.now(), self.settings.motion.reduced);
        let Some(offset) = self.desktop.strip_offset(workspace) else { return };
        let ends = (!offset.is_held()).then(|| {
            let there = rests_at(now, |time| offset.is_settled(time));
            self.at(there + STAYS, move |state| state.end_bar(output))
        });
        let Some(bar) = self.strips.bars.get_mut(&output) else { return };
        if still {
            bar.opacity.jump(1.)
        } else {
            bar.opacity.to(now, 1., COMES)
        }
        let (node, opacity) = (bar.node, bar.opacity);
        if let Some(before) = std::mem::replace(&mut bar.ends, ends) {
            self.cancel(before);
        }
        if let Some(node) = self.scene.node_mut(node) {
            node.opacity = Value::Own(opacity);
        }
        self.lay_bar(output, drawn);
    }

    /// Where the bar of a workspace is, and what it shows. None where all columns are in view, or nobody sees them.
    fn bar_of(&self, workspace: WorkspaceId) -> Option<(OutputId, Drawn)> {
        let layout = self.desktop.layout();
        let output = layout.outputs().find(|output| layout.active_workspace(output.id) == Some(workspace))?;
        let strip = layout.strip(workspace).filter(|_| !self.desktop.has_overview())?;
        let area = output.work_area();
        let gap = layout.rules().tiling.outer_gap;
        let area = Rect {
            x: area.x - output.rect.x + gap,
            y: area.y - output.rect.y,
            width: area.width - 2. * gap,
            height: area.height,
        };
        let goes_past = area.width > 0. && length(strip) > area.width + 0.5;
        goes_past.then(|| (output.id, Drawn { area, strip: strip.clone(), new: None }))
    }

    fn lay_bar(&mut self, output: OutputId, drawn: Drawn) {
        let Some(bar) = self.strips.bars.get_mut(&output) else { return };
        let drawn = Drawn { new: bar.new, ..drawn };
        if let Some((left, offset)) = self.scene.progress_mut(bar.left).zip(self.desktop.strip_offset(bar.workspace)) {
            *left = offset.left;
        }
        if bar.drawn.as_ref() == Some(&drawn) {
            return;
        }
        for child in self.scene.children(bar.node).to_vec() {
            self.scene.remove(child);
        }
        if let Some(node) = self.scene.node_mut(bar.node) {
            node.rect = drawn.rect().into();
        }
        self.scene.insert(bar.node, drawn.view(bar.left));
        for column in &drawn.strip.columns {
            let is_new = drawn.new.is_some_and(|new| column.windows.contains(&new));
            let color = if is_new { NEW } else { COLUMN };
            let mut node = Node::new(drawn.column(column), Content::Color(color.into()));
            node.radius = (HEIGHT / 2. - INSET).into();
            self.scene.insert(bar.node, node);
        }
        bar.drawn = Some(drawn);
    }

    /// The bars that are there have the columns and the place of their strips again, or go with them.
    pub(super) fn bars_follow(&mut self) {
        let all: Vec<_> = self.strips.bars.iter().map(|(output, bar)| (*output, bar.workspace)).collect();
        for (output, workspace) in all {
            match self.bar_of(workspace).filter(|(on, _)| *on == output) {
                Some((_, drawn)) => self.lay_bar(output, drawn),
                None => self.end_bar(output),
            }
        }
    }

    /// A window opened. When that is in a column out of view and without the focus, the bar shows where.
    pub(crate) fn opened_out_of_view(&mut self, window: WindowId) {
        let layout = self.desktop.layout();
        let on = layout.window(window).filter(|_| layout.focus() != Some(window)).map(|window| window.workspace);
        let Some((workspace, (output, drawn))) = on.and_then(|on| Some((on, self.bar_of(on)?))) else { return };
        let view = drawn.strip.view;
        let is_out =
            |column: &Extent| column.x + column.width <= view + 0.5 || column.x >= view + drawn.area.width - 0.5;
        if !drawn.strip.column(window).is_some_and(is_out) {
            return;
        }
        self.show_bar(workspace);
        if let Some(bar) = self.strips.bars.get_mut(&output) {
            bar.new = Some(window);
        }
        self.lay_bar(output, drawn);
        self.redraw_all();
    }

    /// It goes where it is.
    fn end_bar(&mut self, output: OutputId) {
        let Some(Bar { node, left, mut opacity, ends, .. }) = self.strips.bars.remove(&output) else { return };
        if let Some(ends) = ends {
            self.cancel(ends);
        }
        let (now, still) = (self.now(), self.settings.motion.reduced);
        if still {
            opacity.jump(0.)
        } else {
            opacity.to(now, 0., GOES)
        }
        if let Some(node) = self.scene.node_mut(node) {
            node.opacity = Value::Own(opacity);
        }
        let gone: Time = rests_at(now, |time| opacity.is_settled(time));
        self.at(gone, move |state| {
            state.scene.remove(node);
            state.scene.remove_progress(left);
            state.redraw_all();
        });
        self.redraw_all();
    }
}
