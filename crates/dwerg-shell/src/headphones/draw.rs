use super::{Battery, Line, Picture, View};
use crate::{look::Look, quick::draw::Art, surface::viewport, words};
use dwerg_ui::{
    gpui::{
        Context, Div, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels, Render, Role, SharedString,
        StatefulInteractiveElement, Styled, Window, canvas, div, img, px, rgb, size,
    },
    style::{Style, Type},
};
use nd_adwaita::{Glyph, button::STROKE, glyph};
use nd_icons::Icon;

impl Picture {
    fn announcement(&self) -> String {
        let set = &self.set;
        if let Line::Low(battery) = self.line {
            let (part, level) = match battery {
                Battery::Left => ("Left earbud", set.left),
                Battery::Right => ("Right earbud", set.right),
                Battery::Both => {
                    if let (Some(left), Some(right)) = (set.left, set.right) {
                        return format!("Left earbud {}%, right earbud {}%", left.percent, right.percent);
                    }
                    ("Earbuds", None)
                }
                Battery::Single => ("Headphones", set.single),
            };
            if let Some(level) = level {
                return format!("{part} {}%", level.percent);
            }
        }
        let mut line = format!("{} {}", self.name, self.line.text().to_lowercase());
        for (part, level) in [("left ", set.left), ("right ", set.right), ("", set.single)] {
            if let Some(level) = level {
                line.push_str(&format!(", {part}{}%", level.percent));
            }
        }
        line
    }

    fn floor(&self, art: Option<&Art>, style: &Style, window: &Window) -> (Div, Pixels) {
        let set = &self.set;
        let em = |n| style.em(n);
        let white: Hsla = rgb(0xffffff).into();
        let mut floor = style.row().gap(em(16.)).flex_none();
        let mut width = px(0.);
        let photos = art.map(|a| a.parts.as_slice()).unwrap_or_default();
        let single = photos.len() == 1 || photos.is_empty() && set.left.is_none() && set.right.is_none();
        let tallest = photos.iter().flatten().map(|pic| pic.size(0).height.0 as f32 - 16.).fold(1., f32::max);
        let scale = (62. / tallest).min(if single { 1. } else { 1.3 / 4. });
        let count = if single {
            1
        } else if set.case.is_some() {
            3
        } else {
            2
        };
        for index in 0..count {
            let level = if single { set.single } else { [set.left, set.right, set.case][index] };
            let number = level.map(|b| words::percent(b.percent)).unwrap_or_default();
            let critical = level.is_some_and(|b| b.percent <= 20 && !b.charging);
            let ink = if critical { rgb(0xff938c).into() } else { white };
            let photo = photos.get(index).and_then(Option::as_ref);
            let wide = photo.map_or(em(62.), |pic| em((pic.size(0).width.0 as f32 - 16.) * scale));
            let wide = wide.max(style.text_width(&number, Type::Number, window));
            width += wide + if index == 0 { px(0.) } else { em(16.) };
            let mut item = div().relative().w(wide).h(em(62.));
            if let Some(photo) = photo {
                let dimensions = photo.size(0);
                let w = em(dimensions.width.0 as f32 * scale);
                let h = em(dimensions.height.0 as f32 * scale);
                let dim = !single && index < 2 && level.is_some_and(|b| b.charging);
                item = item.child(
                    img(photo.clone())
                        .absolute()
                        .w(w)
                        .h(h)
                        .left((wide - w) / 2.)
                        .bottom(-em(8. * scale))
                        .opacity(if dim { 0.45 } else { 1. }),
                );
            } else if !single {
                item = style
                    .text(item.flex().items_end().justify_center(), Type::Caption)
                    .child(["Left", "Right", "Case"][index]);
            } else {
                item = item.child(glyph(
                    Glyph::symbolic(Icon::Volume2, "audio-headphones-symbolic"),
                    em(62.),
                    white,
                    STROKE,
                ));
            }
            let label = style.text(div().text_color(ink), Type::Number).child(number);
            floor = floor.child(div().flex().flex_col().items_center().gap(em(6.)).child(item).child(label));
        }
        (floor, width)
    }
}

impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).desktop.on(window);
        let em = |n| style.em(n);
        let root = style.row().id("headphone-moment").size_full();
        let Some(surface) = self.surface.clone().filter(|_| self.visible) else { return root };
        let picture = &self.picture;
        let art = if picture.set.model.is_empty() {
            None
        } else {
            let Some(art) = window.use_asset::<Art>(&picture.set.model, cx) else { return root };
            Some(art)
        };
        let bare =
            art.is_none() && picture.set.single.is_none() && picture.set.left.is_none() && picture.set.right.is_none();
        let (floor, width) = if bare { (div(), px(0.)) } else { picture.floor(art.as_deref(), &style, window) };
        let name: SharedString = picture.name.clone().into();
        let button = style.text_width(&"Connect".into(), Type::Title, window) + em(30.);
        let line = picture.line;
        let minimum = if line.button() || line == Line::Connecting {
            button.max(style.text_width(&"Connecting…".into(), Type::Body, window))
        } else {
            style.text_width(&line.text().into(), Type::Body, window)
        };
        let who = style.text_width(&name, Type::Title, window).min(em(170.)).max(minimum);
        let wanted = width + who + em(if bare { 48. } else { 72. });
        let total = *self.reserved.get_or_insert(wanted);
        let room = viewport(size(total, em(118.)));
        if surface.asked() != room {
            window.defer(cx, move |window, _| {
                surface.fit(window, room);
            });
            return root;
        }
        if window.viewport_size() != room {
            return root;
        }
        let white: Hsla = rgb(0xffffff).into();
        let second: Hsla = rgb(0xc2c2c4).into();
        let mut text = div()
            .flex()
            .flex_col()
            .items_start()
            .min_w_0()
            .flex_1()
            .child(style.text(div().w_full().truncate(), Type::Title).child(name));
        if line == Line::Failed {
            text =
                text.child(style.text(div().text_color(second).whitespace_nowrap(), Type::Caption).child(line.text()));
        }
        if line.button() {
            let connect = div()
                .id("connect-buds")
                .role(Role::Button)
                .aria_label("Connect")
                .mt(em(9.))
                .w(button)
                .h(em(32.))
                .rounded(em(16.))
                .flex()
                .items_center()
                .justify_center()
                .bg(white.opacity(0.13))
                .hover(move |d| d.bg(white.opacity(0.2)))
                .active(move |d| d.bg(white.opacity(0.27)))
                .on_click(cx.listener(|view, _, _, cx| {
                    cx.stop_propagation();
                    view.click(true, cx);
                }));
            text = text.child(style.text(connect, Type::Title).child("Connect"));
        } else {
            text = text.child(style.text(div().text_color(second).whitespace_nowrap(), Type::Body).child(line.text()));
        }
        let view = cx.entity();
        let radius = em(36.);
        let open = canvas(
            |_, _, _| {},
            move |_, (), _, cx| {
                view.update(cx, |view, _| {
                    if std::mem::take(&mut view.opens) {
                        surface.role().set_radius(radius.into());
                        surface.role().open();
                    }
                });
            },
        )
        .absolute()
        .size_0();
        root.role(Role::Status)
            .aria_label(picture.announcement())
            .bg(rgb(0x2e2e33))
            .text_color(white)
            .gap(em(24.))
            .px(em(24.))
            .rounded(em(36.))
            .on_hover(cx.listener(|view, held, _, cx| {
                view.held = *held;
                view.expire(1, cx);
            }))
            .on_click(cx.listener(|view, _, _, cx| view.click(false, cx)))
            .children((!bare).then_some(floor))
            .child(
                div()
                    .absolute()
                    .size_full()
                    .left_0()
                    .top_0()
                    .rounded(radius)
                    .border_1()
                    .border_color(white.opacity(0.06)),
            )
            .child(text)
            .child(open)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dwerg_services::headphones::{Headset, Level};

    #[test]
    fn headphone_status_names_both_buds_when_they_cross_together() {
        let level = |percent| Some(Level { percent, charging: false });
        let picture = Picture {
            set: Headset { left: level(20), right: level(19), ..Default::default() },
            name: "AirPods Pro".into(),
            line: Line::Low(Battery::Both),
        };
        assert_eq!(picture.announcement(), "Left earbud 20%, right earbud 19%");
    }

    #[test]
    fn headphone_status_reads_the_buds_and_the_lowest_one() {
        let level = |percent| Some(Level { percent, charging: false });
        let mut picture = Picture {
            set: Headset { left: level(82), right: level(79), case: level(64), ..Default::default() },
            name: "AirPods Pro".into(),
            line: Line::Connected,
        };
        assert_eq!(picture.announcement(), "AirPods Pro connected, left 82%, right 79%");
        picture.line = Line::Low(Battery::Left);
        picture.set.left = level(9);
        assert_eq!(picture.announcement(), "Left earbud 9%");
        picture.line = Line::Low(Battery::Right);
        picture.set.right = level(20);
        assert_eq!(picture.announcement(), "Right earbud 20%");
    }

    #[test]
    fn headphone_panel_and_lock_hide_every_state_and_quiet_allows_only_low() {
        for line in [Line::Offer, Line::Connecting, Line::Connected, Line::Failed, Line::Low(Battery::Left)] {
            assert!(!line.allowed(true, false, false));
            assert!(!line.allowed(false, true, false));
            assert_eq!(line.allowed(false, false, true), matches!(line, Line::Low(_)));
            assert!(line.allowed(false, false, false));
        }
    }
}
