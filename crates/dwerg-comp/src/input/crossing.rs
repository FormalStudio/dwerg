//! Carry relative motion across the same physical point of two touching panel edges.
//! Absolute devices, client constraints and game locks have their own coordinates.

use dwerg_layout::{OutputId, Point, Rect};

use crate::State;

#[derive(Clone, Copy)]
struct Panel {
    rect: Rect,
    mm: (i32, i32),
}

impl State {
    fn panel_for_crossing(&self, id: OutputId) -> Option<Panel> {
        Some(Panel { rect: self.outputs.rect(id)?, mm: self.outputs.info(id)?.turned_millimetres() })
    }

    /// The part of the cursor beyond a seam must line up before its hotspot crosses.
    pub(crate) fn cursor_across(&self, source: OutputId, target: OutputId, at: Rect) -> Rect {
        let panels = self.panel_for_crossing(source).zip(self.panel_for_crossing(target));
        panels.map_or(at, |(a, b)| project_image(a, b, at))
    }

    pub(super) fn across_displays(&self, ids: &[OutputId], from: Point, to: Point) -> Option<(Point, Point)> {
        if ids.len() < 2 {
            return None;
        }
        let panels = ids.iter().copied().filter_map(|id| self.panel_for_crossing(id));
        let source = panels.clone().find(|p| p.rect.contains(from))?;
        if source.rect.contains(to) {
            return None;
        }
        transfer(source, panels, from, to)
    }
}

/// Return both the destination and the attempted motion for edge pressure.
fn transfer(source: Panel, targets: impl Iterator<Item = Panel>, from: Point, to: Point) -> Option<(Point, Point)> {
    let mut result = None;
    for target in targets {
        match cross(source, target, from, to) {
            Some(Crossing::Logical) => return None,
            Some(Crossing::Enter(at)) => {
                result = Some((super::hold::kept_in(&[target.rect], at, at), at));
            }
            Some(Crossing::Blocked) if result.is_none() => {
                result = Some((super::hold::kept_in(&[source.rect], from, to), to));
            }
            _ => {}
        }
    }
    result
}

#[derive(Debug, PartialEq)]
enum Crossing {
    Logical,
    Blocked,
    Enter(Point),
}

/// Test the point where motion crosses the edge before applying the rest of the delta.
fn cross(source: Panel, target: Panel, from: Point, to: Point) -> Option<Crossing> {
    let (a, b) = (source.rect, target.rect);
    let right = a.x + a.width == b.x && to.x >= b.x;
    let left = b.x + b.width == a.x && to.x < a.x;
    let down = a.y + a.height == b.y && to.y >= b.y;
    let up = b.y + b.height == a.y && to.y < a.y;
    let (start, end, len, other, mm, across, along) = if right || left {
        let edge = if right { b.x } else { a.x };
        let at = from.y + (to.y - from.y) * ((edge - from.x) / (to.x - from.x));
        (a.y, b.y, a.height, b.height, (source.mm.1, target.mm.1), at, to.y)
    } else if down || up {
        let edge = if down { b.y } else { a.y };
        let at = from.x + (to.x - from.x) * ((edge - from.y) / (to.y - from.y));
        (a.x, b.x, a.width, b.width, (source.mm.0, target.mm.0), at, to.x)
    } else {
        return None;
    };
    let (low, high) = (start.max(end), (start + len).min(end + other));
    if low >= high || across < start || across >= start + len {
        return None;
    }
    if source.mm.0 <= 0 || source.mm.1 <= 0 || target.mm.0 <= 0 || target.mm.1 <= 0 {
        return (low..high).contains(&across).then_some(Crossing::Logical);
    }
    let hit = aligned(start, end, len, other, mm, across);
    if !(end..end + other).contains(&hit) {
        return Some(Crossing::Blocked);
    }
    let at = hit + (along - across);
    Some(Crossing::Enter(if right || left { Point::new(to.x, at) } else { Point::new(at, to.y) }))
}

fn aligned(start: f64, end: f64, len: f64, other: f64, mm: (i32, i32), across: f64) -> f64 {
    let (low, high) = (start.max(end), (start + len).min(end + other));
    if low >= high || mm.0 <= 0 || mm.1 <= 0 {
        return across;
    }
    // Preserve top, middle or bottom alignment as arranged in Displays. Where
    // neither edge contains the other, anchor the middle of the shared part.
    let anchor = if len != other && (0. ..=1.).contains(&((end - start) / (len - other))) {
        start + len * ((end - start) / (len - other))
    } else {
        (low + high) / 2.
    };
    let ratio = (f64::from(mm.0) / len) / (f64::from(mm.1) / other);
    anchor + (across - anchor) * ratio
}

fn project_image(source: Panel, target: Panel, image: Rect) -> Rect {
    let a = project(source, target, Point::new(image.x, image.y));
    let b = project(source, target, Point::new(image.x + image.width, image.y + image.height));
    Rect::new(a.x, a.y, b.x - a.x, b.y - a.y)
}

