//! A small switch under the Bluetooth row and the expanded page in the same popup.

use super::super::headphones::{self, Drag};
use super::*;
use dwerg_services::{
    headphones::{Headset, Level as Charge, Noise},
    machine::{
        bluetooth::Device,
        power::{Battery, Flow},
    },
};
use dwerg_ui::gpui::{Asset, ImageCacheError, RenderImage, img, svg};
use image::Frame;
use std::{path::Path, sync::Arc};

fn product(model: &str, part: &str) -> Option<image::RgbaImage> {
    if model.is_empty() || !model.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
        return None;
    }
    let root = crate::quick::PRODUCTS.get().map_or(Path::new("/usr/share/dwerg/earbuds"), |dir| dir.as_path());
    let path = root.join(format!("{model}_{part}.webp"));
    let pixels = image::open(path).ok()?.into_rgba8();
    if pixels.width() <= 16 || pixels.height() <= 16 {
        return None;
    }
    Some(pixels)
}

/// The panel uses the product photo's outline, without its soft drop shadow.
pub(crate) struct Silhouette;

impl Asset for Silhouette {
    type Source = (String, bool);
    type Output = Result<Arc<RenderImage>, ImageCacheError>;

    #[allow(clippy::manual_async_fn, reason = "the worker future must not borrow App")]
    fn load((model, white): Self::Source, _: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        async move {
            let photo = product(&model, "duo").or_else(|| product(&model, "whole"));
            let pixels = photo
                .and_then(|p| mask(p, white))
                .ok_or_else(|| ImageCacheError::Asset(format!("no artwork for {model}").into()))?;
            Ok(Arc::new(RenderImage::new(vec![Frame::new(pixels)])))
        }
    }
}

fn mask(mut photo: image::RgbaImage, white: bool) -> Option<image::RgbaImage> {
    let (mut left, mut top) = photo.dimensions();
    let (mut right, mut bottom) = (0, 0);
    let ink = if white { 255 } else { 0 };
    for (x, y, pixel) in photo.enumerate_pixels_mut() {
        let opaque = pixel[3] >= 128;
        *pixel = image::Rgba([ink, ink, ink, if opaque { 255 } else { 0 }]);
        if opaque {
            left = left.min(x);
            top = top.min(y);
            right = right.max(x + 1);
            bottom = bottom.max(y + 1);
        }
    }
    let (w, h) = (right.checked_sub(left)?, bottom.checked_sub(top)?);
    let side = w.max(h);
    let mut square = image::RgbaImage::from_pixel(side, side, image::Rgba([ink, ink, ink, 0]));
    let crop = image::imageops::crop_imm(&photo, left, top, w, h);
    image::imageops::replace(&mut square, &*crop, i64::from((side - w) / 2), i64::from((side - h) / 2));
    Some(image::imageops::resize(&square, 64, 64, image::imageops::FilterType::Lanczos3))
}

/// A model's pictures are read together off the frame thread. All include an 8 px shadow.
pub(in crate::quick) struct Art {
    row: Option<Arc<RenderImage>>,
    parts: Vec<Option<Arc<RenderImage>>>,
}

impl Asset for Art {
    type Source = String;
    type Output = Arc<Art>;

    #[allow(clippy::manual_async_fn, reason = "the worker future is static and must not borrow App")]
    fn load(model: String, _: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        async move {
            let read = |part: &str| {
                let mut pixels = product(&model, part)?;
                pixels.pixels_mut().for_each(|pixel| pixel.0.swap(0, 2));
                Some(Arc::new(RenderImage::new(vec![Frame::new(pixels)])))
            };
            if let Some(whole) = read("whole") {
                return Arc::new(Self { row: Some(whole.clone()), parts: vec![Some(whole)] });
            }
            Arc::new(Self { row: read("duo"), parts: ["left", "right", "case"].map(read).to_vec() })
        }
    }
}

fn symbol(mode: Noise) -> &'static [u8] {
    match mode {
        Noise::Transparency => include_bytes!("transparency.svg"),
        Noise::Off => include_bytes!("off.svg"),
        Noise::Adaptive => include_bytes!("adaptive.svg"),
        Noise::Cancelling => include_bytes!("nc.svg"),
    }
}

fn dimensions(image: &RenderImage) -> (f32, f32) {
    let size = image.size(0);
    (size.width.0 as f32, size.height.0 as f32)
}

fn centre(place: Div) -> Div {
    place.flex().items_center().justify_center()
}

fn fallback(side: Pixels, ink: Hsla) -> AnyElement {
    glyph(Glyph::symbolic(Icon::Volume2, "audio-headphones-symbolic"), side, ink, STROKE)
}

