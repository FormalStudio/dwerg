//! The page of the displays: how they stand, and what the one that is picked has of its own.
//!
//! What could leave a display dark is only noted at first. It is written with "Apply", and goes back by itself unless
//! somebody says that it can be seen. All else is written at once.

mod profiles;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    rc::Rc,
};

use dwerg_settings::{Display, Monitor, Place, Said, Size, Turn, Use, Vary};
use nd::{components::ContextMenu, native::Role, prelude::*};
use toml::{Table, Value};

use crate::{
    Asked, Model, Output, UseDisplayDefault,
    appearance::{Backdrop, WALLPAPER},
    outputs::Mode,
    prefs,
};

/// What could leave a display dark.
const ASKED: [&str; 3] = ["use", "mode", "rate"];

/// What of a display is on this page, with what it is called.
const HERE: [(&str, &str); 11] = [
    ("use", "Use As"),
    ("primary", "Primary Display"),
    ("mode", "Resolution"),
    ("scale", "Scale"),
    ("rate", "Refresh Rate"),
    ("transform", "Orientation"),
    ("vrr", "Variable Refresh Rate"),
    ("oled", "OLED Display"),
    ("profile", "Color Profile"),
    ("white-point", "White Point"),
    ("place", "Arrangement"),
];

const SCALES: [f64; 10] = [1., 1.25, 1.5, 1.75, 2., 2.25, 2.5, 3., 3.5, 4.];

/// In kelvin, with what is called so.
const WHITES: [(i64, &str); 5] =
    [(5000, "5000 K, Warm"), (5500, "5500 K"), (6500, "6500 K, Daylight"), (7500, "7500 K"), (9300, "9300 K, Cool")];

const TURNS: [(Turn, &str); 8] = [
    (Turn::Normal, "Landscape"),
    (Turn::Quarter, "Portrait, Turned Left"),
    (Turn::ThreeQuarters, "Portrait, Turned Right"),
    (Turn::Half, "Upside Down"),
    (Turn::Flipped, "Landscape, Mirrored"),
    (Turn::FlippedQuarter, "Portrait, Turned Left, Mirrored"),
    (Turn::FlippedThreeQuarters, "Portrait, Turned Right, Mirrored"),
    (Turn::FlippedHalf, "Upside Down, Mirrored"),
];

/// A display with something else of its own.
pub fn with<'a>(display: &Display, new: impl Iterator<Item = &'a Said>) -> Display {
    let mut table = table(display);
    for (name, value) in new {
        match value {
            Some(value) => drop(table.insert((*name).into(), value.clone())),
            None => drop(table.remove(*name)),
        }
    }
    table.try_into().unwrap_or_else(|_| display.clone())
}

fn table(display: &Display) -> Table {
    Table::try_from(display).unwrap_or_default()
}

fn value(of: impl serde::Serialize) -> Option<Value> {
    Value::try_from(of).ok()
}

/// Whether width and height change places.
fn is_upright(turn: Turn) -> bool {
    matches!(turn, Turn::Quarter | Turn::ThreeQuarters | Turn::FlippedQuarter | Turn::FlippedThreeQuarters)
}

/// Where a display is on the desktop, and how large.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Area {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

impl Area {
    fn of(output: &Output) -> Option<Self> {
        let showing = output.showing?;
        let Size { width, height } = showing.mode?.size;
        let (width, height) = if is_upright(showing.turn) { (height, width) } else { (width, height) };
        let [width, height] = [width, height].map(|side| (f64::from(side) / showing.scale).round() as i32);
        Some(Self { x: showing.place.0, y: showing.place.1, width, height })
    }

    fn right(&self) -> i32 {
        self.x + self.width
    }

    fn bottom(&self) -> i32 {
        self.y + self.height
    }

    fn covers(&self, other: &Self) -> bool {
        self.x < other.right() && other.x < self.right() && self.y < other.bottom() && other.y < self.bottom()
    }

    /// The same beside another one. Along the edge they share it stays where it is, as long as they touch.
    fn at(self, side: Side, other: &Self) -> Self {
        let x = self.x.clamp(other.x - self.width + 1, other.right() - 1);
        let y = self.y.clamp(other.y - self.height + 1, other.bottom() - 1);
        match side {
            Side::Left => Self { x: other.x - self.width, y, ..self },
            Side::Right => Self { x: other.right(), y, ..self },
            Side::Above => Self { x, y: other.y - self.height, ..self },
            Side::Below => Self { x, y: other.bottom(), ..self },
        }
    }

