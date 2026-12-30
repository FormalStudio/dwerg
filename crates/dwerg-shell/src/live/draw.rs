//! Four presentations, each small enough for its share of the bar.
use dwerg_services::live::{Entry, Kind, Progress, Rows, Source, State};
use dwerg_ui::{
    gpui::{
        Bounds, DisplayId, Div, FontFeatures, Hsla, ParentElement, Pixels, SharedString, Styled, canvas, div, point,
        px, white,
    },
    style::{Style, Type},
};
use nd_adwaita::{Glyph, button::STROKE, glyph, icon::arc};
use nd_icons::Icon;
use std::{
    f32::consts::{FRAC_PI_2, TAU},
    time::SystemTime,
};

#[derive(Clone, Default, PartialEq)]
pub(crate) struct Compact {
    pub title: SharedString,
    pub open: Option<DisplayId>,
    source: Option<Source>,
    label: String,
    reserve: f32,
    rings: Vec<Ring>,
    count: usize,
}

#[derive(Clone, Copy, PartialEq)]
struct Ring {
    kind: Kind,
    state: State,
    percent: Option<u8>,
}

fn symbol(kind: Kind, state: State) -> Glyph {
    match state {
        State::Done => Glyph::symbolic(Icon::Check, "object-select-symbolic"),
        State::Failed | State::Waiting => Glyph::symbolic(Icon::TriangleAlert, "dialog-warning-symbolic"),
        State::Paused => Glyph::symbolic(Icon::Pause, "media-playback-pause-symbolic"),
        _ => match kind {
            Kind::Task => Glyph::symbolic(Icon::Download, "folder-download-symbolic"),
            Kind::Timer => Glyph::symbolic(Icon::Clock, "alarm-symbolic"),
            Kind::Call => Glyph::symbolic(Icon::MicVocal, "call-start-symbolic"),
            Kind::Recording => Glyph::symbolic(Icon::Video, "media-record-symbolic"),
            Kind::Delivery => Glyph::symbolic(Icon::Archive, "package-x-generic-symbolic"),
        },
    }
}

fn ring(ring: Ring, side: Pixels, ink: Hsla, inside: Option<Div>) -> Div {
    let thickness = if side > px(24.) { px(2.5) } else { px(2.) };
    let share = if ring.state == State::Done { 1. } else { ring.percent.map_or(0.26, |p| p as f32 / 100.) };
    let layer = || div().absolute().inset_0().flex().items_center().justify_center();
    let ground = arc(side, 0., TAU, ink.opacity(0.25), thickness);
    let fill = arc(side, -FRAC_PI_2, TAU * share, ink, thickness);
    let sign = inside.unwrap_or_else(|| div().child(glyph(symbol(ring.kind, ring.state), side * 0.56, ink, STROKE)));
    div()
        .flex_none()
        .relative()
        .size(side)
        .child(layer().child(ground))
        .child(layer().child(fill))
        .child(layer().child(sign))
}

pub(super) fn measure(kind: Kind, state: State, progress: Progress, side: Pixels, ink: Hsla) -> Div {
    let percent = progress.fraction().map(|n| (n * 100.).round() as u8);
    ring(Ring { kind, state, percent }, side, ink, None)
}

pub(super) fn digits() -> FontFeatures {
    FontFeatures(vec![("tnum".to_owned(), 1)].into())
}

impl Compact {
    pub fn of(order: &[&Entry], wall: SystemTime, open: Option<DisplayId>) -> Self {
        let Some(first) = order.first() else { return Self::default() };
        let live = &first.live;
        let (label, reserve) = if live.state == State::Done {
            ("Done".into(), 48.)
        } else if live.state == State::Failed {
            ("Failed".into(), 54.)
        } else if !live.short.is_empty() {
            (live.short.clone(), 80.)
        } else {
            let width = match live.progress {
                Progress::Until(_) | Progress::Since(_) => 66.,
                Progress::Step(..) => 74.,
                Progress::Unknown => 0.,
                _ => 46.,
            };
            (live.progress.label(first.clock(wall)), width)
        };
        let rings = order
            .iter()
            .take(3)
            .map(|e| Ring {
                kind: e.live.kind,
                state: e.live.state,
                percent: e.live.progress.fraction().map(|n| (n * 100.).round() as u8),
            })
            .collect();
        Self {
            title: live.title.clone().into(),
            source: Some(live.source.clone()),
            open,
            label,
            reserve,
            rings,
            count: order.len(),
        }
    }

