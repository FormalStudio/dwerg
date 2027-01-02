//! The control of a setting, chosen by what its record says can be written.

use dwerg_settings::{Kind, PICTURES, Record};
use nd::{native::Role, prelude::*};
use toml::Value;

use crate::{
    Model,
    appearance::is_wallpaper,
    bar, gestures, keyboard, prefs,
    providers::{self, PROVIDERS},
    shortcuts::spoken,
    strip, workspaces,
};

/// What a name in the file, or a number in it, means to a person.
#[derive(Clone, Debug, PartialEq)]
struct Entry {
    /// Without one the key goes from the file.
    value: Option<Value>,
    label: String,
}

impl Entry {
    fn new(value: impl Into<Value>, label: impl Into<String>) -> Self {
        Self { value: Some(value.into()), label: label.into() }
    }
}

/// How a setting is shown.
#[derive(Debug)]
enum Shape<'a> {
    Switch,
    /// A number that is on or off to most people: 0, or its default.
    OnOrOff,
    /// One of these, or a value of one of these kinds.
    Choose(Vec<Entry>, Vec<&'a Kind>),
    One(&'a Kind),
}

/// Takes what the user chose, or an error about what they wrote.
pub type Set = std::rc::Rc<dyn Fn(Result<Option<Value>, String>, &mut App)>;

/// What there is to say of one setting now.
pub struct Now<'a> {
    pub record: &'a Record,
    /// What the control is called for who does not see where it stands.
    pub name: String,
    pub key: &'a str,
    pub value: Option<&'a Value>,
    pub disabled: bool,
}

const AUTOMATIC: &str = "Automatic";
/// How many seconds are offered for something that happens after a time.
const TIMES: [i64; 14] = [30, 60, 120, 180, 300, 600, 900, 1200, 1800, 2700, 3600, 5400, 7200, 14_400];

fn shape(record: &Record) -> Shape<'_> {
    let more = &record.about.more;
    let kinds = match &record.form.kind {
        Kind::Either(kinds) => kinds.iter().collect(),
        kind => vec![kind],
    };
    let has_default = record.default.is_some();
    match kinds[..] {
        [Kind::Switch] if has_default || record.key == "apps.*.live" => return Shape::Switch,
        [Kind::Whole] if has_default && more.zero == "Off" => return Shape::OnOrOff,
        // Nothing in the field is nothing in the file.
        [Kind::Text] => return Shape::One(kinds[0]),
        _ => {}
    }
    let mut entries = Vec::new();
    let mut others = Vec::new();
    if !has_default {
        entries.push(Entry { value: None, label: nothing(record).into() });
    }
    for kind in kinds {
        match kind {
            Kind::Switch if record.key == "windows.rule.floating" => {
                entries.extend([Entry::new(true, "Floating"), Entry::new(false, "Tiled")]);
            }
            Kind::Switch => entries.extend([Entry::new(true, "On"), Entry::new(false, "Off")]),
            Kind::Choice(choices) => {
                entries.extend(choices.iter().map(|choice| Entry::new(choice.value, choice.label)));
            }
            Kind::Whole if more.unit == "s" => {
                let (least, most) = more.range.unwrap_or((0., f64::MAX));
                let fits = |time: &i64| (least..=most).contains(&(*time as f64));
                entries.extend((!more.zero.is_empty()).then(|| Entry::new(0, more.zero)));
                entries.extend(TIMES.into_iter().filter(fits).map(|time| Entry::new(time, duration(time))));
            }
            kind => others.push(kind),
        }
    }
    match others[..] {
        [kind] if entries.is_empty() => Shape::One(kind),
        _ => Shape::Choose(entries, others),
    }
}

/// The control. Its id is the key.
pub fn control(now: &Now<'_>, file: &std::path::Path, set: &Set) -> AnyElement {
    match shape(now.record) {
        Shape::Switch => toggle(now, switched_on(now), Value::Boolean, set),
        Shape::OnOrOff => {
            let on = now.record.default.clone().unwrap_or(Value::Integer(1));
            toggle(now, now.value != Some(&Value::Integer(0)), move |is| if is { on.clone() } else { 0.into() }, set)
        }
        Shape::One(kind) => one(now, kind, now.key.to_owned(), file, set),
        Shape::Choose(mut entries, others) => {
            let is_value = |entry: &Entry| entry.value.as_ref() == now.value;
            let follows = |entry: &Entry| {
                entry.value.as_ref().and_then(Value::as_str).is_none_or(|value| gestures::follows(now.key, value))
            };
            entries.retain(|entry| is_value(entry) || follows(entry));
            choose(now, entries, &others, true, file, set)
        }
    }
}

