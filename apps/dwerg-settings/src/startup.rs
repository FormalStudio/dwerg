//! Programs started with the session, including private overrides of system desktop files.
use super::{Shown, View, default_apps::Change, prefs};
use nd::prelude::*;

impl View {
    pub(super) fn startup(&self, cx: &Context<Self>) -> Vec<prefs::Group> {
        let mut groups = self.app_message(cx);
        let Some(snapshot) = &self.applications.snapshot else { return groups };
        let busy = self.applications.busy;
        let disabled = busy || snapshot.installed.is_empty();
        let add = button("add-startup", "Add…")
            .tab_stop(!disabled)
            .disabled(disabled)
            .on_click(cx.listener(|view, _: &ClickEvent, window, cx| view.show(Shown::AddStartup, window, cx)));
        let mut group = prefs::group(Some("Startup Apps".into())).beside(Some(add.into_any_element()));
        if snapshot.startup.is_empty() {
            group = group.rows([prefs::row("no-startup".into(), "No Startup Apps").dimmed(true).build(cx)]);
        }
        groups.push(group.rows(snapshot.startup.iter().map(|entry| {
            let id = entry.id.clone();
            let enabled = switch(format!("startup-{id}"))
                .label(entry.name.clone())
                .checked(entry.on)
                .tab_stop(!busy)
                .disabled(busy)
                .on_toggle(cx.listener(move |view, to: &Toggled, _, cx| {
                    view.change_app(Change::Toggle(id.clone(), to.checked), cx)
                }));
            let id = entry.id.clone();
            let remove =
                icon_button(format!("remove-startup-{id}"), Icon::symbolic("user-trash-symbolic", Icon::Trash))
                    .tooltip(format!("Remove {} from Start at Login", entry.name))
                    .tab_stop(!busy)
                    .disabled(busy)
                    .on_click(
                        cx.listener(move |view, _: &ClickEvent, _, cx| view.change_app(Change::Remove(id.clone()), cx)),
                    );
            prefs::row(format!("startup-{}-row", entry.id), entry.name.clone())
                .help((entry.delay > 0).then(|| format!("Starts after {} s", entry.delay)))
                .control(h_flex().items_center().gap(px(12.)).child(enabled).child(remove))
                .build(cx)
        })));
        groups
    }

    pub(super) fn choose_startup(&self, cx: &Context<Self>) -> Vec<prefs::Group> {
        let mut groups = self.app_message(cx);
        let Some(snapshot) = &self.applications.snapshot else { return groups };
        let query = self.filter_apps.read(cx).text().to_lowercase();
        let field = search_field("filter-startup", &self.filter_apps).label("Search Apps").placeholder("Search Apps");
        let mut rows = Vec::new();
        for (name, file) in &snapshot.installed {
            let Some(id) = file.file_stem().and_then(|id| id.to_str()) else { continue };
            let words = format!("{name} {id}").to_lowercase();
            if !query.split_whitespace().all(|part| words.contains(part)) {
                continue;
            }
            let path = file.clone();
            let add = button(format!("start-{id}"), "Add")
                .tab_stop(!self.applications.busy)
                .disabled(self.applications.busy)
                .on_click(
                    cx.listener(move |view, _: &ClickEvent, _, cx| view.change_app(Change::Add(path.clone()), cx)),
                );
            rows.push(prefs::row(format!("start-{id}-row"), name.clone()).control(add).build(cx));
        }
        if rows.is_empty() {
            rows.push(prefs::row("no-matches".into(), "No Apps Found").dimmed(true).build(cx));
        }
        groups.push(prefs::group(None).above(field.into_any_element()).rows(rows));
        groups
    }
}
