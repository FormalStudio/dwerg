//! The names of the workspaces, one under the other.

use dwerg_settings::Record;
use nd::prelude::*;
use toml::Value;

use crate::{
    Model, prefs,
    row::{dot, trouble},
};

pub const NAMES: &str = "workspaces.names";
const COUNT: &str = "workspaces.count";
/// As many as there can be.
const MOST: usize = 36;

fn names(value: Option<&Value>) -> Vec<String> {
    value.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(ToOwned::to_owned).collect()
}

/// The names in a line. One that has none is called by its number.
pub fn said(value: Option<&Value>) -> String {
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
    let value = (!names.is_empty()).then(|| Value::Array(names.into_iter().map(Value::String).collect()));
    model.set(NAMES, value, cx);
}

/// A field for each workspace there is a fixed number of, or for one more than have a name.
pub fn page(record: &Record, is_locked: bool, model: &Entity<Model>, cx: &App) -> Vec<AnyElement> {
    let state = model.read(cx);
    let names = names(state.now(NAMES));
    let count = state.now(COUNT).and_then(Value::as_integer).and_then(|count| usize::try_from(count).ok());
    let many = count.unwrap_or(names.len() + 1).clamp(names.len().max(1), MOST.max(names.len()));
    let row = |at: usize| {
        let (label, was) = (format!("Workspace {}", at + 1), names.get(at).cloned().unwrap_or_default());
        let (model, before) = (model.clone(), was.clone());
        let field = text_field(format!("workspace-name-{at}"))
            .text(was)
            .label(format!("Name of {label}"))
            .placeholder("No Name")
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
