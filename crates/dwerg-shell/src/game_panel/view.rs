use super::{Panel, Row, Sample, chart};
use crate::look::Look;
use dwerg_ui::{
    gpui::{
        Bounds, Context, Div, FontFeatures, InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
        StatefulInteractiveElement, Styled, Window, canvas, div, fill, point, px, rgb, size,
    },
    style::{Style, Type},
};
use nd_adwaita::{Glyph, Pointer, button::STROKE, glyph, shell::ROW_RADIUS};
use nd_icons::Icon;

pub(super) const WIDTH: f32 = 584.;
const ROW: f32 = 48.;
const PLOT: f32 = chart::WIDTH - 48.;

pub(super) fn height(refresh: bool) -> f32 {
    44. + 38. + 8. + chart::HEIGHT + 6. + 38. + 8. + ROW * if refresh { 5. } else { 4. }
}

fn ms(us: u32) -> String {
    if us == 0 {
        return "None".into();
    }
    format!("{:.1} ms", us as f64 / 1000.)
}

fn labels(data: &[u8]) -> Vec<(usize, u32, usize, bool)> {
    let mut peaks: Vec<_> = data
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .filter_map(|(i, word)| {
            let peak = u32::from_ne_bytes(*word) & 0x3fffffff;
            (peak > 50_000).then_some((i, peak))
        })
        .collect();
    // In a dense run give the longest intervals space first, without covering an earlier label.
    peaks.sort_by_key(|&(_, peak)| std::cmp::Reverse(peak));
    let mut used = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    let mut labels = Vec::new();
    for (i, peak) in peaks {
        let at = PLOT * i as f32 / 300.;
        let width = if peak >= 1_000_000 { 80. } else { 66. };
        'place: for (row, spans) in used.iter_mut().enumerate() {
            for before in [false, true] {
                let left = if before { at - 3. - width } else { at + 5. };
                let right = left + width;
                if left >= 0. && right <= PLOT && spans.iter().all(|&(a, b)| b <= left || right <= a) {
                    spans.push((left, right));
                    labels.push((i, peak, row, before));
                    break 'place;
                }
            }
        }
    }
    labels
}

fn graph(style: &Style, sample: &Sample) -> Div {
    let normal = style.shell.accent[0];
    let warning = rgb(if style.is_dark() { 0xffbe6f } else { 0xc64600 });
    let marks = style.shell.text_second;
    let grid = style.shell.separator;
    let data = sample.graph.clone();
    let clipped = labels(&data).into_iter().map(|(index, peak, row, before)| {
        let at = PLOT * index as f32 / 300.;
        let label = style
            .text(div(), Type::Caption)
            .absolute()
            .top(style.em(5. + 17. * row as f32))
            .px(style.em(3.))
            .rounded(style.em(4.))
            .bg(style.shell.surface)
            .text_color(warning)
            .child(ms(peak));
        if before { label.right(style.em(PLOT - at + 3.)) } else { label.left(style.em(at + 5.)) }
    });
    let bars = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let step = bounds.size.width / 300.;
            let height = bounds.size.height - px(6.);
            let bottom = bounds.top() + height;
            let mut line = |x, y, w, h, ink| window.paint_quad(fill(Bounds::new(point(x, y), size(w, h)), ink));
            for n in [0., 0.5, 1.] {
                line(bounds.left(), bottom - height * n, bounds.size.width, px(1.), grid);
            }
            for (i, word) in data.as_chunks::<4>().0.iter().enumerate() {
                let peak = u32::from_ne_bytes(*word);
                let x = bounds.left() + step * i as f32;
                let h = height * ((peak & 0x3fffffff).min(50_000) as f32 / 50_000.);
                if h > px(0.) {
                    let ink = if peak & (1 << 30) != 0 { warning.into() } else { normal };
                    line(x, bottom - h, step.max(px(1.)), h, ink);
                }
                if peak & (1 << 31) != 0 {
                    line(x, bottom + px(3.), step, px(2.), marks);
                }
            }
        },
    )
    .size_full();
    let label = |text: &'static str| style.text(div(), Type::Caption).text_color(marks).child(text);
    let scale =
        div().flex().flex_col().justify_between().h_full().child(label("50 ms")).child(label("25")).child(label("0"));
    style
        .row()
        .flex_none()
        .gap(style.em(10.))
        .h(style.em(91.))
        .child(scale.w(style.em(38.)).flex_none())
        .child(div().relative().flex_1().h_full().py(style.em(6.)).child(bars).children(clipped))
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).desktop.on(window);
        let room = window.viewport_size();
        let wide = style.em(WIDTH);
        let high = style.em(height(self.refresh.unwrap_or(true)));
        if let Some(surface) = &self.surface {
            surface.fit(window, size(wide, high));
        }
        let style = style.fitted(wide, room.width.min(room.height * (wide / high)));
        let shell = &style.shell;
        let em = |v| style.em(v);
        let text = |step| style.text(div(), step);
        let action = |row: Row, id: usize, name: String| {
            let ring = (self.selected == row).then(|| shell.focus_ring(false, ROW_RADIUS));
            div()
                .id(("game-option", id))
                .role(Role::Button)
                .aria_label(SharedString::from(name))
                .relative()
                .children(ring)
                .on_click(cx.listener(move |panel, _, _, cx| panel.choose(row, 1, cx)))
        };
        let close = action(Row::Close, 10, "Close".into());
        let close = shell.round_button(close, Glyph::symbolic(Icon::X, "window-close-symbolic"), false, &Pointer::Own);
        let mut header = style
            .row()
            .flex_none()
            .h(em(38.))
            .gap(em(8.))
            .child(text(Type::Heading).min_w_0().flex_1().truncate().child(self.title.clone()));
        let waiting = self.notices.read(cx).waiting();
        if waiting > 0 {
            let label = format!("{waiting} waiting");
            let button = action(Row::Notices, 11, label.clone());
            header = header.child(
                shell
                    .menu_row(button, &Pointer::Own)
                    .child(glyph(
                        Glyph::symbolic(Icon::BellOff, "preferences-system-notifications-symbolic"),
                        em(16.),
                        shell.text,
                        STROKE,
                    ))
                    .child(label),
            );
        }
        if let Some(graph) = &self.graph {
            graph.fit(em);
        }
        let mut root = shell
            .quick_settings()
            .size_full()
            .p(em(22.))
            .child(header.child(close))
            .child(div().mt(em(8.)).h(em(chart::HEIGHT)).flex_none());
        let reset = action(Row::Reset, 12, "Reset profile".into());
        let label = if self.failed { "Couldn’t save profile" } else { "Game profile" };
        root = root.child(
            style
                .row()
                .mt(em(6.))
                .h(em(38.))
                .justify_between()
                .child(text(Type::Title).child(label))
                .child(shell.menu_row(reset, &Pointer::Own).child(text(Type::Body).child("Reset"))),
        );
        let mut group = div().flex().flex_col().bg(shell.card).rounded(em(16.)).p(em(4.));
        for (i, choice) in self.choices.iter().enumerate().filter(|(_, choice)| self.visible(choice)) {
            let name = choice.label;
            let value = choice.text();
            let button = action(choice.row, i, format!("{name}, {value}"));
            let chevron =
                glyph(Glyph::symbolic(Icon::ChevronRight, "pan-end-symbolic"), em(14.), shell.text_second, STROKE);
            let row = shell
                .menu_row(button, &Pointer::Own)
                .h(em(ROW))
                .flex_none()
                .py(px(0.))
                .child(text(Type::Body).flex_1().child(name))
                .child(text(Type::Body).text_color(shell.text_second).child(value))
                .child(chevron);
            group = group.child(row);
        }
        root.child(group)
    }
}

