//! Charge, battery wear and measured power over time.
use nd::{native::Role, prelude::*};
use nd_ui::canvas;

use crate::{
    View,
    battery_data::{Battery, Sample, State, local},
    prefs,
};

const DAY: i64 = 86_400;

fn estimate(seconds: u64) -> String {
    let minutes = seconds.div_ceil(60);
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} hr"),
        (h, m) => format!("{h} hr {m} min"),
    }
}

fn status(b: &Battery) -> String {
    match (b.state, b.seconds.filter(|s| *s > 0)) {
        (State::Charging, Some(s)) => format!("{} until full", estimate(s)),
        (State::Discharging, Some(s)) => format!("{} remaining", estimate(s)),
        (State::Charging, _) => "Charging".into(),
        (State::Discharging, _) => "On battery".into(),
        (State::Full, _) => "Fully charged".into(),
        (State::PluggedIn, _) => "Plugged in · Not charging".into(),
        (State::Empty, _) => "Battery empty".into(),
        (State::Unknown, _) => "Battery level".into(),
    }
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
}

fn summary(b: &Battery, green: Hsla, narrow: bool, cx: &App) -> AnyElement {
    let level = b.charge.clamp(0., 100.) as f32;
    let ink = cx.theme().text.secondary;
    let fill = if level <= 15. && b.state == State::Discharging { rgb(0xe54940).into() } else { green };
    let icon = canvas(move |_, p, _| {
        p.stroke_rect(rect(1., 1., 60., 31.), px(7.), px(2.), ink);
        p.fill_rounded_rect(rect(63., 12., 3., 9.), px(1.5), ink);
        if level > 0. {
            p.fill_rounded_rect(rect(5., 5., 52. * level / 100., 23.), px(3.), fill);
        }
    })
    .id("battery-gauge")
    .w(px(67.))
    .h(px(33.))
    .flex_none();
    let mut detail = status(b);
    if let Some(w) = b.watts.filter(|w| *w > 0.) {
        detail.push_str(&format!(" · {w:.1} W"));
    }
    let percent = format!("{level:.0}%");
    let info = v_flex()
        .flex_1()
        .child(text(percent.clone()).text_size(px(26.)).font_weight(FontWeight::BOLD))
        .child(text(detail.clone()).text_size(px(13.)).text_color(ink));
    h_flex()
        .role(Role::Group, format!("{percent}, {detail}"))
        .items_center()
        .gap(px(if narrow { 12. } else { 18. }))
        .px(px(18.))
        .py(px(16.))
        .child(icon)
        .child(info)
        .into_any_element()
}

// A bar represents the mean of the samples in that interval. Empty intervals stay blank.
fn bars(samples: &[Sample], now: i64, span: i64, count: usize) -> Vec<Option<(f32, bool)>> {
    let mut bins = vec![(0., 0_u32, false); count];
    for s in samples {
        let age = now - s.at;
        if !(0..span).contains(&age) {
            continue;
        }
        let bin = &mut bins[count - 1 - (age * count as i64 / span) as usize];
        bin.0 += s.value;
        bin.1 += 1;
        bin.2 |= s.charging;
    }
    bins.into_iter().map(|(sum, n, charging)| (n > 0).then(|| ((sum / f64::from(n)) as f32, charging))).collect()
}

