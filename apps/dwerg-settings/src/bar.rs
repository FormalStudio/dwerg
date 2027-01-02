//! The bar and the dock: the edge of the bar as pictures, and the lists of tiles and of pinned apps.

use std::{path::PathBuf, rc::Rc};

use dwerg_services::apps::{Apps, Session, folders};
use dwerg_settings::{PinChange, Record, of_pin};
use nd::{
    components::{ContextMenu, MenuItem},
    prelude::*,
    theme::{Palette, Preset, Scheme},
};
use toml::Value;

use crate::{
    Model,
    appearance::Backdrop,
    control::{Now, Set, pictures},
    nearby, prefs,
    row::{dot, trouble},
    windows::window,
};

pub const EDGE: &str = "bar.edge";
pub const PINNED: &str = "dock.pinned";
pub const TILES: &str = "quick-settings.tiles";

const NEARBY: &str = "nearby";

/// What the tiles of the shell are called.
const NAMES: [(&str, &str); 12] = [
    ("wired", "Wired"),
    ("wi-fi", "Wi-Fi"),
    ("vpn", "VPN"),
    ("bluetooth", "Bluetooth"),
    ("power-mode", "Power Mode"),
    ("night-light", "Night Light"),
    ("dark-style", "Dark Style"),
    ("do-not-disturb", "Do Not Disturb"),
    ("keep-awake", "Keep Awake"),
    ("keyboard-light", "Keyboard Light"),
    ("airplane-mode", "Airplane Mode"),
    (NEARBY, "Nearby"),
];

/// Tiles that the shell has not yet. They keep their places in the list.
const WAITING: [&str; 1] = ["window-layout"];

/// Whether a tile is not there, for now or on this computer. Its place in the list is kept.
fn is_missing(id: &str, model: &Model) -> bool {
    WAITING.contains(&id) || id == NEARBY && matches!(model.nearby().0, nearby::Now::Absent | nearby::Now::Unsupported)
}

/// Moves a pinned app by one place, or takes it away.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = settings, no_json)]
pub enum Pin {
    Up(String),
    Down(String),
    Take(String),
}

/// An app that is installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    /// The name of its desktop file, which is what the settings have.
    pub id: String,
    pub name: String,
    /// What its windows say that they are of.
    pub class: String,
    /// The file of its icon.
    pub icon: Option<PathBuf>,
}

impl Program {
    /// Those that can be started, by their names. It reads many files.
    pub fn all() -> Vec<Self> {
        let variable = |name: &str| std::env::var(name).ok();
        let apps = Apps::read(&folders(variable), &Session::new(variable));
        let mut all: Vec<_> = apps
            .iter()
            .filter(|app| app.shown)
            .map(|app| Self {
                id: app.id.clone(),
                name: app.name.clone(),
                class: class(&app.id, &app.class),
                icon: nd::icons::app_icon(&app.icon, 32, 2),
            })
            .collect();
        all.sort_by_cached_key(|app| (app.name.to_lowercase(), app.id.clone()));
        all
    }

    /// Whether every word of a text is in one of its names.
    pub(crate) fn has(&self, text: &str) -> bool {
        let own = format!("{} {} {}", self.name, self.id, self.class).to_lowercase();
        text.to_lowercase().split_whitespace().all(|word| own.contains(word))
    }
}

/// The class in a desktop file is that of X11, which many write with a capital where Wayland has the id.
fn class(id: &str, class: &str) -> String {
    if class.is_empty() || class.eq_ignore_ascii_case(id) { id } else { class }.to_owned()
}

/// Whether it is one of the two lists that are chosen here.
pub fn has_page(record: &Record) -> bool {
    matches!(&*record.key, PINNED | TILES)
}

/// How many there are in a list.
pub fn said(key: &str, value: Option<&Value>, model: &Model) -> String {
    let what = if key == PINNED { "App" } else { "Tile" };
    match names(key, value).iter().filter(|name| key == PINNED || !is_missing(name, model)).count() {
        0 => "None".into(),
        1 => format!("1 {what}"),
        many => format!("{many} {what}s"),
    }
}

/// The names in the list of a key, once each. An app has two: with its ending and without.
fn names(key: &str, value: Option<&Value>) -> Vec<String> {
    let is_same = |one: &str, other: &str| if key == PINNED { of_pin(one) == of_pin(other) } else { one == other };
    let mut names: Vec<String> = Vec::new();
    for name in value.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
        if !names.iter().any(|other| is_same(other, name)) {
            names.push(name.into());
        }
    }
    names
}

fn put(key: &str, names: Vec<String>, model: &mut Model, cx: &mut Context<Model>) {
    model.set(key, Some(Value::Array(names.into_iter().map(Value::String).collect())), cx);
}