    /// The same with an edge in line with one of another one, if one of them nearly is.
    fn in_line(self, side: Side, other: &Self, near: i32) -> Self {
        let line = |at: i32, length: i32, start: i32, end: i32| {
            let all = [start, end - length, start + (end - start - length) / 2];
            all.into_iter().min_by_key(|to| (to - at).abs()).filter(|to| (to - at).abs() <= near).unwrap_or(at)
        };
        match side {
            Side::Left | Side::Right => Self { y: line(self.y, self.height, other.y, other.bottom()), ..self },
            Side::Above | Side::Below => Self { x: line(self.x, self.width, other.x, other.right()), ..self },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Left,
    Right,
    Above,
    Below,
}

const SIDES: [(Side, &str); 4] =
    [(Side::Left, "Left of"), (Side::Right, "Right of"), (Side::Above, "Above"), (Side::Below, "Below")];

/// Where a display goes that is let go of here: beside the others, and on none of them.
fn settled(moved: Area, others: &[Area], near: i32) -> Area {
    let beside =
        others.iter().flat_map(|other| SIDES.map(|(side, _)| moved.at(side, other).in_line(side, other, near)));
    let far = |area: &Area| i64::from(area.x - moved.x).pow(2) + i64::from(area.y - moved.y).pow(2);
    beside.filter(|area| others.iter().all(|other| !area.covers(other))).min_by_key(far).unwrap_or(moved)
}

/// The side of which of the others it is on.
fn beside(area: Area, others: &[(usize, Area)]) -> Option<(Side, usize)> {
    others.iter().find_map(|(at, other)| {
        let is_level = area.y < other.bottom() && other.y < area.bottom();
        let is_over = area.x < other.right() && other.x < area.right();
        let side = match () {
            () if is_level && area.right() == other.x => Side::Left,
            () if is_level && area.x == other.right() => Side::Right,
            () if is_over && area.bottom() == other.y => Side::Above,
            () if is_over && area.y == other.bottom() => Side::Below,
            () => return None,
        };
        Some((side, *at))
    })
}

/// Whether a display is one with the machine.
pub fn is_built_in(monitor: &Monitor) -> bool {
    ["eDP", "LVDS", "DSI"].iter().any(|kind| monitor.connector.starts_with(kind))
}

/// What each display is called. Two that are alike have their connectors for it.
pub fn names(outputs: &[Output]) -> Vec<String> {
    let name = |monitor: &Monitor| {
        let Monitor { make, model, connector, .. } = monitor;
        match format!("{make} {model}").trim() {
            _ if is_built_in(monitor) => "Built-in Display".to_owned(),
            "" => connector.clone(),
            name => name.to_owned(),
        }
    };
    let names: Vec<_> = outputs.iter().map(|output| name(&output.monitor)).collect();
    let is_twin = |name: &String| names.iter().filter(|other| *other == name).count() > 1;
    let all = names.iter().zip(outputs);
    all.map(
        |(name, output)| {
            if is_twin(name) { format!("{name} ({})", output.monitor.connector) } else { name.clone() }
        },
    )
    .collect()
}

fn size_said(size: Size) -> String {
    format!("{} × {}", size.width, size.height)
}

fn rate_said(rate: u32) -> String {
    let said = format!("{:.2}", f64::from(rate) / 1000.);
    format!("{} Hz", said.trim_end_matches('0').trim_end_matches('.'))
}

fn scale_said(scale: f64) -> String {
    format!("{}%", (scale * 100.).round())
}

/// What is picked on the page, and what was changed there and not applied.
pub struct Displays {
    model: Entity<Model>,
    /// Those that the rest is of.
    monitors: Vec<Monitor>,
    picked: usize,
    noted: BTreeMap<usize, BTreeMap<&'static str, Option<Value>>>,
    /// The one that is dragged, and how far.
    moved: Option<(usize, (i32, i32))>,
    /// The colour profiles that are installed.
    profiles: Vec<PathBuf>,
    /// Why the last one was not added.
    not_added: Option<String>,
}

/// What a control of a row does with a new value.
type Put = Rc<dyn Fn(Option<Value>, &mut App)>;

/// Something that the user has set: its name in the file, its label, and what it is.
type Own = (&'static str, &'static str, Value);

/// One of the values in a list.
type Offered = (String, Option<Value>);

impl Displays {
    /// Nothing changed yet.
    pub fn new(model: Entity<Model>, cx: &mut Context<Self>) -> Self {
        cx.observe(&model, |this, _, cx| {
            this.look(cx);
            cx.notify();
        })
        .detach();
        let mut this = Self {
            model,
            monitors: Vec::new(),
            picked: 0,
            noted: BTreeMap::new(),
            moved: None,
            profiles: Vec::new(),
            not_added: None,
        };
        this.look(cx);
        let displays = cx.entity();
        nd::system::spawn(async { profiles::installed(&profiles::folders(|name| std::env::var_os(name)).1) }, {
            move |found, cx| {
                displays.update(cx, |this, cx| {
                    this.profiles = found;
                    cx.notify();
                });
            }
        });
        this
    }

    /// Forgets what is of displays that are no longer the same.
    fn look(&mut self, cx: &App) {
        let outputs = self.model.read(cx).outputs();
        let monitors: Vec<_> = outputs.iter().map(|output| output.monitor.clone()).collect();
        if monitors != self.monitors {
            let picked = self.monitors.get(self.picked);
            let is_on = |output: &Output| output.showing.is_some();
            self.picked = monitors
                .iter()
                .position(|monitor| Some(monitor) == picked)
                .or_else(|| outputs.iter().position(is_on))
                .unwrap_or(0);
            (self.monitors, self.moved) = (monitors, None);
            self.noted.clear();
        }
    }

    /// Whether there is something to apply.
    pub fn is_noted(&self) -> bool {
        !self.noted.is_empty()
    }

    /// Writes what was noted, and asks whether it can be seen.
    pub fn apply(&mut self, cx: &mut Context<Self>) {
        let all = std::mem::take(&mut self.noted);
        let all = all.into_iter().map(|(at, values)| (at, values.into_iter().collect())).collect();
        self.model.update(cx, |model, cx| model.arrange(all, true, cx));
        cx.notify();
    }

    /// Forgets it.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        self.noted.clear();
        cx.notify();
    }

    /// Gives the display that is picked a colour profile that is a file somewhere.
    fn add_profile(displays: &Entity<Self>, from: PathBuf, cx: &mut App) {
        let (at, displays) = (displays.read(cx).monitors.get(displays.read(cx).picked).cloned(), displays.clone());
        let added = async move {
            let (own, all) = profiles::folders(|name| std::env::var_os(name));
            let added = profiles::add(&from, own.as_deref(), &all);
            (added, profiles::installed(&all))
        };
        nd::system::spawn(added, move |(added, found), cx| {
            displays.update(cx, |this, cx| {
                this.profiles = found;
                let text = added.and_then(|file| {
                    file.into_os_string().into_string().map_err(|_| "The file name isn’t UTF-8.".to_owned())
                });
                match text {
                    // Another display can be picked by now.
                    Ok(file) if let Some(at) = this.monitors.iter().position(|one| Some(one) == at.as_ref()) => {
                        this.not_added = None;
                        let value = vec![(at, vec![("profile", Some(file.into()))])];
                        this.model.update(cx, |model, cx| model.arrange(value, false, cx));
                    }
                    Ok(_) => {}
                    Err(why) => this.not_added = Some(why),
                }
                cx.notify();
            });
        });
    }

    fn pick(&mut self, at: usize, cx: &mut Context<Self>) {
        self.not_added = None;
        self.picked = at;
        cx.notify();
    }

    /// Takes something away that the user has set.
    pub fn use_default(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some((name, _)) = HERE.iter().find(|(here, _)| *here == name) else { return };
        if *name == "place" {
            let all = (0..self.monitors.len()).map(|at| (at, vec![(*name, None)])).collect();
            self.model.update(cx, |model, cx| model.arrange(all, false, cx));
        } else {
            self.put(name, None, cx);
        }
    }

    /// Gives the one that is picked something else.
    fn put(&mut self, name: &'static str, to: Option<Value>, cx: &mut Context<Self>) {
        let at = self.picked;
        if ASKED.contains(&name) {
            let own = self.model.read(cx).displays().get(at).map(table).unwrap_or_default();
            let noted = self.noted.entry(at).or_default();
            noted.insert(name, to);
            if name == "mode" {
                // The rate is one of those that the other size has.
                noted.insert("rate", None);
            }
            noted.retain(|name, to| own.get(*name) != to.as_ref());
            self.noted.retain(|_, noted| !noted.is_empty());
        } else if name == "primary" && to == Some(true.into()) {
            // The first one that says so counts.
            let of = |one: usize| (one, vec![(name, to.clone().filter(|_| one == at))]);
            let all = (0..self.monitors.len()).map(of).collect();
            self.model.update(cx, |model, cx| model.arrange(all, false, cx));
        } else {
            self.model.update(cx, |model, cx| model.arrange(vec![(at, vec![(name, to)])], false, cx));
        }
        cx.notify();
    }

    /// Those with a part of the desktop, by their places in the list.
    fn areas(&self, cx: &App) -> Vec<(usize, Area)> {
        let model = self.model.read(cx);
        let displays = model.displays();
        let all = model.outputs().iter().enumerate();
        let own = |at: usize| displays.get(at).is_none_or(|display| used(display, at, model.outputs()) == Use::Extend);
        all.filter(|(at, _)| own(*at)).filter_map(|(at, output)| Some((at, Area::of(output)?))).collect()
    }

    /// Puts one of them somewhere else, and says of all where they are, for one without a place goes to the right.
    fn put_at(&mut self, at: usize, area: Area, cx: &mut Context<Self>) {
        let mut areas = self.areas(cx);
        areas.iter_mut().filter(|(one, _)| *one == at).for_each(|(_, was)| *was = area);
        let least = |side: fn(&Area) -> i32| areas.iter().map(|(_, area)| side(area)).min().unwrap_or(0);
        let (x, y) = (least(|area| area.x), least(|area| area.y));
        let place = |area: &Area| value(Place(area.x - x, area.y - y));
        let all = areas.iter().map(|(at, area)| (*at, vec![("place", place(area))])).collect();
        self.model.update(cx, |model, cx| model.arrange(all, false, cx));
        cx.notify();
    }

    /// Where the one that is dragged is to go.
    fn target(&self, areas: &[(usize, Area)], near: i32) -> Option<(usize, Area)> {
        let (at, (right, down)) = self.moved?;
        let (_, area) = areas.iter().find(|(one, _)| *one == at)?;
        let others: Vec<_> = areas.iter().filter(|(one, _)| *one != at).map(|(_, area)| *area).collect();
        Some((at, settled(Area { x: area.x + right, y: area.y + down, ..*area }, &others, near)))
    }

    /// What the user has set on this page: for each display its place, and what.
    fn changed(&self, cx: &App) -> Vec<(usize, Vec<Own>)> {
        let all = self.model.read(cx).displays().into_iter().enumerate().map(|(at, display)| {
            let own = table(&display);
            let is_own = |(name, label): &(&'static str, &'static str)| Some((*name, *label, own.get(*name)?.clone()));
            (at, HERE.iter().filter_map(is_own).collect::<Vec<_>>())
        });
        all.filter(|(_, own)| !own.is_empty()).collect()
    }

    /// The same as lines that say what a reset changes.
    pub fn lines(&self, cx: &App) -> Vec<String> {
        let names = names(self.model.read(cx).outputs());
        let lines = self.changed(cx).into_iter().flat_map(|(at, own)| {
            let name = names[at].clone();
            own.into_iter().map(move |(what, label, is)| format!("{label}, {name}: {} → Default", said(what, &is)))
        });
        lines.collect()
    }

    /// Takes all of that away.
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.noted.clear();
        let changed = self.changed(cx);
        let asks = changed.iter().flat_map(|(_, own)| own).any(|(name, ..)| ASKED.contains(name));
        let none = |(at, own): (usize, Vec<Own>)| (at, own.into_iter().map(|(name, ..)| (name, None)).collect());
        let all = changed.into_iter().map(none).collect();
        self.model.update(cx, |model, cx| model.arrange(all, asks, cx));
    }
}

