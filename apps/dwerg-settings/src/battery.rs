//! Charge, battery wear and measured power over time.
use dwerg_services::{
    machine::Ask,
    power_care::{ChargeLimit, Hibernation, PowerCare, Profile},
};
use dwerg_settings::Origin;
use nd::{native::Role, prelude::*};
use nd_ui::canvas;
use toml::Value;

use crate::{
    Model, View,
    battery_data::{Battery, Sample, State, local},
    control::Now,
    prefs, row,
};

const DAY: i64 = 86_400;

pub const LIMIT: &str = "power.charge-limit";
const DELAY: &str = "power.hibernate-after";

#[derive(Default)]
pub(crate) struct Care {
    service: Option<PowerCare>,
    limit: Option<ChargeLimit>,
    pub sleep: Hibernation,
    pending: Vec<&'static str>,
    last: Option<u32>,
}

impl Care {
    pub fn supports(&self, key: &str) -> bool {
        match key {
            LIMIT => matches!(self.limit, Some(ChargeLimit::Any { .. } | ChargeLimit::Fixed { .. })),
            DELAY => self.sleep.after_suspend,
            _ => true,
        }
    }

    pub fn pending(&self, key: &str) -> bool {
        self.pending.contains(&key)
    }
}

impl Model {
    pub(crate) fn read_power(&mut self, cx: &mut Context<Self>) {
        let model = cx.weak_entity();
        nd::system::spawn(
            async {
                let service = PowerCare::of_machine().await.ok()?;
                Some((service.charge_limit().await, service.hibernation().await, service))
            },
            move |answer, cx| {
                if let Some((limit, sleep, service)) = answer {
                    let _ = model.update(cx, |model, cx| model.offer_power(Some(service), limit, sleep, cx));
                }
            },
        );
    }

    /// What this machine can do, and who changes it when the session does not do that alone.
    pub fn offer_power(
        &mut self,
        service: Option<PowerCare>,
        limit: ChargeLimit,
        sleep: Hibernation,
        cx: &mut Context<Self>,
    ) {
        self.care.service = service;
        self.care.limit = Some(limit);
        self.care.sleep = sleep;
        cx.notify();
    }

    // The session keeps these settings across boots. Ask first so a refused polkit prompt leaves the file alone.
    pub(crate) fn apply_power(&mut self, key: &str, value: Option<&Value>, cx: &mut Context<Self>) -> bool {
        let key = match key {
            LIMIT => LIMIT,
            DELAY => DELAY,
            _ => return false,
        };
        let Some(service) = self.care.service.clone().filter(|_| self.care.supports(key)) else { return false };
        if self.care.pending(key) {
            return true;
        }
        let Some(record) = dwerg_settings::records().iter().find(|r| r.key == key) else { return false };
        let target = value.or_else(|| self.beneath(record, key).1).and_then(Value::as_integer);
        let Some(target) = target.and_then(|number| u32::try_from(number).ok()) else { return false };
        let value = value.cloned();
        let model = cx.weak_entity();
        self.care.pending.push(key);
        cx.notify();
        nd::system::spawn(
            async move {
                if key == LIMIT {
                    service.set_charge_limit(target).await
                } else {
                    service.set_hibernate_after(target).await
                }
            },
            move |answer, cx| {
                let _ = model.update(cx, |model, cx| {
                    model.care.pending.retain(|pending| *pending != key);
                    if let Err(error) = answer {
                        model.power_refused(key, error.to_string(), value, cx);
                        return;
                    }
                    if key == LIMIT {
                        match &mut model.care.limit {
                            Some(ChargeLimit::Any { now }) => {
                                if *now < 100 {
                                    model.care.last = Some(*now);
                                }
                                *now = target;
                            }
                            Some(ChargeLimit::Fixed { on, .. }) => *on = target < 100,
                            _ => {}
                        }
                    }
                    model.write_value(key, value, cx);
                });
            },
        );
        true
    }
}