impl Art {
    pub(in crate::quick) const THUMBNAIL_WIDTH: f32 = 44.;

    pub(in crate::quick) fn thumbnail(art: Option<&Self>, style: &Style, ink: Hsla) -> Div {
        let image = match art.and_then(|art| art.row.as_ref()) {
            Some(image) => {
                let (w, h) = dimensions(image);
                let scale = (Self::THUMBNAIL_WIDTH / w).min(38. / h);
                img(image.clone()).w(style.em(w * scale)).h(style.em(h * scale)).into_any_element()
            }
            None => fallback(style.em(28.), ink),
        };
        centre(div()).w(style.em(Self::THUMBNAIL_WIDTH)).flex_none().child(image)
    }
}

impl Draw<'_, '_> {
    pub(super) fn headset_row(
        &self,
        row: &Row,
        set: &Headset,
        room: Room,
        place: Bounds<Pixels>,
        order: usize,
    ) -> AnyElement {
        let detail = headphones::summary(set, row.detail.as_ref());
        let label = words::with(&row.label, &detail);
        let key = Key::Row(row.does.number());
        let button = self.button(key, order, label, room, place, self.em(ROW_RADIUS), |held| self.paint.row(held));
        let shell = self.style.shell;
        let art = self.quick.headphones.art.get(&set.model);
        let picture = Art::thumbnail(art.map(Arc::as_ref), self.style, shell.text_second);
        let mut lines = div().min_w_0().flex_1();
        if self.style.is_rtl() {
            lines = lines.text_right();
        }
        let title = self.style.text(div().truncate(), Type::Title).child(all_of(&row.label));
        let subtitle = self.style.text(div().truncate().text_color(shell.text_second), Type::Caption).child(detail);
        let body = self
            .style
            .row()
            .size_full()
            .gap(self.em(12.))
            .px(self.em(6.))
            .text_color(shell.text)
            .child(picture)
            .child(lines.child(title).child(subtitle))
            .child(self.glyph(self.chevron(), 16., shell.text_second));
        button.child(body).into_any_element()
    }

    /// The icons under the thumb are clipped to it, including while it crosses a boundary.
    pub(super) fn noise(
        &self,
        set: &Headset,
        room: Room,
        track: Bounds<Pixels>,
        order: usize,
        small: bool,
        all: &mut Vec<AnyElement>,
    ) {
        let shell = self.style.shell;
        let pad = self.em(4.);
        let width = track.size.width - pad * 2.;
        let height = track.size.height - pad * 2.;
        let step = width / set.modes.len() as f32;
        let side = self.em(if small { 20. } else { 24. });
        let live = headphones::available(set);
        let chosen = set.pending.or(set.mode);
        let icons = |ink| {
            let mut row = self.style.row().w(width).h(height);
            for &mode in &set.modes {
                row = row
                    .child(centre(div()).w(step).h(height).child(svg().data(symbol(mode)).size(side).text_color(ink)));
            }
            row
        };
        let base = if small { shell.track } else { shell.control[0] };
        let mut bar =
            self.place(room, track).rounded_full().bg(base).child(
                div().absolute().left(pad).top(pad).opacity(if live { 1. } else { 0.4 }).child(icons(shell.text)),
            );
        if live && let Some(at) = self.quick.headphones.positions.get(&set.path) {
            let index = if self.style.is_rtl() { set.modes.len() as f32 - 1. - at } else { *at };
            let x = step * index;
            let thumb = div()
                .absolute()
                .top(pad)
                .left(pad + x)
                .w(step)
                .h(height)
                .rounded_full()
                .overflow_hidden()
                .bg(shell.accent[0])
                .child(div().absolute().left(-x).child(icons(shell.on_accent)));
            bar = bar.child(thumb);
        }
        // The gaps and disabled choices are still inside the Bluetooth menu.
        all.push(bar.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).into_any_element());

