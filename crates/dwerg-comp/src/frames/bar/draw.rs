//! The pictures on a title bar: its title and the icons of its buttons.

use std::cell::RefCell;

use cosmic_text::FontSystem;
use dwerg_settings::{Button, TitleBar};
use nd_icons::Icon;
use resvg::{
    tiny_skia::{FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform},
    usvg::{Options, Tree},
};

use super::{ICON, rgb};
use crate::desktop::{Pixels, Text, write};

/// More of a title is never seen.
const LONGEST: usize = 500;

thread_local! {
    /// The fonts of the system, which take longer to find than a title to draw. Of the worker, and only when there is a bar.
    static FONTS: RefCell<FontSystem> = RefCell::new(FontSystem::new());
}

/// An icon by its name in a theme, and what stands in for it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Sign(&'static str, Icon);

impl Sign {
    pub fn of(button: Button, maximized: bool) -> Self {
        match button {
            Button::Close => Self("window-close-symbolic", Icon::X),
            Button::Minimise => Self("window-minimize-symbolic", Icon::Minus),
            Button::Maximise if maximized => Self("window-restore-symbolic", Icon::Minimize),
            Button::Maximise => Self("window-maximize-symbolic", Icon::Maximize),
        }
    }

    /// How much each pixel of it is covered.
    fn draw(self, side: u32) -> Option<Pixmap> {
        let mut picture = Pixmap::new(side, side)?;
        let file = nd_icons::symbolic(self.1, Some(self.0), ICON as u32, 1);
        if let Some(tree) = file.and_then(|(_, file)| Tree::from_data(&file, &Options::default()).ok()) {
            let (width, height) = (tree.size().width(), tree.size().height());
            let fits = Transform::from_scale(side as f32 / width, side as f32 / height);
            resvg::render(&tree, fits, &mut picture.as_mut());
            return Some(picture);
        }
        let shape = self.1.shape()?;
        let fits = Transform::from_scale(side as f32 / shape.size, side as f32 / shape.size);
        let line = Stroke {
            width: nd_icons::STROKE,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        for path in shape.paths {
            let mut lines = PathBuilder::new();
            for seg in path.segs {
                match *seg {
                    nd_icons::Seg::Move(x, y) => lines.move_to(x, y),
                    nd_icons::Seg::Line(x, y) => lines.line_to(x, y),
                    nd_icons::Seg::Cubic(ax, ay, bx, by, x, y) => lines.cubic_to(ax, ay, bx, by, x, y),
                    nd_icons::Seg::Close => lines.close(),
                }
            }
            let lines = lines.finish()?;
            if path.filled {
                picture.fill_path(&lines, &Paint::default(), FillRule::Winding, fits, None);
            } else {
                picture.stroke_path(&lines, &Paint::default(), &line, fits, None);
            }
        }
        Some(picture)
    }
}

/// What is drawn on a title bar.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Face {
    pub title: String,
    /// How wide the title can be.
    pub room: f64,
    /// The height of its line.
    pub line: f64,
    /// Of the display.
    pub scale: f64,
    pub signs: Vec<Sign>,
    /// The icon theme.
    pub theme: String,
    pub look: TitleBar,
}

impl Face {
    /// Whether this is the same picture as another one, when the title is this wide with all of it.
    pub fn is_like(&self, other: &Self, long: Option<f64>) -> bool {
        let long = long.unwrap_or(f64::INFINITY);
        self.room.min(long) == other.room.min(long) && Self { room: self.room, ..other.clone() } == *self
    }

    /// How wide the title is with all of it, and the pictures: the title and the icons.
    pub fn draw(&self) -> (f64, Vec<Pixels>) {
        let ([red, green, blue], scale) = (rgb(&self.look.ink), self.scale as f32);
        let ink = |cover: u8| {
            let cover = f32::from(cover) * self.look.ink_opacity;
            let part = |part: u8| (f32::from(part) * cover / 255.).round() as u8;
            [part(red), part(green), part(blue), cover.round() as u8]
        };
        let words: String = self.title.chars().take(LONGEST).map(|c| if c.is_control() { ' ' } else { c }).collect();
        let text = Text {
            words: &words,
            size: (self.look.text_size as f32 * scale, self.line as f32 * scale),
            bold: true,
            widest: self.room as f32 * scale,
            one_line: true,
        };
        let (long, mut title) = FONTS.with_borrow_mut(|fonts| write(fonts, &text));
        title.data.as_chunks_mut::<4>().0.iter_mut().for_each(|pixel| *pixel = ink(pixel[3]));
        nd_icons::set_desktop_theme(&self.theme);
        let side = (ICON as f32 * scale).round().max(1.) as u32;
        let icons = self.signs.iter().map(|sign| {
            let covers = sign.draw(side);
            let data = covers.map(|picture| picture.pixels().iter().flat_map(|pixel| ink(pixel.alpha())).collect());
            Pixels { size: (side, side), data: data.unwrap_or_else(|| vec![0; (side * side * 4) as usize]) }
        });
        ((f64::from(long) / self.scale).ceil(), std::iter::once(title).chain(icons).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dwerg_settings::Settings;

    fn face(title: &str, room: f64) -> Face {
        let look = Settings::default().title_bar();
        let signs = vec![Sign::of(Button::Close, false)];
        Face { title: title.into(), room, line: 18., scale: 2., signs, theme: "Adwaita".into(), look }
    }

    #[test]
    fn a_title_that_does_not_fit_ends_in_its_room() {
        let (long, pictures) = face("A title that is far too long for its window", 120.).draw();
        assert!(long > 250., "{long}");
        assert!(pictures[0].size.0 <= 240, "{:?}", pictures[0].size);
        let (long, pictures) = face("Focused", 400.).draw();
        assert_eq!((long, pictures.len(), pictures[1].size), (62., 2, (32, 32)));
    }

    #[test]
    fn a_window_that_gets_wider_has_its_title_drawn_again_only_when_that_did_not_fit() {
        assert!(face("a", 100.).is_like(&face("a", 200.), Some(60.)));
        assert!(!face("a", 100.).is_like(&face("a", 200.), Some(160.)));
        assert!(!face("a", 100.).is_like(&face("b", 100.), Some(60.)));
    }

    #[test]
    fn a_theme_without_the_icons_has_them_all_the_same() {
        for button in [Button::Close, Button::Minimise, Button::Maximise] {
            let Sign(_, stands_in) = Sign::of(button, false);
            let picture = Sign("no-such-icon-at-all", stands_in).draw(32).unwrap();
            assert!(picture.pixels().iter().any(|pixel| pixel.alpha() > 200), "{button:?}");
        }
    }
}