pub fn without_hibernate(now: &Now<'_>, file: &std::path::Path, set: &Set) -> AnyElement {
    let Shape::Choose(mut entries, others) = shape(now.record) else { return control(now, file, set) };
    let hibernate = Some(Value::from("hibernate"));
    entries.retain(|entry| entry.value != hibernate);
    // The compositor suspends instead when the file asks for hibernation on a machine without it.
    let fallback = Value::from("suspend");
    let value = if now.value == hibernate.as_ref() { Some(&fallback) } else { now.value };
    let now = Now { name: now.name.clone(), value, ..*now };
    choose(&now, entries, &others, true, file, set)
}

/// The choices of a setting as pictures beside each other. `face` draws one for a value.
pub fn pictures(now: &Now<'_>, height: f32, set: &Set, cx: &App, face: impl Fn(&str) -> Div) -> AnyElement {
    let Kind::Choice(choices) = &now.record.form.kind else { return div().into_any_element() };
    let theme = cx.theme();
    let pictures = choices.iter().map(|choice| {
        let is_picked = now.value.and_then(Value::as_str) == Some(choice.value);
        let (set, value) = (set.clone(), choice.value);
        let press = std::rc::Rc::new(move |cx: &mut App| set(Ok(Some(value.into())), cx));
        let tap = press.clone();
        let key = format!("{}={}", now.key, choice.value);
        let button = icon_button(key.clone(), Icon::Circle)
            .tooltip(choice.label)
            .checked(is_picked)
            .tab_stop(!now.disabled)
            .disabled(now.disabled)
            .on_click(move |_: &ClickEvent, _, cx| press(cx));
        let ring = div().absolute().inset_0().rounded(px(14.)).border(px(3.)).border_color(theme.accent);
        let mark = div().absolute().right(px(10.)).bottom(px(8.)).child(check(theme.accent, theme.text.on_accent, 21.));
        let face = div().relative().size_full().child(face(choice.value)).children(is_picked.then_some(mark));
        let picture = div()
            .relative()
            .w_full()
            .h(px(height + 10.))
            .children(is_picked.then_some(ring))
            .child(div().absolute().inset(px(5.)).child(prefs::preview_button(key, button, face).size_full()));
        let column = v_flex().flex_1().min_w_0().gap(px(6.)).items_center().child(picture).child(text(choice.label));
        if now.disabled { column } else { column.on_tap(move |_, _, cx| tap(cx)) }
    });
    let id = now.key.to_owned();
    h_flex().id(id).role(Role::Group, now.name.clone()).w_full().gap(px(8.)).children(pictures).into_any_element()
}

/// A check on a round ground.
pub fn check(ground: Hsla, ink: Hsla, size: f32) -> Div {
    let check = icon(Icon::Check, size * 0.62).text_color(ink);
    h_flex().size(px(size)).justify_center().items_center().rounded_full().bg(ground).child(check)
}

/// The list of a setting that has choices, without the control of what is none of them.
pub fn list(now: &Now<'_>, file: &std::path::Path, set: &Set) -> AnyElement {
    match shape(now.record) {
        Shape::Choose(entries, others) => choose(now, entries, &others, false, file, set),
        _ => control(now, file, set),
    }
}

fn switched_on(now: &Now<'_>) -> bool {
    now.value.and_then(Value::as_bool).unwrap_or(now.record.key == "apps.*.live")
}

/// What a press on the row does, for a control that is on or off.
pub fn press(now: &Now<'_>, set: &Set) -> Option<impl Fn(&mut App) + use<>> {
    let to = match shape(now.record) {
        Shape::Switch => Value::Boolean(!switched_on(now)),
        Shape::OnOrOff if now.value == Some(&Value::Integer(0)) => {
            now.record.default.clone().unwrap_or(Value::Integer(1))
        }
        Shape::OnOrOff => Value::Integer(0),
        _ => return None,
    };
    let set = set.clone();
    (!now.disabled).then_some(move |cx: &mut App| set(Ok(Some(to.clone())), cx))
}

