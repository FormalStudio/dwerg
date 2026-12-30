//! What finds something for the search of the overview: the user's files and the apps, in the order of their results.

use dwerg_services::search::{folders, read};
use dwerg_settings::{FILES, Record, of_providers, providers};
use nd::prelude::*;
use toml::Value;

use crate::{
    Model,
    bar::{Ordered, picture},
    prefs,
    row::{dot, trouble},
};

pub const PROVIDERS: &str = "overview.providers";

/// The apps that find something, each with whether it does so when nothing is said of it. It reads files.
pub fn all() -> Vec<(String, bool)> {
    read(&folders(|name| std::env::var(name).ok())).into_iter().map(|provider| (provider.app, provider.on)).collect()
}

fn list(value: Option<&Value>) -> Vec<String> {
    value.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(Into::into).collect()
}

/// How many are off.
pub fn said(value: Option<&Value>) -> String {
    match providers(&list(value), []).iter().filter(|(_, is_on)| !is_on).count() {
        0 => "All".into(),
        off => format!("{off} Off"),
    }
}

/// As large as the icon of an app.
fn folder() -> AnyElement {
    let room = h_flex().flex_none().size(px(32.)).items_center().justify_center();
    room.child(icon(Icon::symbolic("folder-symbolic", Icon::Folder), 20.)).into_any_element()
}

/// A row for each in their order. Apps come once they are read.
pub fn page(record: &Record, is_locked: bool, model: &Entity<Model>, cx: &App) -> Vec<AnyElement> {
    let state = model.read(cx);
    let written = list(state.now(PROVIDERS));
    let there = state.providers().unwrap_or_default();
    let all = providers(&written, there.iter().map(|(id, is_on)| (&**id, *is_on)));
    // One that is gone keeps its place in the list.
    let is_there = |id: &str| id == FILES || there.iter().any(|(other, _)| other == id) && state.program(id).is_some();
    let shown: Vec<_> = (0..all.len()).filter(|at| is_there(&all[*at].0)).collect();
    let row = |(place, at): (usize, &usize)| {
        let (id, is_on) = &all[*at];
        let program = state.program(id);
        let step = |to: Option<usize>| {
            let mut all = all.clone();
            all.swap(*at, *shown.get(to?)?);
            Some(of_providers(&all))
        };
        let mut turned = all.clone();
        turned[*at].1 = !is_on;
        let ordered = Ordered {
            key: PROVIDERS,
            id: format!("provider-{id}"),
            label: program.map_or("Files", |app| &app.name).to_owned(),
            picture: program.map_or_else(|| Some(folder()), picture),
            is_on: *is_on,
            ways: [step(place.checked_sub(1)), step(Some(place + 1))],
            turned: of_providers(&turned),
        };
        ordered.row(is_locked, model, cx)
    };
    let rows: Vec<_> = shown.iter().enumerate().map(row).collect();
    let mut parts: Vec<_> = trouble(PROVIDERS, model, cx).into_iter().collect();
    parts.push(prefs::group(Some("Results From".into())).beside(dot(record, state, cx)).rows(rows).build(cx));
    parts
}