    fn target(&self) -> Option<(&Source, u8)> {
        let first = self.rings.first()?;
        if first.state == State::Done {
            return None;
        }
        Some((self.source.as_ref()?, first.percent?))
    }

    pub fn empty(&self) -> bool {
        self.count == 0
    }

    pub fn fit(&self, room: Pixels, style: &Style) -> u8 {
        if self.empty() {
            return 0;
        }
        let wide =
            |rings: usize| 34. + 24. * (rings.min(self.count) - 1) as f32 + if self.count > rings { 32. } else { 0. };
        if room >= style.em(wide(3) + self.reserve + 8.) {
            3
        } else if room >= style.em(wide(2) + 4.) {
            2
        } else if room >= style.em(36.) {
            1
        } else {
            0
        }
    }

    pub fn draw(&self, level: u8, style: &Style, ink: Hsla, position: Option<RingPosition>) -> Option<Div> {
        let first = *self.rings.first()?;
        if level == 0 {
            return None;
        }
        let size = style.em(20.).min(style.bar_height() - px(6.));
        let badge = (level == 1 && self.count > 1)
            .then(|| div().text_size(style.em(10.)).line_height(style.em(12.)).child(self.count.to_string()));
        let mut leading = first;
        let position = position.filter(|_| style.time().is_some() && self.target().is_some());
        if position.is_some() {
            leading.percent = Some(0);
        }
        let mut face = ring(leading, size, ink, badge);
        if let Some(position) = position {
            face = face.child(
                canvas(move |bounds, _, _| position.set(Some(bounds)), |_, (), _, _| {})
                    .absolute()
                    .inset_0()
                    .size_full(),
            );
        }
        let mut line = style.row().gap(style.em(4.)).px(style.em(5.)).font_features(digits()).child(face);
        if level == 3 && !self.label.is_empty() {
            line = line.child(div().w(style.em(self.reserve)).truncate().text_center().child(self.label.clone()));
        }
        let visible = usize::from(level);
        for other in self.rings.iter().take(visible).skip(1) {
            line = line.child(ring(*other, size, ink, None));
        }
        if level > 1 && self.count > visible {
            line = line.child(div().child(format!("+{}", self.count - visible)));
        }
        Some(line)
    }
}

pub(crate) fn lock_rows(rows: &Rows, room: Pixels, style: &Style) -> Option<Div> {
    if rows.rows.is_empty() || room < style.em(68.) {
        return None;
    }
    let now = SystemTime::now();
    let count = rows.rows.len().min(((room - style.em(26.)) / style.em(62.)).floor().max(1.) as usize);
    let more = rows.more + rows.rows.len() - count;
    let lines = rows.rows.iter().take(count).map(|row| {
        let text = style.text(div().truncate(), Type::Title).child(row.title.clone());
        let sub = (!row.detail.is_empty()).then(|| {
            style.text(div().truncate(), Type::Caption).text_color(white().opacity(0.8)).child(row.detail.clone())
        });
        let labels = div().flex().flex_col().flex_1().min_w_0().child(text).children(sub);
        let value = style
            .text(div().font_features(digits()), Type::Number)
            .child(row.progress.label(row.paused.unwrap_or(now)));
        style
            .row()
            .w_full()
            .h(style.em(56.))
            .px(style.em(16.))
            .rounded(style.em(16.))
            .gap(style.em(12.))
            .bg(dwerg_ui::gpui::black().opacity(0.55))
            .child(measure(row.kind, State::Running, row.progress, style.em(30.), white()))
            .child(labels)
            .child(value)
    });
    let count =
        (more > 0 && room >= style.em(88.)).then(|| style.text(div(), Type::Number).child(format!("{more} more")));
    Some(
        div()
            .flex()
            .flex_col()
            .items_center()
            .w(style.em(396.))
            .max_w_full()
            .gap(style.em(6.))
            .children(lines)
            .children(count),
    )
}