fn toggle(now: &Now<'_>, on: bool, value: impl Fn(bool) -> Value + 'static, set: &Set) -> AnyElement {
    let set = set.clone();
    let control = switch(now.key.to_owned());
    control
        .label(now.name.clone())
        .checked(on)
        .tab_stop(!now.disabled)
        .disabled(now.disabled)
        .on_toggle(move |to: &Toggled, _, cx| set(Ok(Some(value(to.checked))), cx))
        .into_any_element()
}

fn choose(
    now: &Now<'_>,
    mut entries: Vec<Entry>,
    others: &[&Kind],
    has_own: bool,
    file: &std::path::Path,
    set: &Set,
) -> AnyElement {
    let other = now.value.and_then(|value| others.iter().position(|kind| is_of(kind, value)));
    let is_now = |entry: &Entry| entry.value.as_ref() == now.value;
    if other.is_none() && !entries.iter().any(is_now) {
        // A number of seconds that is not among those that are offered.
        let label = said(now.record, now.value);
        let number = |value: Option<&Value>| value.and_then(Value::as_integer);
        let place = entries.iter().position(|entry| number(entry.value.as_ref()) > number(now.value));
        entries.insert(place.unwrap_or(entries.len()), Entry { value: now.value.cloned(), label });
    }
    let first = entries.len();
    let selected = other.map(|at| first + at).or_else(|| entries.iter().position(is_now)).unwrap_or(0);
    let labels: Vec<_> =
        entries.iter().map(|entry| entry.label.clone()).chain(others.iter().map(|kind| name(kind))).collect();
    let starts: Vec<_> = others.iter().map(|kind| start(kind, now.record)).collect();
    let (to, title) = (set.clone(), now.record.about.label);
    let key = now.key.to_owned();
    let list = select(key.clone(), labels);
    let list =
        list.selected(selected).label(now.name.clone()).tab_stop(!now.disabled).disabled(now.disabled).on_change(
            move |to_: &SelectChanged, window, cx| match entries.get(to_.index) {
                Some(entry) => to(Ok(entry.value.clone()), cx),
                // Picked once more, it stays what the user made of it.
                None if to_.index == selected => {}
                None => match starts.get(to_.index - entries.len()) {
                    Some(Some(value)) => to(Ok(Some(value.clone())), cx),
                    Some(None) => pick(&key, title, window, cx, to.clone()),
                    None => {}
                },
            },
        );
    match other.filter(|_| has_own) {
        Some(at) => h_flex()
            .gap_2()
            .items_center()
            .child(list)
            .child(one(now, others[at], format!("{}-own", now.key), file, set))
            .into_any_element(),
        None => list.into_any_element(),
    }
}