/// What a display is for. The only one that is on stays on, whatever is said of it.
pub fn used(display: &Display, at: usize, outputs: &[Output]) -> Use {
    let is_last = outputs.iter().enumerate().all(|(other, output)| (other == at) == output.showing.is_some());
    display.r#use.filter(|_| !is_last && outputs.len() > 1).unwrap_or(Use::Extend)
}

/// Whether the window that takes a scale back is all to be seen with it, in each of these sizes as it is turned.
fn has_room(scale: f64, all: &[(Size, Turn)]) -> bool {
    let has_room = |(Size { width, height }, turn): &(Size, Turn)| {
        let (width, height) = if is_upright(*turn) { (height, width) } else { (width, height) };
        f64::from(*width) / scale >= 800. && f64::from(*height) / scale >= 480.
    };
    scale <= 1. || all.iter().all(has_room)
}

/// A value as a reset names it.
fn said(name: &str, value: &Value) -> String {
    match (name, value) {
        ("scale", _) => value.as_float().map_or_else(|| value.to_string(), scale_said),
        ("rate", _) => value.as_float().map_or_else(|| value.to_string(), |rate| rate_said((rate * 1000.) as u32)),
        ("mode", Value::String(size)) => size.replace('x', " × "),
        ("place", _) => "Your Own".into(),
        ("profile", Value::String(file)) if file.is_empty() => "None".into(),
        ("profile", Value::String(file)) => profiles::name(Path::new(file)),
        ("white-point", _) => format!("{value} K"),
        ("transform", _) => {
            let turn = |(turn, _): &&(Turn, &str)| self::value(*turn).as_ref() == Some(value);
            TURNS.iter().find(turn).map_or_else(|| value.to_string(), |(_, label)| (*label).into())
        }
        (_, Value::Boolean(is_on)) => if *is_on { "On" } else { "Off" }.into(),
        ("use", Value::String(text)) => {
            USES.iter().find(|(is, _)| *is == text).map_or(text.clone(), |(_, l)| (*l).into())
        }
        ("vrr", Value::String(text)) => {
            VARIES.iter().find(|(is, _)| *is == text).map_or(text.clone(), |(_, l)| (*l).into())
        }
        _ => value.to_string(),
    }
}