/// The edges as pictures of a display beside each other.
pub fn edges(now: &Now<'_>, is_narrow: bool, set: &Set, model: &Entity<Model>, cx: &App) -> AnyElement {
    let state = model.read(cx);
    let is_dark = cx.theme().is_dark();
    let palette = Palette::baked_for(Preset::Adwaita, if is_dark { Scheme::Dark } else { Scheme::Light });
    pictures(now, if is_narrow { 90. } else { 144. }, set, cx, |edge| {
        let mark = |width: f32| div().w(px(width)).h(px(3.)).rounded_full().bg(gpui::white().opacity(0.85));
        let bar = h_flex()
            .absolute()
            .left(px(0.))
            .right(px(0.))
            .h(px(11.))
            .px(px(6.))
            .items_center()
            .justify_between()
            .bg(gpui::black())
            .children([mark(12.), mark(22.), mark(16.)]);
        let (bar, top) = if edge == "bottom" { (bar.bottom(px(0.)), 0.14) } else { (bar.top(px(0.)), 0.22) };
        let backdrop = Backdrop::of_style(is_dark, state).draw(px(9.), model);
        let inside = div().absolute().inset_0().overflow_hidden().rounded(px(9.));
        div()
            .relative()
            .size_full()
            .child(backdrop)
            .child(inside.child(window(&palette, 0.2, top, 0.6, 0.62)).child(bar))
    })
}

/// One of a list that has an order and of which each can be off, with the list as each of its buttons makes it.
pub struct Ordered {
    pub key: &'static str,
    pub id: String,
    pub label: String,
    pub picture: Option<AnyElement>,
    pub is_on: bool,
    /// One place up, and one down.
    pub ways: [Option<Vec<String>>; 2],
    pub turned: Vec<String>,
}

impl Ordered {
    pub fn row(self, is_locked: bool, model: &Entity<Model>, cx: &App) -> AnyElement {
        let Self { key, id, label, picture, is_on, ways: [up, down], turned } = self;
        let put = |names: Vec<String>| {
            let model = model.clone();
            move |cx: &mut App| model.update(cx, |model, cx| put(key, names.clone(), model, cx))
        };
        let step = |way: &str, icon: Icon, names: Option<Vec<String>>| {
            let is_end = names.is_none();
            let put = put(names.unwrap_or_default());
            icon_button(format!("{id}-{}", way.to_lowercase()), icon)
                .tooltip(format!("Move {label} {way}"))
                .tab_stop(!(is_locked || is_end))
                .disabled(is_locked || is_end)
                .on_click(move |_: &ClickEvent, _, cx| put(cx))
        };
        let up = step("Up", Icon::symbolic("go-up-symbolic", Icon::ChevronUp), up);
        let down = step("Down", Icon::symbolic("go-down-symbolic", Icon::ChevronDown), down);
        let turn = Rc::new(put(turned));
        let press = turn.clone();
        let control = switch(id.clone())
            .label(format!("Show {label}"))
            .checked(is_on)
            .tab_stop(!is_locked)
            .disabled(is_locked)
            .on_toggle(move |_: &Toggled, _, cx| turn(cx));
        let row = prefs::row(format!("{id}-row"), label)
            .before(picture)
            .control(h_flex().flex_none().gap(px(6.)).items_center().child(up).child(down).child(control));
        if is_locked { row } else { row.on_change(move |cx| press(cx)) }.build(cx)
    }
}

/// A row for each tile, those that are shown first and in their order.
pub fn tiles(record: &Record, is_locked: bool, model: &Entity<Model>, cx: &App) -> Vec<AnyElement> {
    let state = model.read(cx);
    let written = names(TILES, state.now(TILES));
    let on: Vec<_> = written.iter().filter(|id| !is_missing(id, state)).cloned().collect();
    let off = NAMES.iter().map(|(id, _)| (*id).to_owned()).filter(|id| !on.contains(id) && !is_missing(id, state));
    let all: Vec<_> = on.iter().cloned().chain(off).collect();
    let row = |(at, id): (usize, &String)| {
        // A plugin can bring one that has no name here.
        let label = NAMES.iter().find(|(name, _)| name == id).map_or(&**id, |(_, label)| label).to_owned();
        let is_on = at < on.len();
        let step = |to: Option<usize>| {
            let to = to.filter(|to| is_on && *to < on.len())?;
            let mut names = written.clone();
            let place = |id: &String| written.iter().position(|name| name == id);
            names.swap(place(id)?, place(&on[to])?);
            Some(names)
        };
        let mut turned = written.clone();
        if is_on {
            turned.retain(|name| name != id);
        } else {
            turned.push(id.clone());
        }
        let ways = [step(at.checked_sub(1)), step(Some(at + 1))];
        Ordered { key: TILES, id: format!("tile-{id}"), label, picture: None, is_on, ways, turned }
            .row(is_locked, model, cx)
    };
    let rows: Vec<_> = all.iter().enumerate().map(row).collect();
    let mut parts: Vec<_> = trouble(TILES, model, cx).into_iter().collect();
    parts.push(prefs::group(Some("Tiles".into())).beside(dot(record, state, cx)).rows(rows).build(cx));
    parts
}