fn project(source: Panel, target: Panel, mut at: Point) -> Point {
    let (a, b) = (source.rect, target.rect);
    if source.mm.0.min(source.mm.1).min(target.mm.0).min(target.mm.1) <= 0 {
        return at;
    }
    if a.x + a.width == b.x || b.x + b.width == a.x {
        at.y = aligned(a.y, b.y, a.height, b.height, (source.mm.1, target.mm.1), at.y);
    } else if a.y + a.height == b.y || b.y + b.height == a.y {
        at.x = aligned(a.x, b.x, a.width, b.width, (source.mm.0, target.mm.0), at.x);
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn g815_panels_cross_at_the_same_distance_from_the_top_in_both_directions() {
        let wide = Panel { rect: Rect::new(0., 0., 2560., 1440.), mm: (590, 330) };
        let tall = Panel { rect: Rect::new(2560., 0., 1920., 2160.), mm: (470, 520) };
        let (across, _) = transfer(wide, [tall].into_iter(), Point::new(2559., 720.), Point::new(2562., 720.)).unwrap();
        assert!((across.y * 520. / 2160. - 165.).abs() < 1e-6);
        let (back, _) = transfer(tall, [wide].into_iter(), across, Point::new(2559., across.y)).unwrap();
        assert!((back.y - 720.).abs() < 1e-6);
        let towards = |from, to| transfer(tall, [wide].into_iter(), from, to).unwrap();
        let (low, aimed) = towards(Point::new(2561., 1900.), Point::new(2559., 1900.));
        assert_eq!(low.x - aimed.x, 1.);
        let (diagonal, aimed) = towards(Point::new(2561., 1368.), Point::new(2551., 1378.));
        assert_eq!(diagonal, Point::new(2551., 1439.));
        assert!(aimed.y > diagonal.y);
    }

    #[test]
    fn an_unknown_lower_panel_keeps_its_logical_crossing() {
        let left = Panel { rect: Rect::new(0., 0., 1920., 2160.), mm: (470, 520) };
        let upper = Panel { rect: Rect::new(1920., 0., 1920., 1080.), mm: (480, 270) };
        let lower = Panel { rect: Rect::new(1920., 1080., 1920., 1080.), mm: (0, 0) };
        for targets in [[upper, lower], [lower, upper]] {
            assert_eq!(transfer(left, targets.into_iter(), Point::new(1919., 1700.), Point::new(1922., 1700.)), None);
        }
    }

    #[test]
    fn macbook_below_asus_preserves_physical_offsets_at_both_scales() {
        let asus = Panel { rect: Rect::new(0., 0., 2560., 1440.), mm: (597, 336) };
        let mac = Panel { rect: Rect::new(524., 1440., 1512., 982.), mm: (302, 196) };
        for offset in [-150., -100., 0., 100., 150.] {
            let x = 1280. + offset * 2560. / 597.;
            let (on_mac, _) = transfer(asus, [mac].into_iter(), Point::new(x, 1439.), Point::new(x, 1441.)).unwrap();
            let fragment = project(asus, mac, Point::new(x, 1435.));
            assert_eq!(fragment, Point::new(on_mac.x, 1435.));
            let image = project_image(asus, mac, Rect::new(x - 4., 1431., 24., 24.));
            let far = image.x + image.width - on_mac.x;
            assert!((far * 302. / 1512. - 20. * 597. / 2560.).abs() < 1e-6);
            assert_eq!((image.y, image.height), (1431., 24.));
            assert!(((on_mac.x - 1280.) * 302. / 1512. - offset).abs() < 1e-6);
            let (back, _) = transfer(mac, [asus].into_iter(), on_mac, Point::new(on_mac.x, 1439.)).unwrap();
            assert!((back.x - x).abs() < 1e-6);
        }
        let (edge, _) = transfer(asus, [mac].into_iter(), Point::new(600., 1439.), Point::new(600., 1441.)).unwrap();
        assert_eq!(edge.y, 1439.);
    }

    #[test]
    fn cursor_fragments_line_up_before_the_hotspot_changes_outputs() {
        let aoc = Panel { rect: Rect::new(2560., 0., 2560., 1440.), mm: (590, 334) };
        let lg = Panel { rect: Rect::new(5120., -432., 2048., 2304.), mm: (465, 523) };
        let from = Point::new(5115., 120.);
        let to = Point::new(5121., 120.);
        let (entered, _) = transfer(aoc, [lg].into_iter(), from, to).unwrap();
        assert_ne!(entered.y, from.y);
        assert_eq!(project(aoc, lg, from), Point::new(from.x, entered.y));
        assert!((project(lg, aoc, entered).y - from.y).abs() < 1e-6);
    }

    #[test]
    fn stacked_displays_keep_their_centres_and_unknown_sizes_use_logical_coordinates() {
        let top = Panel { rect: Rect::new(-200., -900., 1600., 900.), mm: (480, 270) };
        let bottom = Panel { rect: Rect::new(0., 0., 1200., 800.), mm: (300, 200) };
        let at = |panel| cross(top, panel, Point::new(900., -2.), Point::new(900., 1.));
        assert_eq!(at(bottom), Some(Crossing::Enter(Point::new(960., 1.))));
        assert_eq!(at(Panel { mm: (0, 0), ..bottom }), Some(Crossing::Logical));
        assert_eq!(at(Panel { rect: Rect::new(0., 10., 1200., 800.), ..bottom }), None);
    }
}
