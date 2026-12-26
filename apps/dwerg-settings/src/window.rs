//! The window: the pages at the side, and the one that is shown or what was found.

use std::collections::BTreeSet;

use dwerg_settings::{Level, Page, Record, records, search};
use nd::prelude::*;

use crate::{
    Model, PAGES,
    control::{open, said},
    pages::{page, place},
    row::row,
};

/// Takes a key out of the user's file.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = settings, no_json)]
pub struct UseDefault(pub SharedString);

/// What the window shows while nothing is searched for.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Shown {
    /// A page, by its id.
    Page(&'static str),
    /// The page of an app, by the app's id.
    App(String),
}

/// The window.
pub struct View {
    model: Entity<Model>,
    shown: Shown,
    searched: Entity<TextFieldState>,
    /// Where "Advanced" is open.
    open: BTreeSet<Shown>,
}

impl View {
    /// The window with a page.
    pub fn new(model: Entity<Model>, first: Page, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let searched = cx.new(|cx| TextFieldState::new(window, cx).placeholder("Search"));
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        cx.observe(&searched, |_, _, cx| cx.notify()).detach();
        Self { model, shown: Shown::Page(place(first).id), searched, open: BTreeSet::new() }
    }

    /// Shows a page.
    pub fn show(&mut self, shown: Shown, window: &mut Window, cx: &mut Context<Self>) {
        self.shown = shown;
        self.searched.update(cx, |searched, cx| searched.set_text("", window, cx));
        cx.notify();
    }

    fn sidebar(&self, is_searching: bool, cx: &mut Context<Self>) -> Pane {
        let list = PAGES.iter().fold(source_list("pages"), |list, (group, pages)| {
            let has_settings = |page: &&Page| records().iter().any(|record| record.about.page == **page);
            list.section(
                *group,
                pages.iter().filter(has_settings).map(|page| {
                    let place = place(*page);
                    source_item(place.id, place.title).icon(place.icon)
                }),
            )
        });
        let selected = match &self.shown {
            _ if is_searching => None,
            Shown::Page(id) => Some(*id),
            Shown::App(_) => Some(place(Page::Apps).id),
        };
        let list = list.selected_opt(selected.map(Into::into)).on_select(cx.listener(
            |this, to: &SourceSelected, window, cx| {
                if let Some(page) = page(&to.id) {
                    this.show(Shown::Page(place(page).id), window, cx);
                }
            },
        ));
        sidebar().min_w(px(250.)).child(list)
    }

    fn is_named_after(shown: &Shown, section: &str) -> bool {
        matches!(shown, Shown::Page(id) if *id == section)
    }

    /// The settings that are on what is shown.
    fn is_here(shown: &Shown, record: &Record) -> bool {
        match shown {
            Shown::Page(id) => place(record.about.page).id == *id,
            Shown::App(_) => record.key.contains('*'),
        }
    }

