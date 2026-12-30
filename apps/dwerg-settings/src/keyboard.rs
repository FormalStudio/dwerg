//! The layouts and the options of the keyboard, by the names that XKB's own list has for them.

use std::sync::LazyLock;

use dwerg_settings::{
    Record,
    keys::{KeyboardLayout, SystemKeyboard},
};
use nd::{
    components::{ContextMenu, MenuItem},
    prelude::*,
};
use roxmltree::{Document, Node, ParsingOptions};
use toml::Value;
use xkbcommon::xkb;

use crate::{
    Model, prefs,
    row::{dot, trouble},
};

pub const LAYOUTS: &str = "keyboard.layouts";
pub const OPTIONS: &str = "keyboard.options";

/// Puts the layout at the first place in use at the second.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = settings, no_json)]
pub struct MoveLayout(pub usize, pub usize);

/// Takes the layout at a place away.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = settings, no_json)]
pub struct RemoveLayout(pub usize);

/// Something with a name of XKB's.
#[derive(Debug, PartialEq)]
struct Named {
    name: String,
    label: String,
}

/// Options that belong together.
#[derive(Debug, PartialEq)]
struct Together {
    label: String,
    /// Whether more than one can be on.
    is_many: bool,
    options: Vec<Named>,
}

/// What XKB has.
struct Rules {
    /// By their labels.
    layouts: Vec<Named>,
    options: Vec<Together>,
}

static RULES: LazyLock<Rules> = LazyLock::new(|| {
    let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let files = context.include_paths().map(|folder| folder.join("rules/evdev.xml"));
    let options = files.filter_map(|file| std::fs::read_to_string(file).ok()).find_map(|text| read_options(&text));
    let options = options.unwrap_or_else(|| {
        tracing::warn!("XKB has no list of its options");
        Vec::new()
    });
    let layouts = dwerg_setup::layouts().into_iter().map(|one| Named { name: one.layout.into(), label: one.label });
    Rules { layouts: layouts.collect(), options }
});

static SYSTEM: LazyLock<SystemKeyboard> = LazyLock::new(SystemKeyboard::of_this);

fn children<'a, 'i>(node: Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children().filter(move |child| child.has_tag_name(name))
}

fn named(node: Node<'_, '_>) -> Option<Named> {
    let item = children(node, "configItem").next()?;
    let text = |name| Some(children(item, name).next()?.text()?.trim().to_owned());
    Some(Named { name: text("name")?, label: text("description")? })
}

fn read_options(text: &str) -> Option<Vec<Together>> {
    let options = ParsingOptions { allow_dtd: true, ..ParsingOptions::default() };
    let file = Document::parse_with_options(text, options).ok()?;
    let groups = children(file.root_element(), "optionList").flat_map(|list| children(list, "group"));
    let groups = groups.filter_map(|group| {
        let is_many = group.attribute("allowMultipleSelection") == Some("true");
        let options = children(group, "option").filter_map(named).collect();
        Some(Together { label: named(group)?.label, is_many, options })
    });
    Some(groups.collect())
}

/// Whether it is one of the two that are chosen here.
pub fn has_page(record: &Record) -> bool {
    matches!(&*record.key, LAYOUTS | OPTIONS)
}

/// What a layout or an option is called.
fn label(name: &str) -> String {
    let mut all = RULES.layouts.iter().chain(RULES.options.iter().flat_map(|group| &group.options));
    all.find(|one| one.name == name).map_or(name, |one| &one.label).to_owned()
}

/// What counts where nothing is set: that of the system, or XKB's own.
pub fn of_system(key: &str) -> Vec<String> {
    those_of(&SYSTEM, key)
}

fn those_of(system: &SystemKeyboard, key: &str) -> Vec<String> {
    if key == OPTIONS {
        let options = system.options.iter().flat_map(|options| options.split(','));
        return options.filter(|option| !option.is_empty()).map(ToOwned::to_owned).collect();
    }
    let names = system.layouts.iter().map(|(layout, variant)| match &**variant {
        "" => layout.clone(),
        variant => format!("{layout}({variant})"),
    });
    let names: Vec<_> = names.take(KeyboardLayout::MOST).collect();
    if names.is_empty() { vec!["us".into()] } else { names }
}

fn set_here(key: &str, model: &Model) -> Vec<String> {
    let values = model.now(key).and_then(Value::as_array).into_iter().flatten();
    values.filter_map(|value| value.as_str().map(ToOwned::to_owned)).collect()
}

/// What is in use, the first one first.
fn in_use(key: &str, model: &Model) -> Vec<String> {
    let set = set_here(key, model);
    // The compositor takes the options of the system with its layouts only.
    let is_of_system = key == LAYOUTS || set_here(LAYOUTS, model).is_empty();
    if set.is_empty() && is_of_system { of_system(key) } else { set }
}

/// What is in use, by its names.
pub fn said(key: &str, model: &Model) -> String {
    labels(&in_use(key, model))
}