struct Title(SharedString);

impl dwerg_ui::gpui::Render for Title {
    fn render(
        &mut self,
        window: &mut dwerg_ui::gpui::Window,
        cx: &mut dwerg_ui::gpui::Context<Self>,
    ) -> impl dwerg_ui::gpui::IntoElement {
        use dwerg_ui::gpui::{InteractiveElement, Role, StatefulInteractiveElement};
        let style = crate::look::Look::of(cx).desktop.on(window);
        style
            .label(Type::Body)
            .id("live-title")
            .role(Role::Tooltip)
            .aria_label(self.0.clone())
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(self.0.clone())
    }
}

impl Compact {
    pub fn tooltip(
        &self,
        under: crate::popup::Under,
        height: Pixels,
        bottom: bool,
        cx: &mut dwerg_ui::gpui::App,
    ) -> Option<crate::surface::Surface> {
        use crate::surface::{Role, SurfaceOptions, open_surface};
        use dwerg_ui::gpui::{AppContext, Bounds, point, size};
        if self.title.is_empty() || self.open.is_some() {
            return None;
        }
        let (label, area) = under
            .bar
            .window()
            .update(cx, |_, window, cx| {
                let style = crate::look::Look::of(cx).desktop.on(window);
                let margin = style.em(6.);
                let width = window.viewport_size().width;
                let (label, wide) =
                    style.label_text(&self.title, Type::Body, style.em(360.).min(width - margin * 2.), window);
                let high = style.label_height();
                let x = under.rect.origin.x + (under.rect.size.width - wide) / 2.;
                let y = if bottom { -high - margin } else { height + margin };
                let origin = point(x.min(width - wide - margin).max(margin), y);
                (label, Bounds { origin, size: size(wide, high) })
            })
            .ok()?;
        let options = SurfaceOptions {
            role: Role::BarItem,
            name: "live-title".into(),
            display: Some(under.display),
            size: area.size,
        };
        let surface = open_surface(
            cx,
            options,
            |_, _| {},
            move |window, cx| {
                window.set_input_region(Some(&[]));
                cx.new(|_| Title(label))
            },
        )
        .ok()?;
        surface.set_anchor(&under.bar, area);
        Some(surface)
    }
}

pub(crate) type RingPosition = std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>;

#[derive(Default)]
pub(crate) struct RingMotion(Option<(Source, u8)>);

impl RingMotion {
    pub fn place(
        &mut self,
        live: &Compact,
        position: &RingPosition,
        surface: &crate::surface::Surface,
        ink: Hsla,
        parts: &mut Vec<crate::parts::Part>,
    ) {
        use crate::parts::{Driver, Kind, Part, Stop};
        use dwerg_protocol::client::dwerg_surface_v1::Curve;
        let (Some(area), Some((source, percent))) = (position.get(), live.target()) else {
            self.0 = None;
            return;
        };
        // One track sweeps a round stroke. Its stops stay fixed even when a new value interrupts it.
        const TICKS: u32 = 64;
        let center = area.center();
        let radius = area.size.width / 2. - px(1.);
        let half = px(1.);
        for index in 0..TICKS {
            let angle = TAU * (index as f32 + 0.5) / TICKS as f32;
            let origin = center + point(radius * angle.sin() - half, -radius * angle.cos() - half);
            let area = Bounds::new(origin, dwerg_ui::gpui::size(half * 2., half * 2.));
            let stroke = Stop::solid(area, half, ink);
            parts.push(Part::new(
                Kind::Solid,
                Driver::Track,
                Default::default(),
                vec![(index, stroke.faint(0.)), (index + 1, stroke)],
            ));
        }
        if self.0.as_ref().is_some_and(|(key, value)| key == source && *value == percent) {
            return;
        }
        let duration = if self.0.as_ref().is_some_and(|(key, _)| key == source) { 160 } else { 0 };
        surface.role().set_track(0, f64::from(percent) * f64::from(TICKS) / 100., duration, Curve::EaseOutQuad);
        self.0 = Some((source.clone(), percent));
    }
}
