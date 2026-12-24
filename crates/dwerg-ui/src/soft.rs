//! Content that scrolls out of sight without an edge: it fades to nothing, pixel by pixel, over whatever is behind it.

use nd_gpui::gpui::{
    AnyElement, App, AvailableSpace, Bounds, ContentMask, Element, ElementId, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, Window, point, px,
};

/// Fades what `make` makes at the left and the right edge of what clips it, over these widths. Where nothing is left to
/// scroll the width is 0. `make` is called for each line of pixels in the fade, so it is for one item and not for a list,
/// and what it makes takes no input.
pub fn soft(fades: [Pixels; 2], make: impl Fn() -> AnyElement + 'static) -> Soft {
    Soft { first: make(), fades, make: Box::new(make) }
}

/// See [`soft`].
pub struct Soft {
    first: AnyElement,
    fades: [Pixels; 2],
    make: Box<dyn Fn() -> AnyElement>,
}

/// The element once more, for a line of pixels in which this share of it is to be seen.
type Line = (Bounds<Pixels>, f32, AnyElement);

impl IntoElement for Soft {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for Soft {
    type RequestLayoutState = ();
    type PrepaintState = (Bounds<Pixels>, Vec<Line>);

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.first.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.first.prepaint(window, cx);
        let clip = window.content_mask().bounds;
        let step = px(1. / window.scale_factor());
        let mut lines = Vec::new();
        for (fade, left) in self.fades.into_iter().zip([true, false]) {
            for (from_edge, share) in shares(fade, step) {
                let x = if left { clip.left() + from_edge } else { clip.right() - from_edge - step };
                let line = Bounds::from_corners(point(x, clip.top()), point(x + step, clip.bottom()));
                if line.intersects(&bounds) {
                    let mut again = (self.make)();
                    again.prepaint_as_root(bounds.origin, bounds.size.map(AvailableSpace::Definite), window, cx);
                    lines.push((line, share, again));
                }
            }
        }
        let [left, right] = self.fades;
        let whole =
            Bounds::from_corners(point(clip.left() + left, clip.top()), point(clip.right() - right, clip.bottom()));
        (whole, lines)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        (whole, lines): &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_content_mask(Some(ContentMask { bounds: *whole }), |window| self.first.paint(window, cx));
        for (line, share, again) in lines {
            window.with_content_mask(Some(ContentMask { bounds: *line }), |window| {
                window.with_element_opacity(Some(*share), |window| again.paint(window, cx));
            });
        }
    }
}

/// For each line of pixels in a fade, how far from the edge it is and how much is to be seen there.
fn shares(fade: Pixels, step: Pixels) -> impl Iterator<Item = (Pixels, f32)> {
    let lines = (fade / step).round() as usize;
    (0..lines).map(move |line| {
        let t = (line as f32 + 0.5) / lines as f32;
        // Slow at both ends, so that neither the edge nor where the fade begins is a line.
        (step * line as f32, t * t * (3. - 2. * t))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fade_goes_from_nothing_to_all_and_covers_its_width() {
        let shares: Vec<_> = shares(px(20.), px(0.5)).collect();
        assert_eq!((shares.len(), shares[0].0, shares[39].0), (40, px(0.), px(19.5)));
        assert!(shares[0].1 < 0.01 && shares[39].1 > 0.99);
        assert!(shares.windows(2).all(|pair| pair[0].1 < pair[1].1 && pair[1].1 - pair[0].1 < 0.05));
        assert_eq!(super::shares(px(0.), px(1.)).count(), 0);
    }
}
