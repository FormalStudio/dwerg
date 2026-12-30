//! The workspaces, one under the other: their names, how windows share each, and which display has it.

use std::{collections::BTreeSet, rc::Rc};

use dwerg_settings::{Record, Use};
use nd::prelude::*;
use toml::{Table, Value};

use crate::{
    Model,
    control::Set,
    displays::used,
    prefs,
    row::{dot, trouble},
    windows::{self, LAYOUTS, layout_said},
};

pub const NAMES: &str = "workspaces.names";
const COUNT: &str = "workspaces.count";
/// The lists that have an entry for each workspace that is not as the others.
const LAYOUT: &str = "workspaces.layout";
const PIN: &str = "workspaces.pin";
/// As many as there can be.
const MOST: usize = 36;

/// Whether a setting has a page with every workspace on it.
pub fn has_page(record: &Record) -> bool {
    matches!(&*record.key, NAMES | LAYOUT | PIN)
}

/// How many workspaces there are, if that is fixed.
fn count(model: &Model) -> Option<usize> {
    model.now(COUNT).and_then(Value::as_integer).and_then(|count| count.try_into().ok())
}

/// What has to be so before a setting counts, or nothing if it is.
pub fn needs(key: &str, model: &Model) -> &'static str {
    let is_fixed = count(model).is_some();
    let is_separate = || model.now("workspaces.displays").and_then(Value::as_str) == Some("separate");
    match key {
        LAYOUT if !is_fixed => "Needs a fixed number of workspaces.",
        PIN if !is_fixed || !is_separate() => {
            "Needs a fixed number of workspaces and Displays set to Each Display by Itself."
        }
        _ => "",
    }
}

fn names(value: Option<&Value>) -> Vec<String> {
    value.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(ToOwned::to_owned).collect()
}

/// The names in a line, where one that has none is called by its number. Of the others, how many workspaces they are of.
pub fn said(key: &str, value: Option<&Value>) -> String {
    if key != NAMES {
        let entries = value.and_then(Value::as_array).into_iter().flatten();
        return match entries.filter_map(number).collect::<BTreeSet<_>>().len() {
            0 => "None".into(),
            1 => "1 Workspace".into(),
            many => format!("{many} Workspaces"),
        };
    }
    let names = names(value);
    if names.is_empty() {
        return "None".into();
    }
    let name = |(at, name): (usize, &String)| if name.is_empty() { (at + 1).to_string() } else { name.clone() };
    names.iter().enumerate().map(name).collect::<Vec<_>>().join(", ")
}

/// Gives one of them a name. What comes after the last one with a name is not written.
fn put(at: usize, name: &str, model: &mut Model, cx: &mut Context<Model>) {
    let mut names = names(model.now(NAMES));
    if names.len() <= at {
        names.resize(at + 1, String::new());
    }
    name.trim().clone_into(&mut names[at]);
    while names.last().is_some_and(String::is_empty) {
        names.pop();
    }
    model.set_entries(NAMES, names.into_iter().map(Value::String).collect(), cx);
}

/// The workspace that an entry is of.
fn number(entry: &Value) -> Option<usize> {
    entry.get("workspace")?.as_integer()?.try_into().ok()
}

/// What is written of a workspace, by what the entries have it under.
fn of<'a>(entries: &'a [Value], at: usize, name: &str) -> Vec<(usize, &'a str)> {
    let all = entries.iter().enumerate().filter(|(_, entry)| number(entry) == Some(at + 1));
    all.filter_map(|(place, entry)| Some((place, entry.get(name)?.as_str()?))).collect()
}

/// Gives a workspace another entry in place of the one that counts, or takes all that it has away.
fn put_entry(
    (key, name): (&str, &str),
    at: usize,
    counts: Option<usize>,
    value: Option<Value>,
    model: &mut Model,
    cx: &mut Context<Model>,
) {
    let mut entries = model.entries(key);
    let Some(value) = value else {
        entries.retain(|entry| number(entry) != Some(at + 1));
        return model.set_entries(key, entries, cx);
    };
    match counts.and_then(|place| entries.get_mut(place)).and_then(Value::as_table_mut) {
        Some(entry) => _ = entry.insert(name.into(), value),
        None => {
            let number = i64::try_from(at + 1).unwrap_or(i64::MAX);
            entries.push(Table::from_iter([("workspace".into(), number.into()), (name.into(), value)]).into());
        }
    }
    model.set_entries(key, entries, cx);
}