/// Names of XKB's as people read them.
pub fn labels(names: &[String]) -> String {
    let labels: Vec<_> = names.iter().map(|name| label(name)).collect();
    if labels.is_empty() { "None".into() } else { labels.join(", ") }
}

/// Whether there is more than one layout.
pub fn has_two(model: &Model) -> bool {
    in_use(LAYOUTS, model).len() > 1
}

fn put(key: &str, names: Vec<String>, model: &mut Model, cx: &mut Context<Model>) {
    model.set_entries(key, names.into_iter().map(Value::String).collect(), cx);
}

fn put_layouts(names: Vec<String>, model: &mut Model, cx: &mut Context<Model>) {
    let options = in_use(OPTIONS, model);
    // With layouts of the user's own, the options that came with those of the system would go.
    if set_here(OPTIONS, model).is_empty() && !options.is_empty() && !names.is_empty() {
        put(OPTIONS, options, model, cx);
    }
    put(LAYOUTS, names, model, cx);
}

/// Adds a layout after the others.
pub fn add(name: String, model: &mut Model, cx: &mut Context<Model>) {
    let mut names = in_use(LAYOUTS, model);
    if names.len() < KeyboardLayout::MOST && !names.contains(&name) {
        names.push(name);
        put_layouts(names, model, cx);
    }
}

pub fn move_layout(&MoveLayout(from, to): &MoveLayout, model: &mut Model, cx: &mut Context<Model>) {
    let mut names = in_use(LAYOUTS, model);
    if from.max(to) < names.len() {
        names.swap(from, to);
        put_layouts(names, model, cx);
    }
}

pub fn remove_layout(&RemoveLayout(at): &RemoveLayout, model: &mut Model, cx: &mut Context<Model>) {
    let mut names = in_use(LAYOUTS, model);
    if at < names.len() {
        names.remove(at);
        put_layouts(names, model, cx);
    }
}

/// The layouts in use, and those that can be added, by a name that somebody looks for. Nothing can be when there are as
/// many as XKB takes.
pub fn layouts(
    record: &Record,
    wanted: &str,
    is_locked: bool,
    model: &Entity<Model>,
    cx: &App,
) -> (Vec<AnyElement>, Option<Vec<(String, String)>>) {
    let state = model.read(cx);
    let (names, is_set) = (in_use(LAYOUTS, state), !set_here(LAYOUTS, state).is_empty());
    let is_full = names.len() >= KeyboardLayout::MOST;
    let last = names.len() - 1;
    let rows = names.iter().enumerate().map(|(at, name)| {
        let label = label(name);
        let menu = move |menu: ContextMenu| {
            menu.entry(MenuItem::action("Move Up", MoveLayout(at, at.saturating_sub(1))).enabled(at > 0))
                .entry(MenuItem::action("Move Down", MoveLayout(at, at + 1)).enabled(at < last))
                .separator()
                .entry(MenuItem::action("Remove", RemoveLayout(at)).enabled(is_set || last > 0))
        };
        let button = prefs::menu_button(format!("layout-{at}"), format!("{label}, options"), Icon::Ellipsis, menu)
            .tab_stop(!is_locked)
            .disabled(is_locked);
        prefs::row(format!("layout-{at}-row"), label).control(button).build(cx)
    });
    let group = prefs::group(Some("In Use".into())).beside(dot(record, state, cx)).rows(rows.collect::<Vec<_>>());
    let mut parts: Vec<_> = trouble(LAYOUTS, model, cx).into_iter().collect();
    parts.push(group.build(cx));
    let others = RULES.layouts.iter().filter(|one| !names.contains(&one.name) && is_in(one, wanted));
    (parts, (!is_full).then(|| others.map(|one| (one.name.clone(), one.label.clone())).collect()))
}

fn is_in(one: &Named, wanted: &str) -> bool {
    let text = format!("{} {}", one.label, one.name).to_lowercase();
    wanted.to_lowercase().split_whitespace().all(|word| text.contains(word))
}

pub fn methods(
    engines: &dwerg_services::engines::Engines,
    wanted: &str,
    locked: bool,
    model: &Entity<Model>,
    cx: &App,
) -> Option<AnyElement> {
    const KEY: &str = "keyboard.input-methods";
    let enabled = set_here(KEY, model.read(cx));
    if engines.framework.is_none() && enabled.is_empty() {
        return None;
    }
    let mut choices = engines.choices.clone();
    for id in &enabled {
        if !choices.iter().any(|(name, _)| name == id) {
            choices.push((id.clone(), id.clone()));
        }
    }
    let status =
        engines.framework.map_or_else(|| "No input method is running".into(), |name| format!("{name} is running"));
    let header = prefs::row("input-framework".into(), status).build(cx);
    let rows = choices.into_iter().filter_map(|(id, label)| {
        if !format!("{label} {id}").to_lowercase().contains(&wanted.to_lowercase()) {
            return None;
        }
        let model = model.clone();
        let row = format!("engine-{id}-row");
        let control = switch(format!("engine-{id}"))
            .label(label.clone())
            .checked(enabled.contains(&id))
            .tab_stop(!locked)
            .disabled(locked)
            .on_toggle(move |to: &Toggled, _, cx| {
                model.update(cx, |model, cx| {
                    let mut methods = set_here(KEY, model);
                    methods.retain(|name| name != &id);
                    methods.extend(to.checked.then(|| id.clone()));
                    put(KEY, methods, model, cx);
                });
            });
        Some(prefs::row(row, label).control(control).build(cx))
    });
    Some(prefs::group(Some("Input Methods".into())).rows([header]).rows(rows).build(cx))
}