/// The control of a value that is not one of a few.
fn one(now: &Now<'_>, kind: &Kind, id: String, file: &std::path::Path, set: &Set) -> AnyElement {
    let (title, label) = (now.record.about.label, now.name.clone());
    let (more, disabled) = (&now.record.about.more, now.disabled);
    let set = set.clone();
    let number = now.value.and_then(|value| value.as_float().or_else(|| Some(value.as_integer()? as f64)));
    // A compact field beside Automatic/Custom lets a user enter an exact correction such as 21%.
    let correction = now.record.key.starts_with("apps.") && now.record.key.ends_with("scroll-speed");
    match (kind, more.range) {
        (Kind::Number, Some((least, most)))
            if !matches!(&*now.record.key, "fonts.scale" | "accessibility.zoom-factor") && !correction =>
        {
            let step = if now.record.key.ends_with("scroll-speed") {
                0.01
            } else if input_speed(now.record) {
                0.02
            } else {
                step(least, most)
            };
            let number = number.unwrap_or(least);
            let control = slider(id, number as f32);
            let control = if input_speed(now.record) { control.step(step as f32) } else { control };
            let control = control
                .range(least as f32..=most as f32)
                .label(label)
                .tab_stop(!disabled)
                .disabled(disabled)
                .w(px(180.))
                .on_change(move |to: &SliderChanged, _, cx| {
                    set(Ok(Some(Value::Float(round(f64::from(to.value), step).clamp(least, most)))), cx);
                });
            let said = text(said(now.record, now.value)).text_color_secondary();
            h_flex().gap_3().items_center().child(said).child(control).into_any_element()
        }
        (Kind::Number | Kind::Whole, range) => {
            let is_whole = matches!(kind, Kind::Whole);
            let (least, most) = range.unwrap_or((0., f64::from(u32::MAX)));
            // Percent of a number that is a share.
            let times = if correction || is_share(now.record) { 100. } else { 1. };
            let control = stepper(id, number.unwrap_or(least) * times)
                .range(least * times..=most * times)
                .step(if now.record.key == "accessibility.zoom-factor" {
                    0.25
                } else if more.unit == "ms" {
                    50.
                } else if times > 1. && !correction {
                    5.
                } else {
                    1.
                })
                .with_field(if is_whole || times > 1. { 0 } else { 2 })
                .label(label)
                .tab_stop(!disabled)
                .disabled(disabled)
                .on_change(move |to: &StepperChanged, _, cx| {
                    let value =
                        if is_whole { Value::Integer(to.value.round() as i64) } else { Value::Float(to.value / times) };
                    set(Ok(Some(value)), cx);
                });
            h_flex()
                .gap_2()
                .items_center()
                .child(control)
                .children(
                    (times > 1. || !more.unit.is_empty())
                        .then(|| text(if times > 1. { "%" } else { more.unit }).text_color_secondary()),
                )
                .into_any_element()
        }
        (Kind::Colour, _) => color_well(id, now.value.and_then(Value::as_str).and_then(colour).unwrap_or_default())
            .label(label)
            .tab_stop(!disabled)
            .disabled(disabled)
            .on_change(move |to: &ColorChanged, _, cx| set(Ok(Some(hex(to.color).into())), cx))
            .into_any_element(),
        (Kind::File, _) => {
            let path = now.value.and_then(Value::as_str).unwrap_or_default();
            let name = if is_wallpaper(now.key) {
                "Choose…".to_owned()
            } else {
                path.rsplit('/').next().unwrap_or(path).to_owned()
            };
            let key = now.key.to_owned();
            button(id, if name.is_empty() { "Choose…".into() } else { name })
                .tooltip(path.to_owned())
                .tab_stop(!disabled)
                .disabled(disabled)
                .on_click(move |_: &ClickEvent, window, cx| pick(&key, title, window, cx, set.clone()))
                .into_any_element()
        }
        (kind, _) => match written(kind, now.value) {
            Some(was) => {
                let (kind, before) = (kind.clone(), was.clone());
                text_field(id)
                    .text(was)
                    .label(label)
                    .placeholder(if now.record.default.is_none() { AUTOMATIC } else { "" })
                    .tab_stop(!disabled)
                    .disabled(disabled)
                    .w(px(220.))
                    .on_end_editing(move |to: &TextEditingEnded, _, cx| {
                        if *to.text != *before {
                            set(read(&kind, &to.text), cx);
                        }
                    })
                    .into_any_element()
            }
            None => {
                let file = file.to_owned();
                button(id, "Edit in File…")
                    .tab_stop(!disabled)
                    .disabled(disabled)
                    .on_click(move |_: &ClickEvent, _, _| open(&file))
                    .into_any_element()
            }
        },
    }
}

/// Opens the file in the user's editor. It is made when nothing was changed yet.
pub fn open(file: &std::path::Path) {
    let (file, makes) = (file.to_owned(), file.to_owned());
    nd::system::spawn(async move { dwerg_settings::make(&makes) }, move |made, _| {
        if let Err(error) = made {
            tracing::error!("{} is not made: {error}", file.display());
        } else if let Err(error) = nd::system::open_path(&file) {
            tracing::error!("{} is not opened: {error}", file.display());
        }
    });
}

fn pick(key: &str, title: &'static str, window: &mut Window, cx: &mut App, set: Set) {
    dwerg_setup_ui::chooser::open(
        key,
        window,
        cx,
        OpenDialog::file().prompt(title).extensions(PICTURES),
        move |chosen, cx| {
            if let Some(path) = chosen {
                let path = path.into_os_string().into_string().map_err(|_| "the path is no text in UTF-8".to_owned());
                set(path.map(|path| Some(path.into())), cx);
            }
        },
    );
}

