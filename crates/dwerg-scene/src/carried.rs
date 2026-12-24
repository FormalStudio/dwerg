use dwerg_layout::{Point, Rect, Size};

use crate::{Color, Content, Node, NodeId, Scene, Shadow};

/// Of the circle with the count.
const COUNT: f64 = 23.;

/// What a hand carries: up to three sheets, their shadows and a count, drawn as one picture that is on no whole pixels.
///
/// It has no motion of its own. Whoever moves it puts it where it is for each frame, and lengths are those of the parent.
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
        let all = Node { group: true, snap: false, ..Node::new(Rect::default(), Content::None) };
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

    /// Puts a sheet somewhere: its middle, its size as a share of its own, its height over the surface from 0 to 1, and
    /// how far it is from its place in the stack. Only the first one has a wide shadow, until the others are apart.
    pub fn place(&self, scene: &mut Scene, sheet: usize, middle: Point, scale: f64, height: f64, apart: f64) {
        let (Some(id), Some((size, radius))) = (self.sheets.get(sheet), self.sizes.get(sheet)) else { return };
        let Some(node) = scene.node_mut(*id) else { return };
        let size = Size::new(size.width * scale, size.height * scale);
        node.rect = Rect::new(middle.x, middle.y, 0., 0.).centered(size).into();
        node.radius = (radius * scale).into();
        let h = height.max(0.);
        let near = h.min(0.25) * 4.;
        let own = if sheet == 0 { 1. } else { ((apart - 12.) / 60.).clamp(0., 1.) };
        let dark = |share: f64| Color { a: self.shadow * share as f32, ..Color::default() };
        let wide = Shadow { offset: 3. + 15. * h, blur: 6. + 24. * h, spread: -3. * h, color: dark(near * own) };
        let close = Shadow { offset: 0.8 + h, blur: 2.4 + 3.2 * h, spread: 0., color: dark(0.62 * near) };
        node.shadows = [close, wide].into_iter().filter(|s| s.color.a > 0.002).map(Into::into).collect();
    }

    /// Takes away a sheet whose place has the real thing now.
    pub fn land(&self, scene: &mut Scene, sheet: usize) {
        if let Some(node) = self.sheets.get(sheet).and_then(|id| scene.node_mut(*id)) {
            node.visible = false;
        }
    }

    /// The opacity of all of it as one picture, and how much of the count is there, both from 0 to 1. After
    /// [`place`](Self::place), since the count is on the first sheet's corner.
    pub fn show(&self, scene: &mut Scene, opacity: f64, count: f64) {
        if let Some(node) = scene.node_mut(self.node) {
            node.opacity = opacity.into();
        }
        let first = self.sheets.first().and_then(|id| scene.node(*id));
        let Some((sheet, on)) = first.map(|node| (node.rect.at_rest(), node.visible)) else { return };
        let Some(id) = self.count else { return };
        let side = COUNT * (0.4 + 0.6 * count) * count.min(1.);
        let corner = Rect::new(sheet.x + sheet.width - 3., sheet.y + 3., 0., 0.);
        if let Some(node) = scene.node_mut(id) {
            node.visible = on && count > 0.02;
            node.rect = corner.centered(Size::new(side, side)).into();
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
