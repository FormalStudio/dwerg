use dwerg_anim::{Carry, Sheet, Time};
use dwerg_layout::{Rect, Size};

use crate::{Color, Content, Node, NodeId, Scene, Shadow, Snap};

/// Of the circle with the count.
const COUNT: f64 = 23.;

/// What a hand carries: up to three sheets, their shadows and a count, drawn as one picture that is on no whole pixels.
///
/// It is where a [`Carry`] says, whose points are the parent's. [`follow`](Self::follow) it before each frame.
#[derive(Debug)]
pub struct Carried {
    node: NodeId,
    /// The one in front first.
    sheets: Vec<NodeId>,
    sizes: Vec<(Size, f64)>,
    count: Option<NodeId>,
    /// How dark the shadows are.
    shadow: f32,
}

impl Carried {
    /// Puts sheets with these sizes and corners in front of what is in the parent, the pressed one first, and as many
    /// as are given. `count` is the colour of the circle and the picture of the number on it, 23 by 23. `shadow` is how
    /// dark the shadows are, from 0 to 1. None without a parent.
    pub fn new(
        scene: &mut Scene,
        parent: NodeId,
        sheets: Vec<(Size, f64, Content)>,
        count: Option<(Color, Content)>,
        shadow: f32,
    ) -> Option<Self> {
        let all = Node { group: true, snap: Snap::Off, ..Node::new(Rect::default(), Content::None) };
        let node = scene.insert(parent, all)?;
        let sizes = sheets.iter().map(|(size, radius, _)| (*size, *radius)).collect();
        let mut nodes = Vec::with_capacity(sheets.len());
        for (_, _, content) in sheets.into_iter().rev() {
            nodes.insert(0, scene.insert(node, Node::new(Rect::default(), content))?);
        }
        let count = count.and_then(|(color, number)| {
            let circle = Node { visible: false, ..Node::new(Rect::default(), Content::Color(color.into())) };
            let circle = scene.insert(node, circle)?;
            scene.insert(circle, Node::new(Rect::default(), number))?;
            Some(circle)
        });
        Some(Self { node, sheets: nodes, sizes, count, shadow })
    }

    /// The node of all of it.
    pub fn node(&self) -> NodeId {
        self.node
    }

    /// Puts all of it where the carry has it at a moment. A sheet that has landed is gone, since the real thing is there.
    pub fn follow(&self, scene: &mut Scene, carry: &Carry, time: Time) {
        if let Some(node) = scene.node_mut(self.node) {
            node.opacity = carry.opacity(time).into();
        }
        for (i, (id, (size, radius))) in self.sheets.iter().zip(&self.sizes).enumerate() {
            let Some(node) = scene.node_mut(*id) else { continue };
            let sheet = carry.sheet(i, time);
            node.visible = !carry.has_landed(i, time);
            node.rect = around(sheet.x, sheet.y, size.width * sheet.scale, size.height * sheet.scale).into();
            node.radius = (radius * sheet.scale).into();
            node.shadows = self.shadows(i, sheet).into_iter().filter(|s| s.color.a > 0.002).map(Into::into).collect();
        }
        self.show_count(scene, carry.badge(time));
    }

    /// The close shadow and the wide one, which only the first sheet has until the others are away from it.
    fn shadows(&self, i: usize, Sheet { height, apart, .. }: Sheet) -> [Shadow; 2] {
        let h = height.max(0.);
        let near = h.min(0.25) * 4.;
        let own = if i == 0 { 1. } else { ((apart - 12.) / 60.).clamp(0., 1.) };
        let dark = |share: f64| Color { a: self.shadow * share as f32, ..Color::default() };
        [
            Shadow { offset: 0.8 + h, blur: 2.4 + 3.2 * h, spread: 0., color: dark(0.62 * near) },
            Shadow { offset: 3. + 15. * h, blur: 6. + 24. * h, spread: -3. * h, color: dark(near * own) },
        ]
    }

    /// `count` is how much of the circle is there, from 0 to 1. It sits on the first sheet's corner.
    fn show_count(&self, scene: &mut Scene, count: f64) {
        let first = self.sheets.first().and_then(|id| scene.node(*id));
        let Some((sheet, on)) = first.map(|node| (node.rect.at_rest(), node.visible)) else { return };
        let Some(id) = self.count else { return };
        let side = COUNT * (0.4 + 0.6 * count) * count.min(1.);
        if let Some(node) = scene.node_mut(id) {
            node.visible = on && count > 0.02;
            node.rect = around(sheet.x + sheet.width - 3., sheet.y + 3., side, side).into();
            node.radius = (side / 2.).into();
            let color = Color { a: 0.4 * count.min(1.) as f32, ..Color::default() };
            node.shadows = vec![Shadow { offset: 1.5, blur: 4.8, spread: -0.18 * side / 2., color }.into()];
        }
        let number = scene.children(id).first().copied();
        if let Some(node) = number.and_then(|id| scene.node_mut(id)) {
            node.rect = Rect::new(0., 0., side, side).into();
        }
    }

    /// Takes all of it away.
    pub fn remove(self, scene: &mut Scene) {
        scene.remove(self.node);
    }
}

fn around(x: f64, y: f64, width: f64, height: f64) -> Rect {
    Rect::new(x, y, 0., 0.).centered(Size::new(width, height))
}
