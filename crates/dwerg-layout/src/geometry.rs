/// A position in logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    /// To the right.
    pub x: f64,
    /// Down.
    pub y: f64,
}

/// A width and a height in logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    /// Never negative.
    pub width: f64,
    /// Never negative.
    pub height: f64,
}

/// A rectangle in logical pixels, not snapped to anything.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    /// Left edge.
    pub x: f64,
    /// Upper edge.
    pub y: f64,
    /// Never negative.
    pub width: f64,
    /// Never negative.
    pub height: f64,
}

/// Distances from the four edges of a rectangle, inwards.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Insets {
    /// From the upper edge.
    pub top: f64,
    /// From the right edge.
    pub right: f64,
    /// From the lower edge.
    pub bottom: f64,
    /// From the left edge.
    pub left: f64,
}

impl Point {
    /// From its two coordinates.
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

impl Size {
    /// From its two lengths.
    pub const fn new(width: f64, height: f64) -> Self {
        Self { width, height }
    }
}

impl Rect {
    /// From its upper left corner and its size.
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self { x, y, width, height }
    }

    /// Its size.
    pub const fn size(self) -> Size {
        Size::new(self.width, self.height)
    }

    /// The middle.
    pub fn center(self) -> Point {
        Point::new(self.x + self.width / 2., self.y + self.height / 2.)
    }

    /// The rectangle of that size with the same middle.
    pub fn centered(self, size: Size) -> Self {
        let middle = self.center();
        Self::new(middle.x - size.width / 2., middle.y - size.height / 2., size.width, size.height)
    }

    /// Whether the point is inside. The right and lower edges are not.
    pub fn contains(self, point: Point) -> bool {
        point.x >= self.x && point.y >= self.y && point.x < self.x + self.width && point.y < self.y + self.height
    }

    /// Smaller by the insets, down to nothing.
    pub fn inset(self, by: Insets) -> Self {
        Self::new(
            self.x + by.left,
            self.y + by.top,
            (self.width - by.left - by.right).max(0.),
            (self.height - by.top - by.bottom).max(0.),
        )
    }
}