impl Render for chart::Chart {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).desktop.on(window);
        let width = style.em(chart::WIDTH);
        let style = style.fitted(width, window.viewport_size().width);
        let shell = &style.shell;
        let em = |v| style.em(v);
        let text = |step| style.text(div(), step);
        let caption = || text(Type::Caption).text_color(shell.text_second);
        let sample = &self.sample;
        let metric = |name: &'static str, value: String| {
            div().flex().flex_col().flex_1().gap(em(2.)).child(caption().child(name)).child(
                text(Type::Heading).font_features(FontFeatures(vec![("tnum".to_owned(), 1)].into())).child(value),
            )
        };
        let metrics = style
            .row()
            .flex_none()
            .h(em(54.))
            .child(metric("Frames/s", sample.fps.to_string()))
            .child(metric("Average", ms(sample.average)))
            .child(metric("Slowest 1%", ms(sample.p99)))
            .child(metric("Worst", ms(sample.worst)))
            .child(metric("Hitches", sample.hitches.to_string()));
        let display = if sample.reason == "Straight to the screen" {
            sample.reason.clone()
        } else {
            format!("Drawn by Dwerg · {}", sample.reason)
        };
        let click =
            (sample.click > 0).then(|| caption().child(format!("Click to picture · {} or more", ms(sample.click))));
        let on = |mask: u32| if sample.flags & mask != 0 { "on" } else { "off" };
        let states = format!("VRR {}    Tearing {}", on(2), on(4));
        let gpu = self.gpu.as_ref().map(|(name, memory)| {
            let text = memory.as_ref().map_or_else(|| name.clone(), |memory| format!("{name} · {memory}"));
            caption().min_w_0().flex_1().truncate().child(text)
        });
        div()
            .flex()
            .flex_col()
            .size_full()
            .text_color(shell.text)
            .child(
                style
                    .row()
                    .h(em(24.))
                    .justify_between()
                    .child(caption().child("Frame time · Last 30 s"))
                    .children(click),
            )
            .child(graph(&style, sample))
            .child(metrics)
            .child(style.row().h(em(24.)).child(text(Type::Body).truncate().child(display)))
            .child(style.row().h(em(22.)).justify_between().children(gpu).child(caption().child(states)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_cut_bar_has_its_own_label() {
        let mut peaks = [0u32; 300];
        peaks[0] = 50_000;
        peaks[82] = 0x40000000 | 60_000;
        peaks[299] = 0xc0000000 | 200_000;
        let data: Vec<_> = peaks.into_iter().flat_map(u32::to_ne_bytes).collect();
        assert_eq!(labels(&data), [(299, 200_000, 0, true), (82, 60_000, 0, false)]);
        assert_eq!(ms(0), "None");
    }
}