const USES: [(&str, &str); 3] = [("extend", "Extended Display"), ("mirror", "Mirror"), ("off", "Off")];
const VARIES: [(&str, &str); 3] = [("always", "Always"), ("games", "In Games"), ("off", "Off")];

/// The groups of the page.
pub fn groups(displays: &Entity<Displays>, is_narrow: bool, is_marked: bool, cx: &App) -> Vec<prefs::Group> {
    let this = displays.read(cx);
    let model = this.model.read(cx);
    let (outputs, at) = (model.outputs(), this.picked);
    let (Some(output), Some(own)) = (outputs.get(at), model.displays().get(at).cloned()) else { return Vec::new() };
    let is_locked = model.broken().is_some_and(|(_, is_locked)| is_locked);
    let mut groups = Vec::new();
    if outputs.len() > 1 {
        let has_place = model.displays().iter().any(|display| display.place.is_some());
        let dot = has_place.then(|| dot("place", "Arrangement", is_locked, cx));
        let arrangement =
            prefs::group(Some("Arrangement".into())).above(arrangement(displays, is_narrow, is_locked, cx));
        groups.push(arrangement.beside(dot));
    }
    let name = names(outputs)[at].clone();
    let noted = this.noted.get(&at);
    let display =
        with(&own, noted.into_iter().flatten().map(|(name, to)| (*name, to.clone())).collect::<Vec<_>>().iter());
    let rows = Rows { displays, at, name: name.clone(), output, own: table(&own), display, is_locked, cx };
    let mut group = prefs::group(Some(name.into())).rows(rows.all(&this.areas(cx)));
    if outputs.len() > 1 {
        group = group.number(at + 1);
    }
    groups.push(group);
    // All of them are one setting, which is where they begin.
    let first = groups.remove(0).target("display-row".into(), is_marked);
    groups.insert(0, first);
    groups
}

/// A dot beside what the user has set, with the way back.
fn dot(name: &'static str, label: &str, is_locked: bool, cx: &App) -> AnyElement {
    let menu = move |menu: ContextMenu| {
        let menu = menu.heading("Set by you");
        if is_locked { menu } else { menu.item("Use Default", UseDisplayDefault(name.into())) }
    };
    prefs::dot(format!("display-{name}-origin"), format!("{label}, set by you, options"), menu, cx)
}

/// What the rows of a display are made from.
struct Rows<'a> {
    displays: &'a Entity<Displays>,
    at: usize,
    name: String,
    output: &'a Output,
    /// What the file says of it.
    own: Table,
    /// The same with what is noted.
    display: Display,
    is_locked: bool,
    cx: &'a App,
}

