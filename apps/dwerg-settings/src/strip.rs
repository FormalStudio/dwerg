//! The bar as it is, drawn large. Its items are dragged from place to place, or moved with the menu that each one has.

use dwerg_settings::records;
use nd::{
    components::{ContextMenu, MenuItem},
    native::Role,
    prelude::*,
};
use toml::Value;

use crate::{
    Model, prefs,
    row::{dot, trouble},
};

/// The lists of the bar in its reading order, with what the menus call them.
pub const KEYS: [(&str, &str); 3] = [("bar.left", "Start"), ("bar.center", "Middle"), ("bar.right", "End")];
/// The place of what is in none of them.
const HIDDEN: &str = "bar.hidden";
const ITEM: &str = "bar-item";
/// The bar shows it whatever its lists have.
const PRIVACY: &str = "indicators";
const STATUS: &str = "status";
/// It keeps its place in a list, and there is nothing to see of it.
const PLUGINS: &str = "plugins";

const ITEMS: [(&str, &str); 9] = [
    ("workspaces", "Workspaces"),
    ("live", "Live Activities"),
    ("clock", "Clock"),
    ("now-playing", "Now Playing"),
    ("tray", "App Icons"),
    ("drives", "Drives"),
    (PRIVACY, "Privacy Indicators"),
    ("input", "Keyboard Layout"),
    (STATUS, "System Status"),
];

/// Puts an item of the bar in one of its lists, or in none.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = settings, no_json)]
pub struct MoveItem {
    pub item: SharedString,
    /// The key of the list. Without one the item is hidden.
    pub to: Option<&'static str>,
    /// The item that it goes before. Without one it goes to the end.
    pub before: Option<SharedString>,
}