    fn page(&self, cx: &mut Context<Self>) -> AnyElement {
        let model = self.model.read(cx);
        let mut form = form();
        let rows: Vec<_> = match &self.shown {
            Shown::App(app) => {
                let of = records().iter().filter(|record| Self::is_here(&self.shown, record));
                of.map(|record| (record, record.key_of(app))).collect()
            }
            shown => {
                let on = |record: &Record| Self::is_here(shown, record) && !record.key.contains('*');
                model.settings(on)
            }
        };
        if self.shown == Shown::Page(place(Page::Apps).id) {
            form = form.child(self.apps(cx));
        }
        let of = |level: Level| rows.iter().filter(move |(record, _)| record.about.level == level);
        let mut sections: Vec<&str> = of(Level::Shown).map(|(record, _)| section(record)).collect();
        sections.dedup();
        // The one that the page is named after comes first, wherever it is in the file.
        sections.sort_by_key(|name| !Self::is_named_after(&self.shown, name));
        for name in &sections {
            let rows = of(Level::Shown).filter(|(record, _)| section(record) == *name);
            let title = form_section().when(sections.len() > 1, |section| section.title(title(name)));
            form = form.child(title.children(rows.map(|(record, key)| self.row(record, key, cx))));
        }
        for (record, apps) in self.of_apps(cx) {
            let rows = apps.into_iter().map(|(app, key)| row(app, record, &key, &self.model, cx));
            form = form.child(form_section().title(record.about.label).children(rows.collect::<Vec<_>>()));
        }
        if of(Level::Advanced).next().is_some() {
            let is_open = self.open.contains(&self.shown);
            let (icon, tooltip) = if is_open { (Icon::ChevronUp, "Close") } else { (Icon::ChevronDown, "Open") };
            let toggle =
                icon_button("advanced", icon).tooltip(tooltip).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    if !this.open.remove(&this.shown) {
                        this.open.insert(this.shown.clone());
                    }
                    cx.notify();
                }));
            let rows = of(Level::Advanced).filter(|_| is_open);
            let rows: Vec<_> = rows.map(|(record, key)| self.row(record, key, cx)).collect();
            form =
                form.child(form_section().child(form_row("Advanced").id("advanced-row").child(toggle)).children(rows));
        }
        form.child(self.reset(cx)).into_any_element()
    }

    fn is_searching(&self, cx: &App) -> bool {
        !self.searched.read(cx).text().trim().is_empty()
    }

    fn row(&self, record: &'static Record, key: &str, cx: &App) -> AnyElement {
        row(self.label(record, key, cx), record, key, &self.model, cx)
    }

    /// What a setting is called, with the app that it is of unless that is what is shown.
    fn label(&self, record: &Record, key: &str, cx: &App) -> String {
        let is_shown = |app: &str| !self.is_searching(cx) && self.shown == Shown::App(app.to_owned());
        match self.model.read(cx).app(record, key) {
            Some(app) if !is_shown(app) => format!("{}, {app}", record.about.label),
            _ => record.about.label.to_owned(),
        }
    }

    /// What this page has for each app, when it is not the page of apps: the record, and the apps with their keys.
    fn of_apps(&self, cx: &App) -> Vec<(&'static Record, Vec<(String, String)>)> {
        let model = self.model.read(cx);
        let is_here = |record: &&Record| {
            let is_shown = matches!(&self.shown, Shown::Page(_)) && Self::is_here(&self.shown, record);
            is_shown && record.key.contains('*') && record.about.page != Page::Apps
        };
        let apps = |record: &Record| model.apps().into_iter().map(|app| (app.to_owned(), record.key_of(app))).collect();
        let of = records().iter().filter(is_here).map(|record| (record, apps(record)));
        of.filter(|(_, apps): &(_, Vec<_>)| !apps.is_empty()).collect()
    }

    /// The apps that something is set for.
    fn apps(&self, cx: &mut Context<Self>) -> FormSection {
        let apps: Vec<_> = self.model.read(cx).apps().into_iter().map(ToOwned::to_owned).collect();
        if apps.is_empty() {
            let help = "An app is here when something is set for it alone.";
            return form_section().child(form_row("No Apps").id("no-apps").help(help));
        }
        let this = cx.weak_entity();
        form_section().children(apps.into_iter().map(|app| {
            let (this, id) = (this.clone(), format!("app-{app}"));
            navigation_row(id, app.clone(), move |_, window, cx| {
                let _ = this.update(cx, |this, cx| this.show(Shown::App(app.clone()), window, cx));
            })
        }))
    }

    /// What the user has changed on what is shown.
    fn changed(&self, cx: &App) -> Vec<(&'static Record, String)> {
        let model = self.model.read(cx);
        let mut changed = model.changed(|record| Self::is_here(&self.shown, record));
        if let Shown::App(app) = &self.shown {
            changed.retain(|(record, key)| *key == record.key_of(app));
        }
        changed
    }

    fn reset(&self, cx: &mut Context<Self>) -> FormSection {
        let count = self.changed(cx).len();
        let help = match count {
            0 => "Everything here is as it was at first.".to_owned(),
            1 => "One setting is changed.".to_owned(),
            count => format!("{count} settings are changed."),
        };
        let is_locked = self.model.read(cx).broken().is_some_and(|(_, is_locked)| is_locked);
        let button = button("reset", "Reset…")
            .disabled(count == 0 || is_locked)
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.ask_to_reset(window, cx)));
        form_section().child(form_row("Reset This Page").id("reset-row").help(help).child(button))
    }

    /// Says what a reset changes, and does it after a yes.
    fn ask_to_reset(&self, window: &mut Window, cx: &mut Context<Self>) {
        let (changed, model) = (self.changed(cx), self.model.clone());
        let line = |(record, key): &(&Record, String)| {
            let now = said(record, model.read(cx).value(record, key));
            format!("{}: {now} → {}", self.label(record, key, cx), said(record, record.default.as_ref()))
        };
        let lines: Vec<_> = changed.iter().map(line).collect();
        window.confirm(cx, "Reset This Page?", Some(lines.join("\n").into()), "Reset", move |yes, cx| {
            if yes {
                model.update(cx, |model, cx| changed.iter().for_each(|(_, key)| model.set(key, None, cx)));
            }
        });
    }

    fn found(&self, text: &str, cx: &mut Context<Self>) -> AnyElement {
        let model = self.model.read(cx);
        let found = search(text);
        let mut pages: Vec<Page> = Vec::new();
        for record in &found {
            if !pages.contains(&record.about.page) {
                pages.push(record.about.page);
            }
        }
        if pages.is_empty() {
            return status_page("Nothing Found").icon(Icon::Search).description("Try other words.").into_any_element();
        }
        let sections = pages.into_iter().map(|page| {
            let rows = found.iter().filter(|record| record.about.page == page).flat_map(|record| {
                let keys = if record.key.contains('*') {
                    model.apps().into_iter().map(|app| record.key_of(app)).collect()
                } else {
                    vec![record.key.clone()]
                };
                keys.into_iter().map(|key| self.row(record, &key, cx)).collect::<Vec<_>>()
            });
            form_section().title(place(page).title).children(rows.collect::<Vec<_>>())
        });
        form().children(sections.collect::<Vec<_>>()).into_any_element()
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = self.searched.read(cx).text().trim().to_owned();
        let is_searching = self.is_searching(cx);
        let title: SharedString = match &self.shown {
            _ if is_searching => "Search".into(),
            Shown::Page(id) => page(id).map_or("Settings", |page| place(page).title).into(),
            Shown::App(app) => app.clone().into(),
        };
        let content = if is_searching { self.found(&text, cx) } else { self.page(cx) };
        let id = if is_searching { "found".to_owned() } else { format!("{:?}", self.shown) };
        let mut column = v_flex().size_full();
        if let Some((trouble, _)) = self.model.read(cx).broken() {
            let file = self.model.read(cx).file().to_owned();
            column = column.child(banner("broken", trouble).action("Open File").on_action(move |_, _, _| open(&file)));
        }
        let mut toolbar = toolbar().title(title).sidebar_toggle();
        if matches!(self.shown, Shown::App(_)) && !is_searching {
            let back =
                icon_button("back", Icon::ArrowLeft).tooltip("Back").on_click(cx.listener(
                    |this, _: &ClickEvent, window, cx| this.show(Shown::Page(place(Page::Apps).id), window, cx),
                ));
            toolbar = toolbar.navigation(back);
        }
        scaffold()
            .key_context("Settings")
            .on_action(cx.listener(|this, UseDefault(key): &UseDefault, _, cx| {
                this.model.update(cx, |model, cx| model.set(key, None, cx));
            }))
            .toolbar(toolbar.persistent_search(search_field("search", &self.searched)))
            .sidebar(self.sidebar(is_searching, cx))
            // Another page is another element, so it starts at its top.
            .content(column.child(div().id(id).flex_1().min_h_0().child(content)))
    }
}

/// The settings that belong together, by the first part of their key.
fn section(record: &Record) -> &str {
    record.key.split('.').next().unwrap_or_default()
}

fn title(section: &str) -> String {
    let of =
        |word: &str| word.chars().take(1).flat_map(char::to_uppercase).chain(word.chars().skip(1)).collect::<String>();
    section.split('-').map(of).collect::<Vec<_>>().join(" ")
}
