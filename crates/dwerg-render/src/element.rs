use dwerg_scene::{Paint, Quad, Rect};
use smithay::{
    backend::renderer::{
        Color32F, Texture,
        element::{Id, Kind, RenderElement, UnderlyingStorage},
        gles::{GlesError, GlesFrame, GlesRenderer},
        utils::{CommitCounter, OpaqueRegions},
    },
    utils::{Buffer, Physical, Point, Rectangle, Scale, Size, Transform, user_data::UserDataMap},
};

use crate::Picture;

/// One quad of a frame, as Smithay's damage tracker and `DrmCompositor` take it. Positions are in device pixels
/// already, so the scale Smithay passes in is not used.
#[derive(Debug)]
pub struct Element {
    id: Id,
    commit: CommitCounter,
    rect: Rectangle<i32, Physical>,
    source: Rectangle<f64, Buffer>,
    picture: Option<Picture>,
    color: Color32F,
    opacity: f32,
}

impl Element {
    pub(crate) fn new(id: Id, commit: CommitCounter, quad: &Quad, picture: Option<Picture>, color: Color32F) -> Self {
        let source = match (&quad.paint, &picture) {
            (Paint::Picture { source, .. }, Some(picture)) => buffer_rect(*source, picture),
            _ => Rectangle::from_size((1., 1.).into()),
        };
        Self { id, commit, rect: device_rect(quad.rect), source, picture, color, opacity: quad.opacity }
    }
}

/// The nearest whole pixels, so that two rectangles that share an edge still do.
fn device_rect(r: Rect) -> Rectangle<i32, Physical> {
    let start: Point<i32, Physical> = (r.x.round() as i32, r.y.round() as i32).into();
    let end: Point<i32, Physical> = ((r.x + r.width).round() as i32, (r.y + r.height).round() as i32).into();
    Rectangle::new(start, Size::from((end.x - start.x, end.y - start.y)))
}

fn buffer_rect(source: Rect, picture: &Picture) -> Rectangle<f64, Buffer> {
    let buffer = picture.texture.size().to_f64();
    let turned = picture.transform.invert().transform_size(buffer);
    let logical = picture.size.to_f64();
    let scale = Scale::from((turned.w / logical.w.max(1.), turned.h / logical.h.max(1.)));
    let rect = Rectangle::<f64, Buffer>::new(
        (source.x * scale.x, source.y * scale.y).into(),
        (source.width * scale.x, source.height * scale.y).into(),
    );
    picture.transform.transform_rect_in(rect, &turned)
}

impl smithay::backend::renderer::element::Element for Element {
    fn id(&self) -> &Id {
        &self.id
    }

    fn current_commit(&self) -> CommitCounter {
        self.commit
    }

    fn src(&self) -> Rectangle<f64, Buffer> {
        self.source
    }

    fn transform(&self) -> Transform {
        self.picture.as_ref().map_or(Transform::Normal, |picture| picture.transform)
    }

    fn geometry(&self, _: Scale<f64>) -> Rectangle<i32, Physical> {
        self.rect
    }

    fn opaque_regions(&self, _: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        let whole = self.picture.is_none() && self.color.a() >= 1.;
        if whole {
            OpaqueRegions::from_slice(&[Rectangle::from_size(self.rect.size)])
        } else {
            OpaqueRegions::default()
        }
    }

    fn alpha(&self) -> f32 {
        self.opacity
    }

    fn kind(&self) -> Kind {
        Kind::Unspecified
    }
}

impl RenderElement<GlesRenderer> for Element {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque: &[Rectangle<i32, Physical>],
        _: Option<&UserDataMap>,
    ) -> Result<(), GlesError> {
        match &self.picture {
            Some(picture) => {
                let texture = &picture.texture;
                frame.render_texture_from_to(
                    texture,
                    src,
                    dst,
                    damage,
                    opaque,
                    picture.transform,
                    self.opacity,
                    None,
                    &[],
                )
            }
            None => frame.draw_solid(dst, damage, self.color),
        }
    }

    fn underlying_storage(&self, _: &mut GlesRenderer) -> Option<UnderlyingStorage<'_>> {
        self.picture.as_ref()?.buffer.as_ref().map(UnderlyingStorage::Wayland)
    }
}
