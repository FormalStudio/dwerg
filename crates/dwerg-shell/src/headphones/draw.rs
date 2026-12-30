use super::{Battery, Line, Picture, View};
use crate::{
    look::Look,
    osd,
    quick::{draw::Art, tiles::battery_icon},
    words,
};
use dwerg_services::{
    headphones::Level,
    machine::power::{Battery as Power, Flow},
};
use dwerg_ui::{
    gpui::{
        Context, InteractiveElement, IntoElement, ParentElement, Render, Role, StatefulInteractiveElement, Styled,
        Window, canvas, div, rgb,
    },
    style::Type,
};
use nd_adwaita::{button::STROKE, glyph};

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

    fn level(&self) -> Option<Level> {
        let set = &self.set;
        match self.line {
            Line::Low(Battery::Left) => set.left,
            Line::Low(Battery::Right) => set.right,
            Line::Low(Battery::Single) => set.single,
            _ => [set.left, set.right, set.single].into_iter().flatten().min_by_key(|level| level.percent),
        }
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
        let room = osd::whole(&style);
        if surface.asked() != room {
            window.defer(cx, move |window, _| {
                surface.fit(window, room);
            });
            return root;
        }
        if window.viewport_size() != room {
            return root;
        }
        let ink = style.shell.on_osd;
        let line = picture.line;
        let mut detail = style.row().gap(em(16.)).text_color(ink.opacity(0.72));
        let level = picture.level();
        if line != Line::Offer || level.is_none() {
            let status = if line == Line::Offer { "Nearby" } else { line.text() };
            let step = if line.button() { Type::Caption } else { Type::Body };
            detail = detail.child(style.text(div().min_w_0().truncate(), step).child(status));
        }
        if let Some(level) = level.filter(|_| line != Line::Failed) {
            let flow = if level.charging { Flow::In(None) } else { Flow::Out(None) };
            let icon = battery_icon(Power { charge: level.percent, flow });
            let colour = if level.percent <= 20 && !level.charging { rgb(0xff938c).into() } else { ink };
            let reading = style
                .row()
                .flex_none()
                .gap(em(6.))
                .text_color(colour)
                .child(glyph(icon, em(16.), colour, STROKE))
                .child(words::percent(level.percent));
            detail = detail.child(style.text(reading, Type::Title));
        }
        let mut text = div().min_w_0().flex_1();
        if style.is_rtl() {
            text = text.text_right();
        }
        let text = text.child(style.text(div().truncate(), Type::Title).child(picture.name.clone())).child(detail);
        let connect = line.button().then(|| {
            let button = div()
                .id("connect-buds")
                .role(Role::Button)
                .aria_label("Connect")
                .flex_none()
                .w(em(80.))
                .h(em(36.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(ink.opacity(0.13))
                .hover(move |d| d.bg(ink.opacity(0.2)))
                .active(move |d| d.bg(ink.opacity(0.27)))
                .on_click(cx.listener(|view, _, _, cx| {
                    cx.stop_propagation();
                    view.click(true, cx);
                }));
            style.text(button, Type::Title).child("Connect")
        });
        let view = cx.entity();
        let radius = room.height / 2.;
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
            .bg(style.shell.osd)
            .text_color(ink)
            .gap(em(8.))
            .px(em(10.))
            .rounded(radius)
            .on_hover(cx.listener(|view, held, _, cx| {
                view.held = *held;
                view.expire(1, cx);
            }))
            .on_click(cx.listener(|view, _, _, cx| view.click(false, cx)))
            .child(Art::thumbnail(art.as_deref(), &style, ink))
            .child(
                div()
                    .absolute()
                    .size_full()
                    .left_0()
                    .top_0()
                    .rounded(radius)
                    .border_1()
                    .border_color(ink.opacity(0.02)),
            )
            .child(text)
            .children(connect)
            .child(open)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dwerg_services::headphones::Headset;

    #[test]
    fn headphone_charge_follows_the_warning_or_the_lower_bud_and_ignores_the_case() {
        let level = |percent| Some(Level { percent, charging: false });
        let mut picture = Picture {
            set: Headset { left: level(20), right: level(12), case: level(5), ..Default::default() },
            name: "AirPods Pro".into(),
            line: Line::Connected,
        };
        assert_eq!(picture.level(), level(12));
        picture.line = Line::Low(Battery::Left);
        assert_eq!(picture.level(), level(20));
        picture.line = Line::Connected;
        picture.set.left = None;
        assert_eq!(picture.level(), level(12));
        picture.set.right = None;
        assert_eq!(picture.level(), None);
        picture.set.single = level(76);
        assert_eq!(picture.level(), level(76));
    }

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
