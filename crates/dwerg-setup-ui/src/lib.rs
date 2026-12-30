//! Setup views for an installer or Settings. The host chooses when to apply a selection.

pub mod language;
pub mod layout_picker;
pub mod user_form;
pub mod wifi_join;
pub mod zone_map;

use nd::prelude::*;

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = setup, no_json)]
struct Navigate(i8);

pub fn bind_keys(cx: &mut App) {
    zone_map::bind_keys(cx);
    let list = Some("SetupResults");
    cx.bind_keys([
        KeyBinding::new("up", Navigate(-1), list),
        KeyBinding::new("down", Navigate(1), list),
        KeyBinding::new("enter", Navigate(0), list),
    ]);
}

fn results(
    id: &'static str,
    rows: Vec<SourceNode>,
    selected: Option<SharedString>,
    choose: impl Fn(&SourceSelected, bool, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let keys: Vec<_> = rows.iter().map(|row| row.id.clone()).collect();
    let at = keys.iter().position(|key| Some(key) == selected.as_ref());
    let choose = std::rc::Rc::new(choose);
    let click = choose.clone();
    let list = source_list(id)
        .nodes(rows)
        .selected_opt(selected)
        .on_select(move |row, window, cx| click(row, true, window, cx));
    div()
        .id(format!("{id}-results"))
        .size_full()
        .focusable()
        .key_context("SetupResults")
        .on_action(move |step: &Navigate, window, cx| {
            let next = at.map_or(0, |i| i.saturating_add_signed(isize::from(step.0)));
            if let Some(id) = keys.get(next) {
                choose(&SourceSelected { id: id.clone() }, step.0 == 0, window, cx);
            }
        })
        .child(list)
        .into_any_element()
}
