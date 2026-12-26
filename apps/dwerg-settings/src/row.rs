//! A setting as a row: its name, what it does, its control, and where its value is from.

use std::rc::Rc;

use dwerg_settings::{Applies, Origin, Record, Waits};
use nd::prelude::*;

use crate::{
    Model, UseDefault,
    control::{Now, Set, control, said},
};

/// The row of a key. Its control has the key for an id, so a test and a screen reader find it.
pub fn row(label: String, record: &'static Record, key: &str, model: &Entity<Model>, cx: &App) -> AnyElement {
    let state = model.read(cx);
    let waits = record.about.more.waits;
    let is_locked = state.broken().is_some_and(|(_, is_locked)| is_locked);
    let disabled = is_locked || matches!(waits, Some(Waits::For(_)));
    let set: Set = {
        let (model, key) = (model.clone(), key.to_owned());
        Rc::new(move |value, cx| {
            model.update(cx, |model, cx| match value {
                Ok(value) => model.set(&key, value, cx),
                Err(error) => model.refuse(&key, error, cx),
            });
        })
    };
    let now = Now { record, key, value: state.value(record, key), disabled };
    let control = control(&now, state.file(), &set);
    let mut line = h_flex().gap_2().items_center();
    if let Some(way) = way_back(record, key, state.origin(key), is_locked) {
        line = line.child(way);
    }
    let row = form_row(label).id(format!("{key}-row")).child(line.child(control));
    let said = under(record, state.trouble(key));
    if said.is_empty() { row } else { row.help(said) }.into_any_element()
}

/// What stands under the label. Nothing for most, whose label says it.
fn under(record: &Record, trouble: Option<String>) -> String {
    let more = &record.about.more;
    let waits = match more.waits {
        Some(Waits::For(_)) => Some("Not yet.".to_owned()),
        Some(Waits::Partly(_, what)) => Some(format!("Not yet for {what}.")),
        None => None,
    };
    let applies = match more.applies {
        Applies::AtOnce => None,
        Applies::NewWindows => Some("Open windows stay as they are.".to_owned()),
        Applies::NextLogin => Some("From the next login on.".to_owned()),
    };
    let note = Some(more.note.to_owned()).filter(|note| !note.is_empty());
    [trouble, waits, note, applies].into_iter().flatten().collect::<Vec<_>>().join(" ")
}

/// Beside a value that is not the default: where it is from, and the default again.
fn way_back(record: &'static Record, key: &str, origin: &Origin, is_locked: bool) -> Option<impl IntoElement> {
    let from = match origin {
        Origin::Default => return None,
        Origin::Plugin(name) => format!("Set by {name}, a plugin"),
        Origin::User => "Set by you".to_owned(),
    };
    let default = format!("Default: {}", said(record, record.default.as_ref()));
    let (tooltip, key, is_user) = (format!("{from}. {default}"), key.to_owned(), *origin == Origin::User);
    let button = menu_button(format!("{key}-origin"), Icon::RotateCcw, move |menu, _, _| {
        let menu = menu.heading(from.clone()).heading(default.clone());
        if is_user && !is_locked { menu.item("Use the Default", UseDefault(key.clone().into())) } else { menu }
    });
    Some(button.tooltip(tooltip))
}