pub fn limit(mut row: prefs::Row, now: &Now<'_>, model: &Entity<Model>, cx: &App) -> AnyElement {
    let state = model.read(cx);
    let configured = (*state.origin(LIMIT) != Origin::Default)
        .then(|| now.value.and_then(Value::as_integer).map(|v| v as u32))
        .flatten();
    let (at, on, fixed) = match state.care.limit {
        Some(ChargeLimit::Fixed { at, on }) => (at, configured.map_or(on, |n| n < 100), true),
        Some(ChargeLimit::Any { now }) => {
            let level = configured.unwrap_or(now);
            let at = if level < 100 { level } else { state.care.last.unwrap_or(80) };
            (at.clamp(50, 99), level < 100, false)
        }
        _ => return div().into_any_element(),
    };
    let set = row::set(LIMIT, model);
    let toggle = set.clone();
    let button =
        switch(LIMIT).label("Charge Limit").checked(on).disabled(now.disabled).tab_stop(!now.disabled).on_toggle(
            move |change: &Toggled, _, cx| toggle(Ok(Some(if change.checked { at } else { 100 }.into())), cx),
        );
    if !now.disabled {
        row = row.on_press(move |_, cx| set(Ok(Some(if on { 100 } else { at }.into())), cx));
    }
    if fixed {
        row = row.note(Some(format!("{at}%")));
    }
    let first = row.control(row::with_retry(button, LIMIT, model, cx)).build(cx);
    if fixed || !on {
        return first;
    }
    let set = row::set(LIMIT, model);
    let level = stepper("charge-level", at.into())
        .range(50.0..=99.0)
        .step(1.)
        .with_field(0)
        .label("Stop charging at (%)")
        .tab_stop(!now.disabled)
        .disabled(now.disabled)
        .on_change(move |change: &StepperChanged, _, cx| set(Ok(Some((change.value.round() as i64).into())), cx));
    let level = h_flex().items_center().gap_2().child(level).child(text("%").text_color(cx.theme().text.secondary));
    let second = prefs::row("charge-level-row".into(), "Stop Charging At").control(level).build(cx);
    let divider = div().h(px(1.)).mx(px(16.)).flex_none().bg(cx.theme().separator.opacity(0.50));
    v_flex().w_full().child(first).child(divider).child(second).into_any_element()
}

pub fn modes(model: &Entity<Model>, cx: &App) -> Option<prefs::Group> {
    let machine = model.read(cx).machine();
    let profiles = machine.known().profiles.as_ref()?;
    let rows = [
        (Profile::Performance, "Performance", "Uses more power for demanding tasks."),
        (Profile::Balanced, "Balanced", "Balances performance and power use."),
        (Profile::PowerSaver, "Power Saver", "Reduces performance to save power."),
    ]
    .into_iter()
    .filter(|(profile, ..)| profiles.available.contains(profile))
    .map(|(profile, title, detail)| {
        let id = profile.to_wire();
        let icon = match profile {
            Profile::Performance => "power-profile-performance-symbolic",
            Profile::Balanced => "power-profile-balanced-symbolic",
            Profile::PowerSaver => "power-profile-power-saver-symbolic",
        };
        let selected = profiles.active == profile;
        let refused = machine.refused(|ask| ask == &Ask::Profile(profile)).is_some();
        let help = if refused { "Couldn’t switch power mode." } else { detail };
        let ask = model.clone();
        let choose = move |cx: &mut App| ask.update(cx, |model, cx| model.ask(Ask::Profile(profile), cx));
        let click = choose.clone();
        let button = if refused {
            button(format!("mode-{id}"), "Try Again")
        } else {
            icon_button(format!("mode-{id}"), if selected { Icon::Check } else { Icon::Circle }).checked(selected)
        };
        let button = button.tooltip(title).focusable().on_click(move |_: &ClickEvent, _, cx| click(cx));
        prefs::row(format!("mode-{id}-row"), title)
            .icon(Icon::symbolic(icon, Icon::Settings))
            .help([help.to_owned()])
            .control(button)
            .on_press(move |_, cx| choose(cx))
            .build(cx)
    });
    Some(prefs::group(Some("Power Mode".into())).rows(rows))
}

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
        p.stroke_rect(rect(1., 1., 75., 38.), px(10.), px(2.), ink.opacity(0.65));
        p.fill_rounded_rect(rect(79., 14., 3., 12.), px(1.5), ink.opacity(0.65));
        if level > 0. {
            let width = (67. * level / 100.).max(2.);
            p.fill_rounded_rect(rect(5., 5., width, 30.), px(6_f32.min(width / 2.)), fill);
        }
    })
    .id("battery-gauge")
    .w(px(83.))
    .h(px(40.))
    .flex_none();
    let mut detail = status(b);
    if let Some(w) = b.watts.filter(|w| *w > 0.) {
        detail.push_str(&format!(" · {w:.1} W"));
    }
    let percent = format!("{level:.0}%");
    let info = v_flex()
        .flex_1()
        .min_w_0()
        .gap(px(3.))
        .child(text(percent.clone()).text_size(px(32.)).line_height(px(38.)).font_weight(FontWeight::BOLD))
        .child(text(detail.clone()).text_size(px(13.)).text_color(ink));
    h_flex()
        .role(Role::Group, format!("{percent}, {detail}"))
        .items_center()
        .gap(px(if narrow { 10. } else { 20. }))
        .px(px(20.))
        .py(px(18.))
        .child(info)
        .child(icon)
        .into_any_element()
}