/// A list for each workspace, with the layouts or with the displays.
pub fn page(record: &Record, is_locked: bool, model: &Entity<Model>, cx: &App) -> Vec<AnyElement> {
    if record.key == NAMES {
        return names_page(record, is_locked, model, cx);
    }
    let state = model.read(cx);
    let (key, names) = (&*record.key, names(state.now(NAMES)));
    let entries = state.entries(key);
    let last = entries.iter().filter_map(number).max().unwrap_or(0).min(MOST);
    let (outputs, displays) = (state.outputs(), state.displays());
    let is_used = |at: usize| displays.get(at).is_none_or(|display| used(display, at, outputs) == Use::Extend);
    let there = outputs.iter().enumerate().filter(|(at, output)| output.showing.is_some() && is_used(*at));
    let there: Vec<_> = there.map(|(_, output)| &output.monitor).collect();
    let row = |at: usize| {
        let label = format!("Workspace {}", at + 1);
        let put = |field: &'static str, counts: Option<usize>| -> Set {
            let (model, key) = (model.clone(), record.key.clone());
            Rc::new(move |value, cx| {
                if let Ok(value) = value {
                    model.update(cx, |model, cx| put_entry((&key, field), at, counts, value, model, cx));
                }
            })
        };
        let control = if key == LAYOUT {
            // Of several the first one counts.
            let now = of(&entries, at, "layout").first().copied();
            let set = put("layout", now.map(|(place, _)| place));
            let labels: Vec<_> = [layout_said(None)].into_iter().chain(LAYOUTS.map(|(_, label)| label)).collect();
            let picked = now.and_then(|(_, now)| LAYOUTS.iter().position(|(name, _)| *name == now));
            let list = select(format!("workspace-layout-{at}"), labels)
                .selected(picked.map_or(0, |at| at + 1))
                .label(format!("Window Layout, {label}"))
                .tab_stop(!is_locked)
                .disabled(is_locked);
            let list = list.on_change(move |to: &SelectChanged, _, cx| {
                let layout = to.index.checked_sub(1).and_then(|at| LAYOUTS.get(at));
                set(Ok(layout.map(|(name, _)| (*name).into())), cx);
            });
            list.into_any_element()
        } else {
            // Of several the first one counts whose display has workspaces now. The others wait for theirs.
            let all = of(&entries, at, "output");
            let counts = all.iter().find(|(_, name)| there.iter().any(|monitor| monitor.is_called(name)));
            let now = counts.or(all.first());
            let set = put("output", counts.map(|(place, _)| *place));
            let (id, name) = (format!("workspace-display-{at}"), format!("Display, {label}"));
            windows::display(&id, &name, "Primary Display".into(), now.map(|(_, name)| *name), is_locked, &set, state)
        };
        let name = names.get(at).filter(|name| !name.is_empty()).cloned();
        prefs::row(format!("workspace-{at}-row"), label).help(name).control(control).build(cx)
    };
    let rows: Vec<_> = (0..count(state).unwrap_or(1).min(MOST).max(last)).map(row).collect();
    let mut parts: Vec<_> = trouble(key, model, cx).into_iter().collect();
    let below = Some(needs(key, state)).filter(|line| !line.is_empty());
    let group = prefs::group(Some("Workspaces".into())).beside(dot(record, state, cx)).rows(rows).below(below);
    parts.push(group.build(cx));
    parts
}

/// Dynamic workspaces can be named out of order, starting with all nine that have a number key.
fn names_page(record: &Record, is_locked: bool, model: &Entity<Model>, cx: &App) -> Vec<AnyElement> {
    let state = model.read(cx);
    let names = names(state.now(NAMES));
    let many = count(state).unwrap_or((names.len() + 1).max(9)).clamp(names.len().max(1), MOST.max(names.len()));
    let row = |at: usize| {
        let (label, was) = (format!("Workspace {}", at + 1), names.get(at).cloned().unwrap_or_default());
        let (model, before) = (model.clone(), was.clone());
        let field = text_field(format!("workspace-name-{at}"))
            .text(was)
            .label(format!("Name of {label}"))
            .placeholder("No Name")
            .tab_stop(!is_locked)
            .disabled(is_locked)
            .w(px(220.))
            .on_end_editing(move |to: &TextEditingEnded, _, cx| {
                if *to.text != *before {
                    model.update(cx, |model, cx| put(at, &to.text, model, cx));
                }
            });
        prefs::row(format!("workspace-name-{at}-row"), label).control(field).build(cx)
    };
    let rows: Vec<_> = (0..many).map(row).collect();
    let mut parts: Vec<_> = trouble(NAMES, model, cx).into_iter().collect();
    parts.push(prefs::group(Some("Workspaces".into())).beside(dot(record, state, cx)).rows(rows).build(cx));
    parts
}