impl Rows<'_> {
    fn all(&self, areas: &[(usize, Area)]) -> Vec<AnyElement> {
        let model = self.displays.read(self.cx).model.read(self.cx);
        let is_on = |output: &&Output| output.showing.is_some();
        let (is_one, on) = (model.outputs().len() == 1, model.outputs().iter().filter(is_on).count());
        let used = used(&self.display, self.at, model.outputs());
        let mut rows = Vec::new();
        if !is_one {
            let is_last = on == 1 && self.output.showing.is_some();
            rows.push(self.r#use(used, is_last, model.not_arranged()));
        }
        if used == Use::Off || self.output.modes.is_empty() {
            return rows;
        }
        if used != Use::Mirror && !is_one {
            rows.push(self.primary(&model.displays(), model.outputs()));
            rows.extend(self.position(areas));
        }
        rows.push(self.mode(model.not_arranged().filter(|_| is_one)));
        if used != Use::Mirror {
            rows.push(self.scale());
        }
        rows.extend([self.rate(), self.turn()]);
        let showing = self.output.showing;
        if self.display.vrr.is_some() || showing.is_some_and(|showing| showing.varies) {
            let to = |(is, label): &(&str, &str)| ((*label).to_owned(), Some((*is).into()));
            let offered = [("Automatic".to_owned(), None)].into_iter().chain(VARIES.iter().map(to));
            let is = |vary: Vary| value(vary);
            rows.push(self.list("vrr", offered.collect(), self.display.vrr.and_then(is)));
        }
        rows.push(self.toggle("oled", self.display.oled == Some(true), false));
        if used != Use::Mirror {
            rows.extend([self.profile(), self.white()]);
        }
        rows
    }

    fn label(name: &str) -> &'static str {
        HERE.iter().find(|(here, _)| *here == name).map_or("", |(_, label)| label)
    }

    fn put(&self, name: &'static str) -> Put {
        let displays = self.displays.clone();
        Rc::new(move |to, cx| displays.update(cx, |displays, cx| displays.put(name, to, cx)))
    }

    fn row(&self, name: &'static str) -> prefs::Row {
        let label = Self::label(name);
        let is_own = self.own.contains_key(name);
        let row = prefs::row(format!("display-{name}-row"), label);
        row.beside(is_own.then(|| dot(name, label, self.is_locked, self.cx)))
    }

    /// A row with a list, in which what is now is picked.
    fn list(&self, name: &'static str, offered: Vec<Offered>, now: Option<Value>) -> AnyElement {
        let list = self.select(name, offered, now, self.is_locked);
        self.row(name).control(list).build(self.cx)
    }

    fn select(&self, name: &'static str, offered: Vec<Offered>, now: Option<Value>, is_locked: bool) -> Select {
        let picked = offered.iter().position(|(_, value)| *value == now).unwrap_or(0);
        let put = self.put(name);
        let labels: Vec<_> = offered.iter().map(|(label, _)| label.clone()).collect();
        select(format!("display-{name}"), labels)
            .selected(picked)
            .label(format!("{}, {}", Self::label(name), self.name))
            .tab_stop(!is_locked)
            .disabled(is_locked)
            .on_change(move |to: &SelectChanged, _, cx| {
                if let Some((_, value)) = offered.get(to.index) {
                    put(value.clone(), cx);
                }
            })
    }

    fn toggle(&self, name: &'static str, is_on: bool, is_fixed: bool) -> AnyElement {
        let put = self.put(name);
        let control = switch(format!("display-{name}"))
            .label(format!("{}, {}", Self::label(name), self.name))
            .checked(is_on)
            .tab_stop(!(self.is_locked || is_fixed))
            .disabled(self.is_locked || is_fixed)
            .on_toggle(move |to: &Toggled, _, cx| put(to.checked.then(|| true.into()), cx));
        self.row(name).control(control).build(self.cx)
    }

    fn r#use(&self, used: Use, is_last: bool, trouble: Option<&str>) -> AnyElement {
        let offered = USES.map(|(is, label)| (label.to_owned(), Some(is.into()))).to_vec();
        let now = value(used);
        let help =
            trouble.map(not_saved).or_else(|| is_last.then(|| "The only display that is on stays on.".to_owned()));
        let list = self.select("use", offered, now, self.is_locked || is_last);
        self.row("use").help(help).control(list).build(self.cx)
    }

    fn profile(&self) -> AnyElement {
        let this = self.displays.read(self.cx);
        let own = self.display.profile.as_deref();
        let given = own.filter(|file| !file.as_os_str().is_empty() && !this.profiles.iter().any(|one| one == file));
        let files: Vec<_> = this.profiles.iter().map(PathBuf::as_path).chain(given).collect();
        let is_twin = |name: &str| files.iter().filter(|file| profiles::name(file) == name).count() > 1;
        // Two of the same name have their folders for it.
        let called = |file: &Path| match (profiles::name(file), file.parent()) {
            (name, Some(folder)) if is_twin(&name) => format!("{name} ({})", folder.display()),
            (name, _) => name,
        };
        let offered = files.iter().filter_map(|file| Some((called(file), Some(file.to_str()?.into()))));
        let mut offered: Vec<Offered> =
            [("Automatic".to_owned(), None), ("None".to_owned(), Some("".into()))].into_iter().chain(offered).collect();
        let now = own.and_then(Path::to_str).map(Into::into);
        let picked = offered.iter().position(|(_, value)| *value == now).unwrap_or(0);
        offered.push(("Add Profile…".to_owned(), None));
        let (put, displays) = (self.put("profile"), self.displays.clone());
        let labels: Vec<_> = offered.iter().map(|(label, _)| label.clone()).collect();
        let list = select("display-profile", labels)
            .selected(picked)
            .label(format!("{}, {}", Self::label("profile"), self.name))
            .tab_stop(!self.is_locked)
            .disabled(self.is_locked)
            .on_change(move |to: &SelectChanged, window, cx| {
                if to.index + 1 == offered.len() {
                    let displays = displays.clone();
                    let dialog = OpenDialog::file().prompt("Add Color Profile").extensions(profiles::ENDS);
                    dwerg_setup_ui::chooser::open("display-profile", window, cx, dialog, move |chosen, cx| {
                        if let Some(file) = chosen {
                            Displays::add_profile(&displays, file, cx);
                        }
                    });
                } else if let Some((_, value)) = offered.get(to.index) {
                    put(value.clone(), cx);
                }
            });
        self.row("profile")
            .help(this.not_added.clone())
            .help(dwerg_setup_ui::chooser::error("display-profile", self.cx))
            .control(list)
            .build(self.cx)
    }

    fn white(&self) -> AnyElement {
        let now = self.display.white_point.map(i64::from);
        let mut offered: Vec<_> = WHITES.map(|(kelvin, label)| (kelvin, label.to_owned())).into();
        if let Some(now) = now.filter(|now| WHITES.iter().all(|(kelvin, _)| kelvin != now)) {
            offered.push((now, format!("{now} K")));
            offered.sort_unstable_by_key(|(kelvin, _)| *kelvin);
        }
        let offered = offered.into_iter().map(|(kelvin, label)| (label, Some(Value::Integer(kelvin))));
        let offered = [("Automatic".to_owned(), None)].into_iter().chain(offered).collect();
        self.list("white-point", offered, now.map(Value::Integer))
    }

    /// The switch of the primary display can only be turned on: another one is made it instead.
    fn primary(&self, displays: &[Display], outputs: &[Output]) -> AnyElement {
        let is_there = |at: &usize| outputs[*at].showing.is_some();
        let mut there = (0..outputs.len()).filter(is_there);
        let said = there.clone().find(|at| displays[*at].primary == Some(true));
        let is_it = said.or_else(|| there.next()) == Some(self.at);
        self.toggle("primary", is_it, is_it)
    }

    fn position(&self, areas: &[(usize, Area)]) -> Option<AnyElement> {
        let (_, area) = *areas.iter().find(|(at, _)| *at == self.at)?;
        let others: Vec<_> = areas.iter().filter(|(at, _)| *at != self.at).copied().collect();
        if others.is_empty() {
            return None;
        }
        let places = others.iter().flat_map(|(at, _)| SIDES.map(|(side, label)| (side, *at, label)));
        let places: Vec<_> = places.collect();
        let labels: Vec<_> = places.iter().map(|(_, at, label)| format!("{label} {}", at + 1)).collect();
        let now = beside(area, &others);
        let picked = places.iter().position(|(side, at, _)| now == Some((*side, *at))).unwrap_or(0);
        let displays = self.displays.clone();
        let list = select("display-position", labels)
            .selected(picked)
            .label(format!("Position, {}", self.name))
            .tab_stop(!self.is_locked)
            .disabled(self.is_locked)
            .on_change(move |to: &SelectChanged, _, cx| {
                let Some((side, at, _)) = places.get(to.index) else { return };
                let Some((_, other)) = others.iter().find(|(one, _)| one == at) else { return };
                let moved = Area { x: other.x, y: other.y, ..area }.at(*side, other);
                let rest: Vec<_> = others.iter().map(|(_, area)| *area).collect();
                let to = settled(moved, &rest, 0);
                displays.update(cx, |displays, cx| displays.put_at(displays.picked, to, cx));
            });
        Some(prefs::row("display-position-row".into(), "Position").control(list).build(self.cx))
    }

    /// The mode that it has, or would have with what is noted.
    fn now(&self) -> Option<Mode> {
        let modes = &self.output.modes;
        let shown = self.output.showing.and_then(|showing| showing.mode);
        let best = modes.iter().find(|mode| mode.is_preferred).or_else(|| modes.first()).copied();
        let is_noted = |name: &str| self.own.get(name) != table(&self.display).get(name);
        let size = match self.display.mode {
            Some(size) => size,
            None if is_noted("mode") => best?.size,
            None => shown.or(best)?.size,
        };
        let of_size = modes.iter().filter(|mode| mode.size == size);
        let highest = of_size.clone().max_by_key(|mode| mode.rate).copied();
        let near = |rate: f64| {
            let far = |mode: &&Mode| (f64::from(mode.rate) - rate * 1000.).abs() as u64;
            of_size.clone().min_by_key(far).copied()
        };
        let shown = shown.filter(|mode| mode.size == size && !is_noted("rate"));
        self.display.rate.and_then(near).or(shown).or(highest)
    }

    fn mode(&self, trouble: Option<&str>) -> AnyElement {
        let mut sizes: Vec<_> = self.output.modes.iter().map(|mode| mode.size).collect();
        sizes.sort_by_key(|size| std::cmp::Reverse((u32::from(size.width) * u32::from(size.height), size.width)));
        sizes.dedup();
        let offered = sizes.into_iter().map(|size| (size_said(size), value(size)));
        let offered = [("Automatic".to_owned(), None)].into_iter().chain(offered).collect();
        let list = self.select("mode", offered, self.now().and_then(|mode| value(mode.size)), self.is_locked);
        self.row("mode").help(trouble.map(not_saved)).control(list).build(self.cx)
    }

    fn rate(&self) -> AnyElement {
        let now = self.now();
        let modes = self.output.modes.iter().filter(|mode| now.is_some_and(|now| now.size == mode.size));
        let mut rates: Vec<_> = modes.map(|mode| mode.rate).collect();
        rates.sort_unstable_by(|one, other| other.cmp(one));
        rates.dedup();
        let of = |rate: u32| Some(Value::Float(f64::from(rate) / 1000.));
        let offered = rates.into_iter().map(|rate| (rate_said(rate), of(rate)));
        let offered = [("Automatic".to_owned(), None)].into_iter().chain(offered).collect();
        self.list("rate", offered, now.and_then(|mode| of(mode.rate)))
    }

    fn scale(&self) -> AnyElement {
        let shown = self.output.showing.map(|showing| showing.scale);
        let now = self.display.scale.or(shown).unwrap_or(1.);
        // It is written at once, and another size only after "Apply".
        let live = self.output.showing.and_then(|showing| Some((showing.mode?.size, showing.turn)));
        let next = self.now().map(|mode| (mode.size, self.display.transform.unwrap_or(Turn::Normal)));
        let both: Vec<_> = [live, next].into_iter().flatten().collect();
        let mut scales: Vec<_> = SCALES.into_iter().filter(|scale| has_room(*scale, &both)).collect();
        if scales.iter().all(|scale| (scale - now).abs() > 0.004) {
            scales.push(now);
            scales.sort_by(f64::total_cmp);
        }
        let picked = scales.iter().find(|scale| (**scale - now).abs() <= 0.004).copied();
        let offered = scales.into_iter().map(|scale| (scale_said(scale), Some(Value::Float(scale))));
        let offered = [("Automatic".to_owned(), None)].into_iter().chain(offered).collect();
        self.list("scale", offered, picked.map(Value::Float))
    }

    fn turn(&self) -> AnyElement {
        let of = |turn: Turn| value(turn).filter(|_| turn != Turn::Normal);
        let offered = TURNS.iter().map(|(turn, label)| ((*label).to_owned(), of(*turn))).collect();
        self.list("transform", offered, of(self.display.transform.unwrap_or(Turn::Normal)))
    }
}