// The end of the bar containing this reading, or zero before the displayed period.
fn bar_end(age: i64, span: i64, count: usize) -> usize {
    count.saturating_sub((age * count as i64 / span) as usize)
}

// A bar represents the mean of the samples in that interval. Empty intervals stay blank.
fn bars(samples: &[Sample], now: i64, span: i64, count: usize) -> Vec<Option<(f32, bool)>> {
    let mut bins = vec![(0., 0_u32, false); count];
    for s in samples {
        let age = now - s.at;
        if !(0..span).contains(&age) {
            continue;
        }
        let bin = &mut bins[bar_end(age, span, count) - 1];
        bin.0 += s.value;
        bin.1 += 1;
        bin.2 |= s.charging;
    }
    bins.into_iter().map(|(sum, n, charging)| (n > 0).then(|| ((sum / f64::from(n)) as f32, charging))).collect()
}

// UPower records changes. At a charge limit the pack can sit at 79% for hours between
// reports. Bridge only levels within one percentage point of each other, using the last
// and first actual readings around a gap. Neither charging activity nor watts carry over.
fn levels(b: &Battery, span: i64, count: usize) -> Vec<Option<(f32, bool)>> {
    let mut values = bars(&b.charge_history, b.now, span, count);
    if values.iter().all(Option::is_none) {
        return values;
    }
    let live = Sample { at: b.now, value: b.charge, charging: b.state == State::Charging };
    values[count - 1].get_or_insert((live.value as f32, live.charging));
    let mut previous: Option<Sample> = None;
    for &next in b.charge_history.iter().filter(|s| s.at <= b.now).chain([&live]) {
        if let Some(last) = previous
            && next.at - last.at <= DAY
            && (next.value - last.value).abs() <= 1.
            && !b.restarts.iter().any(|&at| last.at < at && at <= next.at)
        {
            let start = bar_end(b.now - last.at, span, count);
            let end = bar_end(b.now - next.at, span, count).saturating_sub(1);
            if start < end {
                values[start..end].fill(Some((last.value as f32, false)));
            }
        }
        previous = Some(next);
    }
    values
}