pub fn change_pins(what: &Pin, model: &mut Model, cx: &mut Context<Model>) {
    let pins = names(PINNED, model.now(PINNED));
    let (Pin::Up(id) | Pin::Down(id) | Pin::Take(id)) = what;
    // The list may have changed since the menu was opened.
    let Some(at) = pins.iter().position(|pin| of_pin(pin) == of_pin(id)) else { return };
    let before = |other: usize| PinChange::Put { id: id.clone(), before: pins.get(other).cloned() };
    let change = match what {
        Pin::Up(_) if at == 0 => return,
        Pin::Up(_) => before(at - 1),
        Pin::Down(_) => before(at + 2),
        Pin::Take(_) => PinChange::Take(id.clone()),
    };
    put_pins(&change, model, cx);
}

fn put_pins(change: &PinChange, model: &mut Model, cx: &mut Context<Model>) {
    let pins = names(PINNED, model.now(PINNED));
    let new = change.of(&pins);
    if new != pins {
        put(PINNED, new, model, cx);
    }
}

/// The icon of an app at the start of its row.
pub fn picture(app: &Program) -> Option<AnyElement> {
    let picture = image(ImageSource::path(app.icon.as_ref()?)).still().contain().size_full();
    Some(div().flex_none().size(px(32.)).child(picture).into_any_element())
}

/// The pinned apps in their order. They have no more than their ids until the installed ones are read.
pub fn pins(
    record: &Record,
    programs: Option<&[Program]>,
    is_locked: bool,
    model: &Entity<Model>,
    cx: &App,
) -> Vec<AnyElement> {
    let state = model.read(cx);
    let pins = names(PINNED, state.now(PINNED));
    let row = |(at, id): (usize, &String)| {
        let program = programs.and_then(|programs| programs.iter().find(|app| app.id == of_pin(id)));
        let label = program.map_or(id, |app| &app.name).clone();
        let last = pins.len() - 1;
        let of = id.clone();
        let menu = move |menu: ContextMenu| {
            menu.entry(MenuItem::action("Move Up", Pin::Up(of.clone())).enabled(at > 0))
                .entry(MenuItem::action("Move Down", Pin::Down(of.clone())).enabled(at < last))
                .separator()
                .entry(MenuItem::action("Remove", Pin::Take(of.clone())))
        };
        let button = prefs::menu_button(format!("pin-{at}"), format!("{label}, options"), Icon::Ellipsis, menu)
            .tab_stop(!is_locked)
            .disabled(is_locked);
        let is_missing = programs.is_some() && program.is_none();
        prefs::row(format!("pin-{at}-row"), label)
            .before(program.and_then(picture))
            .dimmed(is_missing)
            .note(is_missing.then_some("Not Installed"))
            .control(button)
            .build(cx)
    };
    let mut rows: Vec<_> = pins.iter().enumerate().map(row).collect();
    if rows.is_empty() {
        rows.push(prefs::row("no-pins".into(), "No Apps").dimmed(true).build(cx));
    }
    let mut parts: Vec<_> = trouble(PINNED, model, cx).into_iter().collect();
    parts.push(prefs::group(Some("In the Dock".into())).beside(dot(record, state, cx)).rows(rows).build(cx));
    parts
}

/// The apps that are not pinned, by a name that somebody looks for, if there is any.
pub fn others(
    programs: &[Program],
    wanted: &str,
    is_locked: bool,
    model: &Entity<Model>,
    cx: &App,
) -> Option<AnyElement> {
    let pins = names(PINNED, model.read(cx).now(PINNED));
    let is_wanted = |app: &&Program| !pins.iter().any(|pin| of_pin(pin) == app.id) && app.has(wanted);
    let row = |app: &Program| {
        let (model, id) = (model.clone(), app.id.clone());
        let add = icon_button(format!("add-pin-{id}"), Icon::Plus)
            .tooltip(format!("Add {}", app.name))
            .tab_stop(!is_locked)
            .disabled(is_locked)
            .on_click(move |_: &ClickEvent, _, cx| {
                let pin = PinChange::Put { id: id.clone(), before: None };
                model.update(cx, |model, cx| put_pins(&pin, model, cx));
            });
        prefs::row(format!("add-pin-{}-row", app.id), app.name.clone()).before(picture(app)).control(add).build(cx)
    };
    let rows: Vec<_> = programs.iter().filter(is_wanted).map(row).collect();
    (!rows.is_empty()).then(|| prefs::group(Some("Other Apps".into())).rows(rows).build(cx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_are_of_the_id_unless_the_file_has_another_name() {
        for (id, said, is) in
            [("code", "Code", "code"), ("idea", "jetbrains-idea", "jetbrains-idea"), ("foot", "", "foot")]
        {
            assert_eq!(class(id, said), is);
        }
    }

    #[test]
    fn only_an_app_has_two_names() {
        let list = Value::from(vec!["wi-fi", "wi-fi.desktop", "wi-fi"]);
        assert_eq!(names(PINNED, Some(&list)), ["wi-fi"]);
        assert_eq!(names(TILES, Some(&list)), ["wi-fi", "wi-fi.desktop"]);
    }
}