/// Why a change of a display is not in the file.
pub fn not_saved(trouble: &str) -> String {
    format!("Couldn’t save this change: {trouble}.")
}

/// The displays as they stand, to pick one and to drag it.
fn arrangement(displays: &Entity<Displays>, is_narrow: bool, is_locked: bool, cx: &App) -> AnyElement {
    let this = displays.read(cx);
    let theme = cx.theme();
    let areas = this.areas(cx);
    let all = this.model.read(cx).outputs();
    let names = names(all);
    let room = if is_narrow { (380., 160.) } else { (540., 164.) };
    let least = |side: fn(&Area) -> i32| areas.iter().map(|(_, area)| side(area)).min().unwrap_or(0);
    let most = |side: fn(&Area) -> i32| areas.iter().map(|(_, area)| side(area)).max().unwrap_or(1);
    let (x, y) = (least(|area| area.x), least(|area| area.y));
    let (width, height) = (most(Area::right) - x, most(Area::bottom) - y);
    let share = (room.0 / width.max(1) as f32).min(room.1 / height.max(1) as f32);
    let near = (12. / share) as i32;
    let put = |area: &Area| {
        let [left, top, wide, high] =
            [area.x - x, area.y - y, area.width, area.height].map(|length| length as f32 * share);
        // What is between them only tells them apart.
        div().absolute().left(px(left + 3.)).top(px(top + 3.)).w(px(wide - 6.)).h(px(high - 6.))
    };
    let target = this.target(&areas, near);
    let tiles = areas.iter().map(|(at, area)| {
        let at = *at;
        let (right, down) = this.moved.filter(|(one, _)| *one == at).map_or((0, 0), |(_, by)| by);
        let is_picked = at == this.picked;
        let ring = div().absolute().inset(px(-4.)).rounded(px(9.)).border(px(3.)).border_color(theme.accent);
        let number = text((at + 1).to_string()).text_size(px(26.)).font_weight(FontWeight::EXTRA_BOLD);
        let number =
            h_flex().absolute().inset_0().justify_center().items_center().child(number.text_color(gpui::white()));
        let shade = div().absolute().inset_0().rounded(px(6.)).bg(gpui::black().opacity(0.18));
        let picture = Backdrop::of(WALLPAPER, this.model.read(cx)).draw(px(6.), &this.model);
        let face = div().relative().size_full().child(picture).child(shade).child(number);
        let to = displays.clone();
        let key = format!("display-{}", at + 1);
        let button = icon_button(key.clone(), Icon::Circle)
            .tooltip(format!("{}, {}", at + 1, names[at]))
            .checked(is_picked)
            .focusable()
            .on_click(move |_: &ClickEvent, _, cx| to.update(cx, |displays, cx| displays.pick(at, cx)));
        let (tapped, dragged) = (displays.clone(), displays.clone());
        let tile = put(&Area { x: area.x + right, y: area.y + down, ..*area })
            .children(is_picked.then_some(ring))
            .child(prefs::preview_button(key, button, face).size_full())
            .on_tap(move |_, _, cx| tapped.update(cx, |displays, cx| displays.pick(at, cx)));
        if is_locked || areas.len() < 2 {
            return tile;
        }
        tile.on_drag(move |drag: &DragEvent, _, cx| {
            let by = [drag.translation.x, drag.translation.y].map(|length| (length / share) as i32);
            dragged.update(cx, |displays, cx| {
                displays.picked = at;
                displays.moved = Some((at, (by[0], by[1])));
                match drag.phase {
                    GesturePhase::Ended => {
                        let to = displays.target(&displays.areas(cx), near);
                        displays.moved = None;
                        if let Some((at, area)) = to {
                            displays.put_at(at, area, cx);
                        }
                    }
                    GesturePhase::Cancelled => displays.moved = None,
                    _ => {}
                }
                cx.notify();
            });
        })
    });
    let line = |(_, area): (usize, Area)| {
        put(&area).rounded(px(6.)).border(px(2.)).border_color(theme.accent).bg(theme.accent.opacity(0.15))
    };
    let mut tiles: Vec<_> = target.map(line).into_iter().chain(tiles).collect();
    // The one that is dragged is over the others.
    if let Some(at) = this.moved.and_then(|(at, _)| areas.iter().position(|(one, _)| *one == at)) {
        let dragged = tiles.remove(at + 1);
        tiles.push(dragged);
    }
    let desk = div().relative().w(px(width as f32 * share)).h(px(height as f32 * share)).children(tiles);
    // Those without a part of the desktop are reached here.
    let dark = (0..all.len()).filter(|at| areas.iter().all(|(one, _)| one != at)).map(|at| {
        let to = displays.clone();
        button(format!("display-{}", at + 1), format!("{} · {}", at + 1, names[at]))
            .focusable()
            .on_click(move |_: &ClickEvent, _, cx| to.update(cx, |displays, cx| displays.pick(at, cx)))
    });
    let dark: Vec<_> = dark.collect();
    let ground = h_flex()
        .id("arrangement")
        .role(Role::Group, "Arrangement")
        .w_full()
        .h(px(212.))
        .justify_center()
        .items_center()
        .rounded(px(12.))
        .border(px(1.))
        .border_color(theme.separator)
        .bg(theme.text.primary.opacity(0.05))
        .child(desk);
    let mut column = v_flex().w_full().gap(px(8.)).child(ground);
    if !dark.is_empty() {
        column = column.child(h_flex().w_full().flex_wrap().gap(px(8.)).children(dark));
    }
    column.into_any_element()
}