fn graph(b: &Battery, span: i64, narrow: bool, charge: bool, color: Hsla, cx: &App) -> AnyElement {
    let (label, unit) = if charge { ("Battery Level", "%") } else { ("Power Draw and Charging", " W") };
    let count = if narrow { 36 } else { 72 };
    let values = if charge { levels(b, span, count) } else { bars(&b.rate_history, b.now, span, count) };
    let peak = values.iter().flatten().map(|v| v.0).fold(0., f32::max);
    let limit = if charge { 100. } else { (peak / 4.).ceil().max(1.) * 4. };
    let ink = cx.theme().text.secondary;
    let line = cx.theme().separator.opacity(0.55);
    let title = text(label).text_size(px(14.)).font_weight(FontWeight::BOLD);
    let mut heading = h_flex().items_center().justify_between().child(title);
    if charge && values.iter().flatten().any(|(_, charging)| *charging) {
        heading = heading.child(
            h_flex()
                .items_center()
                .gap(px(6.))
                .child(div().w(px(12.)).h(px(3.)).rounded(px(1.5)).bg(color))
                .child(text("Charging").text_size(px(12.)).text_color(ink)),
        );
    }
    let mut group = v_flex().w_full().gap(px(8.)).child(heading);
    if values.iter().all(Option::is_none) {
        return group.child(text("No readings for this period").text_color(ink)).into_any_element();
    }
    let plot = canvas(move |bounds, p, _| {
        let w = bounds.size.width.as_f32();
        for y in [0., 36., 72.] {
            p.fill_rect(rect(0., y, w, 1.), line);
        }
        let divisions = if narrow {
            2
        } else if span == DAY {
            4
        } else {
            5
        };
        for i in 1..divisions {
            let x = w * i as f32 / divisions as f32;
            for y in (0..72).step_by(5) {
                p.fill_rect(rect(x, y as f32, 1., 2.), line);
            }
        }
        let step = w / values.len() as f32;
        for (i, sample) in values.iter().enumerate() {
            let Some((value, charging)) = sample else { continue };
            let height = (value / limit * 72.).clamp(1., 72.);
            let x = i as f32 * step;
            let width = (step * 0.74).max(1.);
            p.fill_rounded_rect(rect(x + (step - width) / 2., 72. - height, width, height), px(1.5), color);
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
        v_flex()
            .id(id)
            .role(Role::Group, format!("{name}, {value}"))
            .flex_1()
            .min_w_0()
            .gap(px(4.))
            .child(text(name).text_size(px(13.)).text_color(cx.theme().text.secondary))
            .child(text(value).text_size(px(15.)).font_weight(FontWeight::BOLD))
    };
    if b.health.is_some() || b.cycles.is_some() {
        let facts = if narrow { v_flex() } else { h_flex() };
        rows.push(
            facts
                .w_full()
                .px(px(20.))
                .py(px(14.))
                .gap(px(12.))
                .children(
                    b.health.map(|h| metric("battery-health", "Battery Health", format!("{h:.0}% maximum capacity"))),
                )
                .children(b.cycles.map(|c| metric("battery-cycles", "Cycle Count", c.to_string())))
                .into_any_element(),
        );
    }
    let period = segmented("battery-period", ["Last 24 Hours", "Last 10 Days"])
        .selected(range)
        .label("Battery history")
        .focusable()
        .on_change(cx.listener(|view, change: &SelectChanged, _, cx| {
            view.battery_range = change.index;
            cx.notify();
        }));
    let span = if range == 0 { DAY } else { 10 * DAY };
    let history = v_flex()
        .w_full()
        .p(px(if narrow { 14. } else { 20. }))
        .gap(px(20.))
        .child(h_flex().justify_center().child(period))
        .child(graph(b, span, narrow, true, green, cx))
        .child(graph(b, span, narrow, false, blue, cx));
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
    fn stable_charge_continues_between_sparse_reports_and_up_to_now() {
        let mut b = crate::battery_data::example();
        let hours_ago = |h: i64| b.now - h * 3600;
        b.charge = 79.;
        b.state = State::PluggedIn;
        b.charge_history = vec![
            Sample { at: hours_ago(25), value: 79.1, charging: false },
            Sample { at: hours_ago(14), value: 79., charging: true },
            Sample { at: hours_ago(9), value: 78.8, charging: false },
            Sample { at: hours_ago(3), value: 78.7, charging: false },
        ];
        for count in [36, 72] {
            let day = levels(&b, DAY, count);
            assert!(day.iter().all(|v| matches!(v, Some((n, _)) if n.round() == 79.)));
            assert_eq!(day.iter().filter(|v| matches!(v, Some((_, true)))).count(), 1);
            assert_eq!(day.last(), Some(&Some((79., false))));
        }
        b.charge_history.truncate(1);
        assert!(levels(&b, DAY, 72).iter().all(Option::is_none));
    }

    #[test]
    fn stable_levels_never_bridge_a_restart_even_before_the_first_new_report() {
        let mut b = crate::battery_data::example();
        b.charge = 79.;
        b.charge_history = vec![
            Sample { at: b.now - 9 * 3600, value: 79., charging: false },
            Sample { at: b.now - 6 * 3600, value: 79., charging: false },
        ];
        b.restarts = vec![b.now - 6 * 3600, b.now - 3600];
        let day = levels(&b, DAY, 24);
        assert_eq!(day.iter().flatten().count(), 3);
        b.restarts.truncate(1);
        let day = levels(&b, DAY, 24);
        assert_eq!(day.iter().flatten().count(), 8);
        assert!(day[15..17].iter().all(Option::is_none));
        assert!(day[17..].iter().all(Option::is_some));
    }

    #[test]
    fn unknown_changes_and_missing_days_stay_blank() {
        let mut b = crate::battery_data::example();
        b.charge = 65.;
        b.charge_history = vec![
            Sample { at: b.now - 4 * DAY, value: 79., charging: false },
            Sample { at: b.now - DAY / 2, value: 79., charging: false },
        ];
        assert_eq!(levels(&b, 10 * DAY, 72).iter().flatten().count(), 3);
        assert_eq!(levels(&b, DAY, 72).iter().flatten().count(), 2);
    }

    #[test]
    fn estimates_round_up_to_whole_minutes() {
        assert_eq!(estimate(19), "1 min");
        assert_eq!(estimate(3600), "1 hr");
        assert_eq!(estimate(3680), "1 hr 2 min");
    }
}