/// Whether a value is of a kind, for those that can be beside others.
fn is_of(kind: &Kind, value: &Value) -> bool {
    match (kind, value) {
        (Kind::Whole, Value::Integer(_)) | (Kind::Number, Value::Integer(_) | Value::Float(_)) => true,
        (Kind::Colour, Value::String(text)) => text.starts_with('#'),
        (Kind::Times, Value::String(text)) => text.contains(':'),
        (Kind::File, Value::String(text)) => !text.starts_with('#'),
        (Kind::List(_), Value::Array(_)) => true,
        (Kind::Text | Kind::Size | Kind::Shortcut, Value::String(_)) => true,
        _ => false,
    }
}

/// What a kind is called beside the choices.
fn name(kind: &Kind) -> String {
    match kind {
        Kind::Colour => "Solid Color",
        Kind::File => "Picture",
        _ => "Custom",
    }
    .into()
}

/// What a value of a kind is before the user has said more. Nothing for a file, which has to be picked.
fn start(kind: &Kind, record: &Record) -> Option<Value> {
    let (least, most) = record.about.more.range.unwrap_or((1., 1.));
    Some(match kind {
        Kind::File => return None,
        // The least of them is no window that anybody can use.
        Kind::Whole if record.key == "windows.rule.width" => 1200.into(),
        Kind::Whole if record.key == "windows.rule.height" => 800.into(),
        Kind::Whole if least > 0. => (least as i64).into(),
        Kind::Whole => ((most / 20.) as i64).into(),
        Kind::Number if record.key.ends_with("scroll-speed") => 1.0.into(),
        Kind::Number => ((least + most) / 2.).into(),
        Kind::Colour => "#3584e4".into(),
        Kind::Times => "20:00-06:00".into(),
        Kind::List(form) => match &form.kind {
            Kind::Choice(choices) => Value::Array(choices.iter().take(1).map(|choice| choice.value.into()).collect()),
            _ => Value::Array(Vec::new()),
        },
        _ => "".into(),
    })
}

/// A value as a line that [`read`] takes. Nothing for what does not fit in one.
fn written(kind: &Kind, value: Option<&Value>) -> Option<String> {
    let plain = |value: &Value| match value {
        Value::String(text) => Some(text.clone()),
        Value::Integer(number) => Some(number.to_string()),
        Value::Float(number) => Some(number.to_string()),
        _ => None,
    };
    match (kind, value) {
        // The only list of numbers is of shares.
        (Kind::List(form), Some(Value::Array(values))) if matches!(form.kind, Kind::Number) => {
            let percent = |value: &Value| Some(share(value.as_float().or(value.as_integer().map(|one| one as f64))?));
            Some(values.iter().map(percent).collect::<Option<Vec<_>>>()?.join(", "))
        }
        (Kind::Table(_) | Kind::Map(_), _) => None,
        (Kind::List(form), _) if matches!(form.kind, Kind::Table(_) | Kind::Map(_) | Kind::List(_)) => None,
        (Kind::List(_), Some(Value::Array(values))) => {
            let values: Vec<_> = values.iter().map(plain).collect::<Option<_>>()?;
            values.iter().all(|value| !value.contains(',')).then(|| values.join(", "))
        }
        (Kind::Place, Some(_)) => None,
        (_, None) => Some(String::new()),
        (_, Some(value)) => plain(value),
    }
}

/// A share in percent, as exact as somebody writes one.
fn share(number: f64) -> String {
    format!("{}%", (number * 10_000.).round() / 100.)
}

/// The value that a line stands for. Whether it fits is for the settings to say.
fn read(kind: &Kind, line: &str) -> Result<Option<Value>, String> {
    let line = line.trim();
    let Kind::List(form) = kind else { return Ok(Some(line).filter(|line| !line.is_empty()).map(Value::from)) };
    let one = |part: &str| match form.kind {
        Kind::Number => {
            let number = part.strip_suffix('%').unwrap_or(part).trim_end().parse::<f64>();
            number.map(|number| Value::Float(number / 100.)).map_err(|_| format!("“{part}” is no number"))
        }
        Kind::Whole => part.parse().map(Value::Integer).map_err(|_| format!("“{part}” is no whole number")),
        _ => Ok(part.into()),
    };
    let parts = line.split(',').map(str::trim).filter(|part| !part.is_empty());
    parts.map(one).collect::<Result<Vec<_>, _>>().map(|values| Some(Value::Array(values)))
}

fn input_speed(record: &Record) -> bool {
    matches!(&*record.key, "mouse.speed" | "touchpad.speed" | "pointing-stick.speed" | "input.device.speed")
        || record.key.ends_with("scroll-speed")
}