        let rows = headphones::modes(set);
        for (i, &mode) in set.modes.iter().enumerate() {
            let x = track.left() + pad + step * i as f32;
            let chosen = chosen == Some(mode);
            if !small {
                let label = Bounds { origin: point(x, track.bottom() + self.em(8.)), size: size(step, self.em(15.)) };
                let (ink, ty) =
                    if chosen && live { (shell.text, Type::Number) } else { (shell.text_second, Type::Caption) };
                let name = match (mode, set.modes.len()) {
                    (Noise::Cancelling, 4..) => "Cancelling",
                    _ => headphones::name(mode),
                };
                all.push(
                    self.style
                        .text(self.place(room, label), ty)
                        .text_color(ink)
                        .text_center()
                        .child(name)
                        .into_any_element(),
                );
            }
            if let Some(row) = rows.get(i) {
                let key = Key::Row(row.does.number());
                let bounds = Bounds { origin: point(x, track.top() + pad), size: size(step, height) };
                let segment = self
                    .button(key, order + i, row.label.clone(), room, bounds, height / 2., |held| self.paint.flat(held));
                let step = if self.style.is_rtl() { -step } else { step };
                let set = set.clone();
                all.push(
                    segment
                        .role(Name::RadioButton)
                        .aria_toggled(chosen.into())
                        .on_mouse_down(
                            MouseButton::Left,
                            self.cx.listener(move |quick, event: &MouseDownEvent, _, cx| {
                                quick.headphones.drag = Some(Drag::begin(&set, i, event.position.x, step));
                                cx.notify();
                            }),
                        )
                        .into_any_element(),
                );
            }
        }
    }

    /// Keep a drag even if the pointer leaves the switch. No device request goes out before release.
    pub(in crate::quick) fn noise_events(&self) -> AnyElement {
        let quick = self.cx.entity();
        canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                let moved = quick.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if !phase.capture() || moved.read(cx).headphones.drag.is_none() {
                        return;
                    }
                    moved.update(cx, |quick, cx| {
                        if event.pressed_button == Some(MouseButton::Left) {
                            if let Some(drag) = &mut quick.headphones.drag {
                                drag.move_to(event.position.x);
                            }
                        } else {
                            quick.headphones.drag = None;
                        }
                        cx.notify();
                    });
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase.capture() && event.button == MouseButton::Left && quick.read(cx).headphones.drag.is_some()
                    {
                        quick.update(cx, |quick, cx| quick.drop_noise(cx));
                    }
                });
            },
        )
        .absolute()
        .size_0()
        .into_any_element()
    }

    /// The cover for a headset stands on the same baseline as each of the two buds and their case.
    fn floor(&self, set: &Headset, room: Room, top: Pixels) -> Div {
        let whole = self.quick.headphones.art.get(&set.model);
        let mut stage = self
            .place(room, Bounds { origin: point(self.em(AROUND), top), size: size(self.em(INSIDE), self.em(124.)) });
        let Some(art) = whole.filter(|art| art.parts.iter().any(Option::is_some)) else {
            return centre(stage).child(fallback(self.em(96.), self.style.shell.text_second));
        };
        let single = art.parts.len() == 1;
        let mut scale = if single { 1_f32 } else { 0.5 };
        for (i, picture) in art.parts.iter().enumerate() {
            if let Some(pic) = picture {
                let (w, h) = dimensions(pic);
                let wide = if single || i == 2 { 150. } else { 84. };
                scale = scale.min(wide / (w - 16.)).min(124. / (h - 16.));
            }
        }
        for (i, picture) in art.parts.iter().enumerate() {
            let Some(picture) = picture else { continue };
            let (w, h) = dimensions(picture);
            let x = if single { 182. } else { [48., 144., 278.][i] };
            let rect = Bounds {
                origin: point(self.em(x - w * scale / 2.), self.em(124. - (h - 8.) * scale)),
                size: size(self.em(w * scale), self.em(h * scale)),
            };
            let charging = !single && i < 2 && [set.left, set.right][i].is_some_and(|level| level.charging);
            let opacity = if !charging {
                1.
            } else if self.style.is_dark() {
                0.45
            } else {
                0.6
            };
            stage = stage
                .child(at(rect, self.em(INSIDE), self.style).opacity(opacity).child(img(picture.clone()).size_full()));
        }
        stage
    }

    fn reading(&self, charge: Option<Charge>, caption: &'static str, x: f32, top: Pixels) -> Div {
        let shell = self.style.shell;
        let battery = charge.map(|level| {
            let flow = if level.charging { Flow::In(None) } else { Flow::Out(None) };
            let icon = battery_icon(Battery { charge: level.percent, flow });
            let ink = if !level.charging && level.percent <= 20 { shell.look.danger } else { shell.text };
            let row = self
                .style
                .row()
                .gap(self.em(6.))
                .text_color(ink)
                .child(self.glyph(icon, 16., ink))
                .child(words::percent(level.percent));
            self.style.text(row, Type::Title)
        });
        let label = if !caption.is_empty() && charge.is_some_and(|level| level.charging) {
            format!("{caption}, charging")
        } else {
            caption.to_owned()
        };
        let width = if caption == "Case" { 166. } else { 108. };
        let rect =
            Bounds { origin: point(self.em(AROUND + x - width / 2.), top), size: size(self.em(width), self.em(36.)) };
        at(rect, self.em(WIDE), self.style)
            .flex()
            .flex_col()
            .items_center()
            .child(centre(div()).h(self.em(19.)).children(battery))
            .child(self.style.text(div().text_color(shell.text_second), Type::Caption).child(label))
    }

    pub(in crate::quick) fn headphones(&self, device: &Device, set: &Headset) -> Vec<AnyElement> {
        let mut all = Vec::new();
        let shell = self.style.shell;
        let room = Room { wide: self.em(WIDE), from: point(px(0.), px(0.)) };
        let button = |x, key, order, label: &'static str, icon| {
            let bounds =
                Bounds { origin: point(self.em(x), self.em(AROUND)), size: size(self.em(ROUND), self.em(ROUND)) };
            self.button(key, order, label.into(), room, bounds, self.em(ROUND / 2.), |held| {
                self.paint.tile(false, held)
            })
            .flex()
            .items_center()
            .justify_center()
            .child(self.glyph(icon, 16., shell.text))
            .into_any_element()
        };
        let back = if self.style.is_rtl() { Glyph::of(Icon::ChevronRight) } else { Glyph::of(Icon::ChevronLeft) };
        all.push(button(AROUND, Key::HeadphonesBack, 0, "Back to Bluetooth", back));
        if self.quick.has_settings {
            all.push(button(
                WIDE - AROUND - ROUND,
                Key::HeadphonesSettings,
                1,
                "Headphones Settings",
                Glyph::symbolic(Icon::Settings, "emblem-system-symbolic"),
            ));
        }
        let title = Bounds {
            origin: point(self.em(AROUND + 50.), self.em(AROUND)),
            size: size(self.em(INSIDE - 100.), self.em(ROUND)),
        };
        let title = centre(self.place(room, title))
            .text_color(shell.text)
            .child(div().min_w_0().truncate().child(all_of(device.label())));
        all.push(self.style.text(title, Type::Title).into_any_element());
        let floor = self.em(AROUND + ROUND + 12.);
        all.push(self.floor(set, room, floor).into_any_element());
        let top = floor + self.em(124. + 12.);
        if set.single.is_some() || (set.left.is_none() && set.right.is_none() && set.case.is_none()) {
            let charge = set.single.or_else(|| {
                device.battery.map(|battery| Charge { percent: battery.as_percent().round() as u8, charging: false })
            });
            all.push(self.reading(charge, "", 182., top).into_any_element());
        } else {
            for (charge, label, x) in [(set.left, "Left", 48.), (set.right, "Right", 144.), (set.case, "Case", 278.)] {
                all.push(self.reading(charge, label, x, top).into_any_element());
            }
        }
        let mut next = top + self.em(36.);
        if !set.modes.is_empty() {
            let track = Bounds {
                origin: point(self.em(AROUND), next + self.em(18.)),
                size: size(self.em(INSIDE), self.em(56.)),
            };
            self.noise(set, room, track, 2, false, &mut all);
            next = track.bottom() + self.em(8. + 15.);
        }
        if let Some(why) = self.quick.headset_line(device, set) {
            let label = Bounds {
                origin: point(self.em(AROUND), next + self.em(14.)),
                size: size(self.em(INSIDE), self.em(15.)),
            };
            all.push(
                self.style
                    .text(self.place(room, label), Type::Caption)
                    .text_color(shell.text_second)
                    .text_center()
                    .child(why)
                    .into_any_element(),
            );
            next += self.em(29.);
        }
        let rect =
            Bounds { origin: point(self.em(AROUND), next + self.em(18.)), size: size(self.em(INSIDE), self.em(ROUND)) };
        let action = if device.connected { "Disconnect" } else { "Connect" };
        let end = self.button(Key::Disconnect, 8, action.into(), room, rect, self.em(ROUND / 2.), |held| {
            self.paint.tile(false, held)
        });
        all.push(
            self.style
                .text(end, Type::Title)
                .flex()
                .items_center()
                .justify_center()
                .text_color(shell.text)
                .child(action)
                .into_any_element(),
        );
        all
    }
}

#[test]
fn panel_silhouettes_use_the_product_outline_in_both_inks() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/earbuds");
    for file in ["airpods_pro_3_duo.webp", "airpods_max_1_silver_whole.webp", "b201_black_duo.webp"] {
        let photo = image::open(root.join(file)).unwrap().into_rgba8();
        let dark = mask(photo.clone(), false).unwrap();
        let light = mask(photo, true).unwrap();
        assert_eq!(dark.dimensions(), (64, 64));
        assert!(dark.pixels().any(|p| p[3] == 255));
        assert!(dark.pixels().any(|p| p[3] == 0));
        for (a, b) in dark.pixels().zip(light.pixels()) {
            assert_eq!(a[3], b[3]);
            assert_eq!(&a.0[..3], &[0; 3]);
            assert_eq!(&b.0[..3], &[255; 3]);
        }
    }
}