/// The options that somebody looks for, each with a switch.
pub fn options(wanted: &str, is_locked: bool, model: &Entity<Model>, cx: &App) -> Vec<prefs::Group> {
    let state = model.read(cx);
    let on = in_use(OPTIONS, state);
    let row = |one: &Named, alone: Vec<String>| {
        let is_on = on.contains(&one.name);
        let (name, model) = (one.name.clone(), model.clone());
        let turn = std::rc::Rc::new(move |cx: &mut App| {
            model.update(cx, |model, cx| {
                let mut names = in_use(OPTIONS, model);
                names.retain(|other| *other != name && (is_on || !alone.contains(other)));
                names.extend((!is_on).then(|| name.clone()));
                put(OPTIONS, names, model, cx);
            });
        });
        let press = turn.clone();
        let control = switch(format!("option-{}", one.name))
            .label(one.label.clone())
            .checked(is_on)
            .tab_stop(!is_locked)
            .disabled(is_locked)
            .on_toggle(move |_: &Toggled, _, cx| turn(cx));
        let row = prefs::row(format!("option-{}-row", one.name), one.label.clone()).control(control);
        if is_locked { row } else { row.on_press(move |_, cx| press(cx)) }.build(cx)
    };
    let mut groups = Vec::new();
    // XKB takes one that is in none of its lists too.
    let is_known = |name: &&String| RULES.options.iter().flat_map(|group| &group.options).any(|one| one.name == **name);
    let others = on.iter().filter(|name| !is_known(name)).map(|name| Named { name: name.clone(), label: name.clone() });
    let others: Vec<_> = others.filter(|one| is_in(one, wanted)).map(|one| row(&one, Vec::new())).collect();
    if !others.is_empty() {
        groups.push(prefs::group(Some("Others in Use".into())).rows(others));
    }
    for group in &RULES.options {
        let of_group = |one: &&Named| {
            is_in(one, wanted) || is_in(&Named { name: String::new(), label: group.label.clone() }, wanted)
        };
        let names =
            || if group.is_many { Vec::new() } else { group.options.iter().map(|one| one.name.clone()).collect() };
        let rows: Vec<_> = group.options.iter().filter(of_group).map(|one| row(one, names())).collect();
        if !rows.is_empty() {
            groups.push(prefs::group(Some(group.label.clone().into())).rows(rows));
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_of_xkb_has_the_options() {
        let text = r#"<?xml version="1.0"?><!DOCTYPE xkbConfigRegistry SYSTEM "xkb.dtd">
<xkbConfigRegistry version="1.1"><optionList><group allowMultipleSelection="false"><configItem><name>caps</name>
<description>Caps Lock behavior</description></configItem><option><configItem><name>caps:escape</name>
<description>Make Caps Lock an additional Esc</description></configItem></option></group></optionList></xkbConfigRegistry>"#;
        let named = |name: &str, label: &str| Named { name: name.into(), label: label.into() };
        let options = vec![named("caps:escape", "Make Caps Lock an additional Esc")];
        let group = Together { label: "Caps Lock behavior".into(), is_many: false, options };
        assert_eq!(read_options(text).unwrap(), [group]);
        assert_eq!(read_options("<a"), None);
    }

    #[test]
    fn a_system_has_layouts_and_options() {
        let layouts = vec![("es".into(), String::new()), ("us".into(), "intl".into())];
        let system = SystemKeyboard { layouts, options: Some("caps:escape,compose:ralt".into()) };
        assert_eq!(those_of(&system, LAYOUTS), ["es", "us(intl)"]);
        assert_eq!(those_of(&system, OPTIONS), ["caps:escape", "compose:ralt"]);
        assert_eq!(those_of(&SystemKeyboard::default(), LAYOUTS), ["us"]);
        assert!(those_of(&SystemKeyboard::default(), OPTIONS).is_empty());
    }

    #[test]
    fn every_layout_of_this_machine_can_be_written() {
        assert!(
            RULES.layouts.len() > 100 && RULES.options.len() > 5,
            "{} {}",
            RULES.layouts.len(),
            RULES.options.len()
        );
        assert_eq!(label("us(chr)"), "Cherokee");
        for one in &RULES.layouts {
            assert!(KeyboardLayout::try_from(one.name.clone()).is_ok(), "{one:?}");
        }
    }
}
