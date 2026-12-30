//! The searchable XKB list shared with the Keyboard page.

use dwerg_setup::Layout;
use nd::prelude::*;

pub fn choices(layouts: &[Layout], in_use: &[String], wanted: &str) -> Vec<(String, String)> {
    let query = wanted.to_lowercase();
    layouts
        .iter()
        .filter_map(|layout| {
            let name = String::from(layout.layout.clone());
            let words = format!("{} {name}", layout.label).to_lowercase();
            (!in_use.contains(&name) && query.split_whitespace().all(|word| words.contains(word)))
                .then(|| (name, layout.label.clone()))
        })
        .collect()
}

pub fn list(
    choices: Vec<(String, String)>,
    selected: Option<String>,
    pick: impl Fn(&SourceSelected, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let nodes = choices.into_iter().map(|(name, label)| source_node(name, label));
    let list = crate::results("layouts", nodes.collect(), selected.map(Into::into), move |row, _, window, cx| {
        pick(row, window, cx)
    });
    div().flex_1().min_h_0().w_full().child(list).into_any_element()
}