/// Whether a number is a part of a whole, which is said in percent.
fn is_share(record: &Record) -> bool {
    matches!(
        &*record.key,
        "appearance.blur" | "fonts.scale" | "gestures.distance" | "tiling.column-width" | "tiling.widths"
    )
}

fn is_shortcut(kind: &Kind) -> bool {
    matches!(kind, Kind::List(form) if matches!(form.kind, Kind::Shortcut))
}

/// What it is when nothing is set.
fn nothing(record: &Record) -> &'static str {
    match &*record.key {
        "appearance.wallpaper" => "Default Wallpaper",
        "appearance.wallpaper-dark" => "Same as Wallpaper",
        "appearance.cursor" => "System Default",
        key if key.starts_with("windows.rule.") => "Unchanged",
        _ => AUTOMATIC,
    }
}

/// The same as [`said`], of a list that goes by what is on this computer too.
pub fn said_here(record: &Record, value: Option<&Value>, model: &Model) -> String {
    if bar::has_page(record) { bar::said(&record.key, value, model) } else { said(record, value) }
}

/// A value in words, as the control says it.
pub fn said(record: &Record, value: Option<&Value>) -> String {
    let more = &record.about.more;
    if keyboard::has_page(record) {
        let set = value.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
        let set: Vec<_> = set.map(ToOwned::to_owned).collect();
        let names = if set.is_empty() { keyboard::of_system(&record.key) } else { set };
        return keyboard::labels(&names);
    }
    if record.key == PROVIDERS {
        return providers::said(value);
    }
    if strip::is_list(&record.key) {
        return strip::said(value);
    }
    if workspaces::has_page(record) {
        return workspaces::said(&record.key, value);
    }
    let Some(value) = value else { return nothing(record).into() };
    if let Shape::Choose(entries, _) = shape(record)
        && let Some(entry) = entries.into_iter().find(|entry| entry.value.as_ref() == Some(value))
    {
        return entry.label;
    }
    let with_unit = |number: String| match more.unit {
        "" => number,
        "%" => format!("{number}%"),
        unit => format!("{number} {unit}"),
    };
    if input_speed(record)
        && let Some(number) = value.as_float().or_else(|| value.as_integer().map(|n| n as f64))
    {
        if record.key.ends_with("scroll-speed") {
            return format!("{}%", (number * 100.).round() as i32);
        }
        // Libinput uses a signed range, with zero at the centre of the slider.
        return format!("{}%", ((number + 1.) * 50.).round() as i32);
    }
    match value {
        Value::Boolean(is) => if *is { "On" } else { "Off" }.into(),
        Value::Integer(0) if !more.zero.is_empty() => more.zero.into(),
        Value::Integer(seconds) if more.unit == "s" => duration(*seconds),
        Value::Integer(number) => with_unit(number.to_string()),
        Value::Float(number) if is_share(record) => format!("{}%", (number * 100.).round()),
        Value::Float(number) => with_unit(((number * 100.).round() / 100.).to_string()),
        Value::Array(values) if values.is_empty() => "None".into(),
        Value::Array(values) if values.iter().any(Value::is_table) => match values.len() {
            1 => "1 Entry".into(),
            many => format!("{many} Entries"),
        },
        Value::Array(values) => values.iter().map(|value| said(record, Some(value))).collect::<Vec<_>>().join(", "),
        Value::Table(table) if table.is_empty() => "None".into(),
        Value::Table(table) => format!("{} Entries", table.len()),
        Value::String(text) if record.key == crate::plugins::LAYOUT && text.is_empty() => {
            crate::plugins::BUILT_IN.into()
        }
        Value::String(text) if is_wallpaper(&record.key) => match text.starts_with('#') {
            true => "Solid Color".into(),
            false => text.rsplit('/').next().unwrap_or(text).into(),
        },
        Value::String(text) if is_shortcut(&record.form.kind) => {
            text.parse().map_or_else(|_| text.clone(), |shortcut| spoken(&shortcut))
        }
        Value::String(text) => match &record.form.kind {
            Kind::Either(kinds) => listed(kinds, text).unwrap_or(text).to_owned(),
            _ => text.clone(),
        },
        other => other.to_string(),
    }
}