/// Asks whether the displays can be seen.
pub fn question(model: &Entity<Model>, cx: &App) -> Option<AnyElement> {
    let Asked { seconds, trouble, .. } = model.read(cx).asks()?;
    let answer = |keeps: bool| {
        let model = model.clone();
        move |cx: &mut App| model.update(cx, |model, cx| model.answer(keeps, cx))
    };
    let (keep, revert, leave) = (answer(true), answer(false), answer(false));
    let left = if *seconds == 1 { "1 second".to_owned() } else { format!("{seconds} seconds") };
    let body = match trouble {
        Some(trouble) => format!("Your previous settings couldn’t be restored yet: {trouble}."),
        None => format!("Your previous settings will return in {left}."),
    };
    let body = text(body).text_color(cx.theme().text.secondary).text_center();
    let buttons = h_flex()
        .w_full()
        .gap(px(12.))
        .child(
            button("display-revert", "Revert").flex_1().focusable().on_click(move |_: &ClickEvent, _, cx| revert(cx)),
        )
        .child(
            button("display-keep", "Keep Changes")
                .variant(ButtonVariant::Accent)
                .flex_1()
                .focusable()
                .on_click(move |_: &ClickEvent, _, cx| keep(cx)),
        );
    let surface = &cx.theme().surface;
    let card = v_flex()
        .w(px(380.))
        .rounded(px(14.))
        .bg(surface.base.blend(surface.overlay))
        .p(px(24.))
        .gap(px(12.))
        .items_center()
        .child(text("Keep Display Changes?").text_size(px(18.)).font_weight(FontWeight::BOLD))
        .child(body)
        .child(div().h(px(6.)))
        .child(buttons);
    let inside = v_flex().size_full().justify_center().items_center().child(card);
    Some(cover("display-question").on_dismiss(move |_, _, cx| leave(cx)).child(inside).into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT: Area = Area { x: 0, y: 0, width: 1920, height: 1080 };

    #[test]
    fn a_display_that_is_let_go_of_touches_another_one_and_covers_none() {
        let small = Area { x: 1700, y: 100, width: 1280, height: 800 };
        assert_eq!(settled(small, &[LEFT], 0), Area { x: 1920, ..small });
        assert_eq!(settled(small, &[LEFT], 200), Area { x: 1920, y: 140, ..small }, "the middles are in line");
        let far = Area { x: 9000, y: -9000, ..small };
        assert_eq!(settled(far, &[LEFT], 0), Area { x: 1919, y: -800, ..small });
        let right = Area { x: 1920, ..LEFT };
        let between = Area { x: 1500, y: 700, ..small };
        assert_eq!(settled(between, &[LEFT, right], 0), Area { y: 1080, ..between }, "there is no room between them");
    }

    #[test]
    fn a_scale_leaves_room_for_the_window_that_changes_it() {
        let size = |width, height, turn| (Size { width, height }, turn);
        let last = |all: &[_]| SCALES.into_iter().rfind(|scale| has_room(*scale, all)).unwrap();
        let large = size(3840, 2160, Turn::Normal);
        assert_eq!(last(&[large]), 4.);
        assert_eq!(last(&[size(1920, 1080, Turn::Normal)]), 2.25);
        assert_eq!(last(&[size(1920, 1080, Turn::Quarter)]), 1.25, "it is as narrow as it was low");
        assert_eq!(last(&[size(1280, 800, Turn::Normal)]), 1.5);
        assert_eq!(last(&[size(1280, 800, Turn::Normal), large]), 1.5, "the large one is not applied");
        assert_eq!(last(&[size(640, 480, Turn::Normal)]), 1., "without a scale it is always to be had");
    }

    #[test]
    fn it_is_known_beside_which_one_a_display_is() {
        let of = |x, y| beside(Area { x, y, width: 1280, height: 800 }, &[(3, LEFT)]);
        assert_eq!(of(1920, 0), Some((Side::Right, 3)));
        assert_eq!(of(-1280, 500), Some((Side::Left, 3)));
        assert_eq!(of(0, -800), Some((Side::Above, 3)));
        assert_eq!(of(300, 1080), Some((Side::Below, 3)));
        assert_eq!(of(1920, 1080), None, "a corner is no side");
    }

    #[test]
    fn rates_and_scales_are_said_without_needless_digits() {
        assert_eq!([rate_said(60_000), rate_said(59_940), rate_said(143_856)], ["60 Hz", "59.94 Hz", "143.86 Hz"]);
        assert_eq!([scale_said(1.), scale_said(1.25)], ["100%", "125%"]);
    }
}