fn graph(b: &Battery, span: i64, narrow: bool, charge: bool, color: Hsla, cx: &App) -> AnyElement {
    let (label, samples, unit) = if charge {
        ("Battery Level", &b.charge_history, "%")
    } else {
        ("Power Draw and Charging", &b.rate_history, " W")
    };
    let values = bars(samples, b.now, span, if narrow { 36 } else { 72 });
    let peak = values.iter().flatten().map(|v| v.0).fold(0., f32::max);
    let limit = if charge { 100. } else { (peak / 4.).ceil().max(1.) * 4. };
    let ink = cx.theme().text.secondary;
    let line = cx.theme().separator;
    let title = text(label).text_size(px(14.)).font_weight(FontWeight::BOLD);
    let mut group = v_flex().w_full().gap(px(8.)).child(title);
    if values.iter().all(Option::is_none) {
        return group.child(text("No readings for this period").text_color(ink)).into_any_element();
    }
    let plot = canvas(move |bounds, p, _| {
        let w = bounds.size.width.as_f32();
        for y in [0., 36., 72.] {
            p.fill_rect(rect(0., y, w, 1.), line);
        }
        let step = w / values.len() as f32;
        for (i, sample) in values.iter().enumerate() {
            let Some((value, charging)) = sample else { continue };
            let height = (value / limit * 72.).clamp(1., 72.);
            let x = i as f32 * step;
            let width = (step - 1.5).max(1.);
            p.fill_rounded_rect(rect(x, 72. - height, width, height), px(1.5), color);
            if *charging && charge {
                p.fill_rect(rect(x, 76., step, 3.), color);
            }
        }
    })
    .id(label)
    .w_full()
    .h(px(80.));
    let tick = |s: String| text(s).text_size(px(11.)).text_color(ink);
    let mut labels = h_flex().justify_between().w_full();
    let divisions = if narrow {
        2
    } else if span == DAY {
        4
    } else {
        5
    };
    for i in (0..=divisions).rev() {
        labels = labels.child(tick(if i == 0 {
            "Now".into()
        } else {
            local(b.now - span * i / divisions, if span == DAY { "%H:%M" } else { "%b %d" })
        }));
    }
    let axis = v_flex()
        .w(px(48.))
        .h(px(88.))
        .justify_between()
        .children([limit, limit / 2., 0.].map(|v| tick(format!("{v:.0}{unit}"))));
    let graph = v_flex().flex_1().min_w_0().pt(px(7.)).child(plot).child(labels);
    group = group
        .role(Role::Group, format!("{label}, peak {peak:.1}{unit}"))
        .child(h_flex().items_start().gap(px(8.)).child(graph).child(axis));
    group.into_any_element()
}

pub fn groups(b: &Battery, range: usize, narrow: bool, cx: &Context<View>) -> Vec<prefs::Group> {
    let green: Hsla = rgb(if cx.theme().is_dark() { 0x41d775 } else { 0x22ae56 }).into();
    let blue: Hsla = rgb(if cx.theme().is_dark() { 0x56acff } else { 0x2785e6 }).into();
    let mut rows = vec![summary(b, green, narrow, cx)];
    let metric = |id: &'static str, name: &'static str, value: String| {
        prefs::row(id.to_owned(), name).control(text(value).text_color(cx.theme().text.secondary)).build(cx)
    };
    if let Some(h) = b.health {
        rows.push(metric("battery-health", "Battery Health", format!("{h:.0}% maximum capacity")));
    }
    if let Some(c) = b.cycles {
        rows.push(metric("battery-cycles", "Cycle Count", c.to_string()));
    }
    let period = segmented("battery-period", ["Last 24 Hours", "Last 10 Days"])
        .selected(range)
        .label("Battery history")
        .on_change(cx.listener(|view, change: &SelectChanged, _, cx| {
            view.battery_range = change.index;
            cx.notify();
        }));
    let span = if range == 0 { DAY } else { 10 * DAY };
    let mut history = v_flex()
        .w_full()
        .p(px(16.))
        .gap(px(16.))
        .child(h_flex().justify_center().child(period))
        .child(graph(b, span, narrow, true, green, cx));
    if b.charge_history.iter().any(|s| s.charging && s.at > b.now - span) {
        history = history.child(
            h_flex()
                .items_center()
                .gap(px(6.))
                .child(div().w(px(14.)).h(px(3.)).bg(green))
                .child(text("Charging").text_size(px(12.)).text_color(cx.theme().text.secondary)),
        );
    }
    history = history.child(graph(b, span, narrow, false, blue, cx));
    vec![prefs::group(None).rows(rows), prefs::group(None).rows([history.into_any_element()])]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_preserves_gaps_and_excludes_other_periods() {
        let sample = |at, value, charging| Sample { at, value, charging };
        let readings = [
            sample(0, 90., false),
            sample(1, 70., false),
            sample(8, 40., false),
            sample(10, 50., true),
            sample(11, 99., true),
        ];
        assert_eq!(bars(&readings, 10, 10, 5), [Some((70., false)), None, None, Some((40., false)), Some((50., true))]);
        assert_eq!(bars(&readings, 10, 10, 1), [Some((160. / 3., true))]);
    }

    #[test]
    fn estimates_round_up_to_whole_minutes() {
        assert_eq!(estimate(19), "1 min");
        assert_eq!(estimate(3600), "1 hr");
        assert_eq!(estimate(3680), "1 hr 2 min");
    }
}