/// What a value is called that is a choice in a list.
fn listed<'a>(kinds: &'a [Kind], value: &str) -> Option<&'a str> {
    let choices = kinds.iter().filter_map(|kind| match kind {
        Kind::List(form) => match &form.kind {
            Kind::Choice(choices) => Some(choices),
            _ => None,
        },
        _ => None,
    });
    choices.flatten().find(|choice| choice.value == value).map(|choice| choice.label)
}

fn duration(seconds: i64) -> String {
    let of = |number: i64, one: &str| if number == 1 { format!("1 {one}") } else { format!("{number} {one}s") };
    let (hours, minutes, rest) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    let parts = [(hours, "hour"), (minutes, "minute"), (rest, "second")];
    let parts: Vec<_> =
        parts.into_iter().filter(|(number, _)| *number > 0).map(|(number, one)| of(number, one)).collect();
    if parts.is_empty() { of(0, "second") } else { parts.join(" ") }
}

/// A step that is a round number, with about a hundred of them or fewer on the way.
fn step(least: f64, most: f64) -> f64 {
    match most - least {
        ..=5. => 0.05,
        ..=10. => 0.1,
        _ => 1.,
    }
}

/// To a whole number of steps, without the ends that a small number has in binary.
fn round(number: f64, step: f64) -> f64 {
    let steps = (1. / step).round();
    (number * steps).round() / steps
}

/// A colour as the file has it.
pub fn colour(text: &str) -> Option<Hsla> {
    let [r, g, b, a] = dwerg_settings::Colour::try_from(text.to_owned()).ok()?.rgba();
    Some(rgba(u32::from_be_bytes([r, g, b, a])).into())
}

/// The other way round.
pub fn hex(colour: Hsla) -> String {
    let Rgba { r, g, b, a } = colour.into();
    let [r, g, b, a] = [r, g, b, a].map(|part| (part * 255.).round() as u8);
    if a == 255 { format!("#{r:02x}{g:02x}{b:02x}") } else { format!("#{r:02x}{g:02x}{b:02x}{a:02x}") }
}

/// Text in the weaker of the theme's two colours.
trait Secondary {
    fn text_color_secondary(self) -> AnyElement;
}

impl Secondary for Text {
    fn text_color_secondary(self) -> AnyElement {
        deferred(move |_, cx| self.text_color(cx.theme().text.secondary).into_any_element()).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(key: &str) -> &'static Record {
        dwerg_settings::records().iter().find(|record| record.key == key).unwrap()
    }

    #[test]
    fn numbers_are_round_and_said_with_what_they_count() {
        assert_eq!(round(0.350_000_01, 0.05), 0.35);
        assert_eq!(round(0.1 + 0.2, 0.05), 0.3);
        assert_eq!(duration(5400), "1 hour 30 minutes");
        for (key, value, wanted) in [
            ("power.screen-off", Value::Integer(0), "Never"),
            ("power.screen-off", Value::Integer(301), "5 minutes 1 second"),
            ("lock.delay", Value::Integer(0), "At Once"),
            ("tiling.gap", Value::Float(8.), "8 px"),
            ("appearance.blur", Value::Float(0.35), "35%"),
            ("fonts.scale", Value::Float(1.), "100%"),
            ("sound.maximum", Value::Integer(150), "150%"),
            ("windows.buttons", Value::from("close"), "Close"),
        ] {
            assert_eq!(said(record(key), Some(&value)), wanted, "{key}");
        }
        assert_eq!(said(record("dock.icon-size"), None), "Automatic");
    }

    #[test]
    fn a_line_is_read_as_it_is_written() {
        for (key, line) in [("tiling.widths", "12.5%, 50%"), ("keys.close", "Super+q, Alt+F4"), ("bar.center", "")] {
            let kind = &record(key).form.kind;
            let value = read(kind, line).unwrap();
            assert_eq!(written(kind, value.as_ref()).as_deref(), Some(line));
        }
        assert_eq!(read(&record("tiling.widths").form.kind, "50%, half").unwrap_err(), "“half” is no number");
        assert_eq!(read(&record("appearance.cursor").form.kind, " ").unwrap(), None);
    }

    #[test]
    fn a_colour_is_the_same_after_its_way_through_the_well() {
        for text in ["#3584e4", "#24242980", "#ffffff", "#010203"] {
            assert_eq!(hex(colour(text).unwrap()), text);
        }
    }
}