/// Where a dragged item is held over: the place, and the item there with the side of it.
#[derive(Default)]
pub struct Held(Option<(&'static str, Option<(SharedString, bool)>)>);

pub fn is_list(key: &str) -> bool {
    KEYS.iter().any(|(list, _)| *list == key)
}

/// Whether an item has a place among the hidden ones, from where it can come back.
fn can_hide(item: &str) -> bool {
    item != PRIVACY && ITEMS.iter().any(|(name, _)| *name == item)
}

fn label(item: &str) -> String {
    ITEMS.iter().find(|(name, _)| *name == item).map_or(item, |(_, label)| label).to_owned()
}

/// The items of a list by their names.
pub fn said(value: Option<&Value>) -> String {
    let names: Vec<_> = written(value).iter().filter(|name| *name != PLUGINS).map(|name| label(name)).collect();
    if names.is_empty() { "None".into() } else { names.join(", ") }
}

fn written(value: Option<&Value>) -> Vec<String> {
    let names = value.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
    names.map(ToOwned::to_owned).collect()
}

fn lists(model: &Model) -> [Vec<String>; 3] {
    KEYS.map(|(key, _)| written(model.now(key)))
}

/// What is seen of the lists: an item is in the bar once, at the first of its places.
fn seen(lists: &[Vec<String>; 3]) -> [Vec<String>; 3] {
    let mut all: Vec<&String> = Vec::new();
    let mut seen = lists.each_ref().map(|list| {
        let mut here = Vec::new();
        for name in list.iter().filter(|name| *name != PLUGINS) {
            if !all.contains(&name) {
                all.push(name);
                here.push(name.clone());
            }
        }
        here
    });
    if !all.iter().any(|name| *name == PRIVACY) {
        let place = |list: &Vec<String>| list.iter().position(|name| name == STATUS);
        let (list, at) = (0..3).find_map(|list| Some((list, place(&seen[list])?))).unwrap_or((2, seen[2].len()));
        seen[list].insert(at, PRIVACY.into());
    }
    seen
}

/// The lists after a move. What the page does not show keeps its place.
fn moved(lists: &[Vec<String>; 3], to: &MoveItem) -> [Vec<String>; 3] {
    let is_same = to.before.as_ref() == Some(&to.item);
    if is_same || to.to.is_none() && !can_hide(&to.item) {
        return lists.clone();
    }
    let mut new = lists.clone();
    // Where the list does not name the indicators, they would go with the status, and nothing could be put after them.
    if !lists.iter().flatten().any(|name| name == PRIVACY)
        && let Some(list) = seen(lists).iter().position(|list| list.iter().any(|name| name == PRIVACY))
        && (Some(KEYS[list].0) == to.to || *to.item == *STATUS)
    {
        let at = new[list].iter().position(|name| name == STATUS).unwrap_or(new[list].len());
        new[list].insert(at, PRIVACY.into());
    }
    for list in &mut new {
        list.retain(|name| *name != *to.item);
    }
    if let Some(list) = KEYS.iter().position(|(key, _)| Some(*key) == to.to) {
        let place = |wanted: &str| new[list].iter().position(|name| name == wanted);
        let at = to.before.as_ref().and_then(|before| place(before)).unwrap_or(new[list].len());
        new[list].insert(at, to.item.to_string());
    }
    new
}

pub fn move_item(to: &MoveItem, model: &mut Model, cx: &mut Context<Model>) {
    let lists = lists(model);
    for ((key, _), (old, new)) in KEYS.iter().zip(lists.iter().zip(moved(&lists, to))) {
        if *old != new {
            model.set(key, Some(Value::Array(new.into_iter().map(Value::String).collect())), cx);
        }
    }
}

/// One step to a side, over the edge of a list as well.
fn step(seen: &[Vec<String>; 3], item: &str, is_forward: bool) -> Option<MoveItem> {
    let list = seen.iter().position(|list| list.iter().any(|name| name == item))?;
    let at = seen[list].iter().position(|name| name == item)?;
    let (list, before) = match (is_forward, at) {
        (true, at) if at + 1 < seen[list].len() => (list, seen[list].get(at + 2)),
        (true, _) if list < 2 => (list + 1, seen[list + 1].first()),
        (false, 1..) => (list, seen[list].get(at - 1)),
        (false, 0) if list > 0 => (list - 1, None),
        _ => return None,
    };
    let before = before.map(|name| name.clone().into());
    Some(MoveItem { item: item.to_owned().into(), to: Some(KEYS[list].0), before })
}

fn menu(menu: ContextMenu, seen: &[Vec<String>; 3], item: &str) -> ContextMenu {
    let to = |to: Option<&'static str>| MoveItem { item: item.to_owned().into(), to, before: None };
    let here = seen.iter().position(|list| list.iter().any(|name| name == item));
    let mut menu = menu;
    if here.is_some() {
        for (name, is_forward) in [("Move Left", false), ("Move Right", true)] {
            let step = step(seen, item, is_forward);
            let can = step.is_some();
            menu = menu.entry(MenuItem::action(name, step.unwrap_or_else(|| to(None))).enabled(can));
        }
        menu = menu.separator();
    }
    for (list, (key, name)) in KEYS.into_iter().enumerate() {
        let verb = if here.is_some() { "Move" } else { "Add" };
        menu = menu.entry(MenuItem::action(format!("{verb} to {name}"), to(Some(key))).enabled(here != Some(list)));
    }
    if here.is_some() && can_hide(item) {
        menu = menu.separator().entry(MenuItem::action("Hide", to(None)));
    }
    menu
}

/// What an item looks like in the bar.
fn face(item: &str, ink: Hsla) -> Div {
    let draw = |symbol: &'static str, other: Icon| icon(Icon::symbolic(symbol, other), 16.).text_color(ink);
    let face = h_flex().size_full().justify_center().items_center();
    match item {
        "workspaces" => {
            let pill = |width: f32, share: f32| div().w(px(width)).h(px(7.)).rounded_full().bg(ink.opacity(share));
            face.gap(px(5.)).children([pill(20., 1.), pill(7., 0.5), pill(7., 0.5)])
        }
        STATUS => face.gap(px(7.)).children([
            draw("network-wireless-symbolic", Icon::Globe),
            draw("audio-volume-high-symbolic", Icon::Volume),
            draw("battery-symbolic", Icon::Settings),
        ]),
        "live" => face.child(draw("folder-download-symbolic", Icon::Clock)),
        "clock" => face.child(draw("preferences-system-time-symbolic", Icon::Clock)),
        "now-playing" => face.child(draw("folder-music-symbolic", Icon::Music)),
        "tray" => face.child(draw("view-app-grid-symbolic", Icon::Ellipsis)),
        "drives" => face.child(draw("media-removable-symbolic", Icon::Archive)),
        PRIVACY => face.child(draw("camera-web-symbolic", Icon::Video)),
        "input" => face.child(draw("input-keyboard-symbolic", Icon::Code)),
        _ => face.child(draw("application-x-addon-symbolic", Icon::Plus)),
    }
}

fn width(item: &str) -> f32 {
    match item {
        "workspaces" => 56.,
        STATUS => 74.,
        _ => 34.,
    }
}

/// The bar with its three lists, and under it what is in none of them.
pub fn group(
    held: &Entity<Held>,
    marked: Option<&str>,
    is_locked: bool,
    model: &Entity<Model>,
    cx: &App,
) -> prefs::Group {
    let state = model.read(cx);
    let theme = cx.theme();
    let seen = seen(&lists(state));
    let over = held.read(cx).0.clone();
    let hold = |over: Option<(&'static str, Option<(SharedString, bool)>)>| {
        let held = held.clone();
        move |cx: &mut App| {
            held.update(cx, |held, cx| {
                if held.0 != over {
                    held.0.clone_from(&over);
                    cx.notify();
                }
            });
        }
    };
    let chip = |place: &'static str, item: &str, after: Option<&String>, ink: Hsla| {
        let name: SharedString = item.to_owned().into();
        let after: Option<SharedString> = after.map(|name| name.clone().into());
        let (lists, of) = (seen.clone(), name.clone());
        let options = move |open: ContextMenu| menu(open, &lists, &of);
        let button =
            prefs::menu_button(format!("item-{item}"), format!("{}, options", label(item)), Icon::Circle, options)
                .tab_stop(!is_locked)
                .disabled(is_locked);
        let ground = div().size_full().rounded(px(8.)).bg(ink.opacity(0.12)).child(face(item, ink));
        let line = over.as_ref().and_then(|(list, side)| {
            let (_, is_after) = side.as_ref().filter(|(over, _)| *list == place && *over == name)?;
            let line = div().absolute().top(px(4.)).bottom(px(4.)).w(px(3.)).rounded_full().bg(theme.accent);
            Some(if *is_after { line.right(px(-1.5)) } else { line.left(px(-1.5)) })
        });
        let wide = width(item);
        // The chips touch each other, so that no drop falls between them.
        let chip = div().relative().flex_none().w(px(wide + 4.)).h(px(34.)).px(px(2.));
        let chip = chip.child(prefs::faced(button, ground).size_full()).children(line);
        if is_locked {
            return chip;
        }
        let clear = hold(None);
        let chip =
            chip.draggable(DragItem::new(ITEM, name.clone())).lift_on_drag().on_drag_end(move |_, _, cx| clear(cx));
        if place == HIDDEN {
            return chip;
        }
        let is_after = move |x: f32| x > (wide + 4.) / 2.;
        let (over, clear) = (held.clone(), hold(None));
        let beside = name.clone();
        chip.accepts_drops([ITEM])
            .on_drag_over(move |drag: &DragOver, _, cx| {
                over.update(cx, |held, cx| {
                    let to = (place, Some((beside.clone(), is_after(drag.local.x))));
                    if drag.phase != DragOverPhase::Exited {
                        held.0 = Some(to);
                    } else if held
                        .0
                        .as_ref()
                        .is_some_and(|(_, over)| over.as_ref().is_some_and(|(one, _)| *one == beside))
                    {
                        held.0 = None;
                    }
                    cx.notify();
                });
            })
            .on_drop(move |drop: &Dropped, window, cx| {
                clear(cx);
                let item = drop.item.id.clone();
                let before = if is_after(drop.local.x) { after.clone() } else { Some(name.clone()) };
                if item != name {
                    let _ = cx.dispatch_action(window.id(), &MoveItem { item, to: Some(place), before });
                }
            })
    };
    let area = |place: &'static str, before: Option<SharedString>, area: Div| {
        let is_over = over.as_ref().is_some_and(|(over, _)| *over == place);
        let light = if place == HIDDEN { theme.text.primary } else { gpui::white() };
        let area = area.relative().rounded(px(10.)).when(is_over, |area| area.bg(light.opacity(0.12)));
        let (over, leave, clear) = (hold(Some((place, None))), hold(None), hold(None));
        area.accepts_drops([ITEM])
            .refuses_drops(move |item| is_locked || place == HIDDEN && !can_hide(&item.id))
            .on_drag_over(
                move |drag: &DragOver, _, cx| {
                    if drag.phase == DragOverPhase::Exited { leave(cx) } else { over(cx) }
                },
            )
            .on_drop(move |drop: &Dropped, window, cx| {
                clear(cx);
                let before = before.clone().filter(|before| *before != drop.item.id);
                let to = (place != HIDDEN).then_some(place);
                let _ = cx.dispatch_action(window.id(), &MoveItem { item: drop.item.id.clone(), to, before });
            })
    };
    let areas = KEYS.into_iter().zip(&seen).map(|((key, name), items)| {
        let chips = items.iter().enumerate().map(|(at, item)| chip(key, item, items.get(at + 1), gpui::white()));
        let mark = (marked == Some(key)).then(|| prefs::mark(cx).inset(px(0.)));
        let items_here = h_flex().id(key).role(Role::Group, format!("{name}, {}", said(state.now(key))));
        // The free room of the last list is before its items.
        let (inside, before) = match key {
            "bar.left" => (items_here.flex_1(), None),
            "bar.center" => (items_here.flex_none().justify_center(), None),
            _ => (items_here.flex_1().justify_end(), items.first().map(|item| item.clone().into())),
        };
        // The width of the items is the least that a list has, so that long ones do not lie over each other.
        let room = items.is_empty().then(|| div().flex_none().w(px(32.)));
        area(key, before, inside.h_full().items_center().children(mark).children(chips).children(room))
    });
    let strip = h_flex().w_full().h(px(44.)).p(px(4.)).gap(px(4.)).rounded(px(12.)).bg(gpui::black()).children(areas);
    let names = KEYS.into_iter().map(|(key, name)| {
        let record = records().iter().find(|record| record.key == key);
        let name = text(name).text_size(px(13.)).text_color(theme.text.secondary);
        let line = h_flex().id(format!("{key}-row")).flex_1().gap(px(4.)).items_center().child(name);
        let line = line.children(record.and_then(|record| dot(record, state, cx)));
        match key {
            "bar.left" => line,
            "bar.center" => line.justify_center(),
            _ => line.justify_end(),
        }
    });
    let hidden: Vec<_> = ITEMS
        .iter()
        .filter(|(item, _)| !seen.iter().flatten().any(|other| other == item))
        .map(|(item, _)| item)
        .collect();
    let nothing = text("Drag an item here to hide it.").text_size(px(13.)).text_color(theme.text.secondary);
    let shelf = h_flex().id(HIDDEN).role(Role::Group, "Hidden Items").w_full().min_h(px(50.)).p(px(8.)).items_center();
    let shelf = if hidden.is_empty() {
        shelf.justify_center().child(nothing)
    } else {
        let name = text("Hidden").text_size(px(13.)).text_color(theme.text.secondary).px(px(8.));
        shelf.child(name).children(hidden.into_iter().map(|item| chip(HIDDEN, item, None, theme.text.primary)))
    };
    let shelf = area(HIDDEN, None, shelf).border(px(1.)).border_color(theme.text.primary.opacity(0.12));
    let troubles = KEYS.into_iter().filter_map(|(key, _)| trouble(key, model, cx));
    let bar = v_flex()
        .w_full()
        .gap(px(8.))
        .child(strip)
        .child(h_flex().w_full().h(px(20.)).px(px(8.)).children(names))
        .child(shelf)
        .children(troubles);
    prefs::group(Some("Bar Items".into())).above(bar.into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lists(names: [&[&str]; 3]) -> [Vec<String>; 3] {
        names.map(|names| names.iter().map(|name| (*name).to_owned()).collect())
    }

    fn put(item: &'static str, to: Option<&'static str>, before: Option<&'static str>) -> MoveItem {
        MoveItem { item: item.into(), to, before: before.map(Into::into) }
    }

    #[test]
    fn an_item_is_seen_at_its_first_place_and_the_indicators_always() {
        let bar = lists([&["clock"], &["clock", "mine"], &["plugins", "tray", "status"]]);
        assert_eq!(seen(&bar), lists([&["clock"], &["mine"], &["tray", "indicators", "status"]]));
        assert_eq!(seen(&lists([&[], &[], &[]])), lists([&[], &[], &["indicators"]]));
    }

    #[test]
    fn a_move_takes_an_item_from_everywhere_and_keeps_the_rest() {
        let bar = lists([&["clock"], &["clock", "mine"], &["plugins", "tray", "status"]]);
        let to = |to| moved(&bar, &to);
        assert_eq!(to(put("clock", None, None)), lists([&[], &["mine"], &["plugins", "tray", "status"]]));
        let before_indicators = put("clock", Some("bar.right"), Some("indicators"));
        assert_eq!(
            to(before_indicators),
            lists([&[], &["mine"], &["plugins", "tray", "clock", "indicators", "status"]])
        );
        let after_indicators = put("tray", Some("bar.right"), Some("status"));
        assert_eq!(to(after_indicators)[2], ["plugins", "indicators", "tray", "status"]);
        assert_eq!(
            to(put("status", Some("bar.left"), None)),
            lists([&["clock", "status"], &["clock", "mine"], &["plugins", "tray", "indicators"]])
        );
        assert_eq!(to(put("mine", None, None)), bar, "nothing knows it, so it could not come back");
        assert_eq!(to(put("tray", Some("bar.right"), Some("tray"))), bar, "it is there");
        assert_eq!(to(put("indicators", None, None)), bar, "they can not be hidden");
        assert_eq!(to(put("drives", Some("bar.left"), None))[0], ["clock", "drives"]);
    }

    #[test]
    fn a_step_goes_over_the_edge_of_a_list() {
        let bar = lists([&["workspaces", "drives"], &["clock"], &["indicators", "status"]]);
        let step = |item, is_forward| step(&bar, item, is_forward);
        assert_eq!(step("workspaces", false), None);
        assert_eq!(step("status", true), None);
        assert_eq!(step("workspaces", true), Some(put("workspaces", Some("bar.left"), None)));
        assert_eq!(step("drives", false), Some(put("drives", Some("bar.left"), Some("workspaces"))));
        assert_eq!(step("drives", true), Some(put("drives", Some("bar.center"), Some("clock"))));
        assert_eq!(step("clock", false), Some(put("clock", Some("bar.left"), None)));
    }
}
