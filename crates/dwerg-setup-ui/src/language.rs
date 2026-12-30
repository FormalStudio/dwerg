//! Languages and the formats for dates, times and amounts.

use std::time::SystemTime;

use dwerg_setup::LocaleName;
use nd::prelude::*;

pub fn list(
    installed: &[LocaleName],
    search: &Entity<TextFieldState>,
    selected: &str,
    pick: impl Fn(&SourceSelected, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let wanted = search.read(cx).text();
    let nodes: Vec<_> = installed
        .iter()
        .filter(|locale| locale.matches(wanted))
        .map(|locale| source_node(locale.name.clone(), locale.label.clone()))
        .collect();
    let list = v_flex().flex_1().min_h_0().w_full().gap(px(12.)).child(
        search_field("locale-search", search)
            .placeholder("Search languages and regions")
            .label("Search languages and regions"),
    );
    if nodes.is_empty() {
        let line = if installed.is_empty() { "No languages installed" } else { "No matching languages" };
        return list.child(text(line).text_color(cx.theme().text.secondary)).into_any_element();
    }
    let choices = crate::results("locales", nodes, Some(selected.to_owned().into()), move |row, _, window, cx| {
        pick(row, window, cx)
    });
    list.child(div().flex_1().min_h_0().child(choices)).into_any_element()
}

pub fn examples(selected: &str, now: SystemTime, cx: &App) -> AnyElement {
    let values = LocaleName::of(selected).examples(now);
    let rows = ["Date", "Time", "Number", "Currency"].into_iter().zip(values).map(|(label, value)| {
        h_flex()
            .justify_between()
            .items_center()
            .h(px(32.))
            .child(text(label).text_color(cx.theme().text.secondary))
            .child(text(value))
    });
    v_flex()
        .id("formats-preview")
        .w_full()
        .rounded(px(12.))
        .bg(cx.theme().surface.raised)
        .px(px(16.))
        .py(px(8.))
        .children(rows)
        .into_any_element()
}
