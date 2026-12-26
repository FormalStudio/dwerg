//! The window: the pages at the side, and the one that is shown or what was found.

use std::collections::BTreeSet;

use dwerg_settings::{Level, Page, Record, Waits, records, search};
use nd::prelude::*;

use crate::{
    Model, PAGES,
    control::{open, said},
    pages::{homes, page, place},
    prefs,
    row::{Said, row},
    words,
};

/// How wide the window is at least for the pages beside the one that is shown.
const TWO_PANES: f32 = 740.;
const SIDEBAR: Pixels = px(260.);

/// Takes a key out of the user's file.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = settings, no_json)]
pub struct UseDefault(pub SharedString);

actions!(settings, [Find, Leave, Back]);

/// The keys of the window.
pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-f", Find, Some("Settings")),
        KeyBinding::new("escape", Leave, Some("Settings")),
        KeyBinding::new("alt-left", Back, Some("Settings")),
    ]);
}

/// What the window shows while nothing is searched for.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Shown {
    /// A page, by its id.
    Page(&'static str),
    /// The page of an app, by the app's id.
    App(String),
}

impl Shown {
    fn title(&self) -> SharedString {
        match self {
            Self::Page(id) => page(id).map_or("Settings", |page| place(page).title).into(),
            Self::App(app) => app.clone().into(),
        }
    }

    /// Whether a setting is on it.
    fn has(&self, record: &Record) -> bool {
        match self {
            Self::Page(id) => place(record.about.page).id == *id,
            Self::App(_) => record.key.contains('*'),
        }
    }
}

/// Which part of a window without room for two is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    List,
    Page,
    /// The page, under a field to search in.
    Finding,
}

/// The window.
pub struct View {
    model: Entity<Model>,
    shown: Shown,
    searched: Entity<TextFieldState>,
    /// Where "Advanced" is open.
    open: BTreeSet<Shown>,
    part: Part,
    /// Whether the field to search in gets the focus once it is there.
    is_to_find: bool,
}

impl View {
    /// The window with a page.
    pub fn new(model: Entity<Model>, first: Page, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let searched = cx.new(|cx| TextFieldState::new(window, cx).placeholder("Search Settings"));
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        cx.observe(&searched, |_, _, cx| cx.notify()).detach();
        let shown = Shown::Page(place(first).id);
        Self { model, shown, searched, open: BTreeSet::new(), part: Part::Page, is_to_find: false }
    }

    /// Shows a page.
    pub fn show(&mut self, shown: Shown, window: &mut Window, cx: &mut Context<Self>) {
        self.shown = shown;
        self.part = Part::Page;
        self.clear(window, cx);
    }

    fn clear(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.searched.update(cx, |searched, cx| searched.set_text("", window, cx));
        cx.notify();
    }

    fn find(&mut self, cx: &mut Context<Self>) {
        if self.part == Part::Page {
            self.part = Part::Finding;
        }
        self.is_to_find = true;
        cx.notify();
    }

    /// Ends the search. Says whether there was one.
    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let was = self.is_searching(cx) || self.part == Part::Finding;
        if self.part == Part::Finding {
            self.part = Part::Page;
        }
        if was {
            self.clear(window, cx);
        }
        was
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.leave(window, cx) {
            return;
        }
        match self.shown {
            Shown::App(_) => self.show(Shown::Page(place(Page::Apps).id), window, cx),
            Shown::Page(_) => {
                self.part = Part::List;
                cx.notify();
            }
        }
    }

    fn is_searching(&self, cx: &App) -> bool {
        !self.searched.read(cx).text().trim().is_empty()
    }

    fn field(&self, cx: &App) -> TextField {
        let length = self.searched.read(cx).text().chars().count();
        search_field("search", &self.searched).label("Search Settings").select_on_focus(0..length)
    }

    fn list(&self, selected: Option<&'static str>, cx: &mut Context<Self>) -> impl IntoElement {
        let mut nodes = Vec::new();
        for (group, pages) in PAGES {
            let has_settings = |page: &&Page| records().iter().any(|record| record.about.page == **page);
            let places: Vec<_> = pages.iter().filter(has_settings).map(|page| place(*page)).collect();
            let node = |place: &crate::Place| source_node(place.id, place.title).icon(place.icon);
            match &places[..] {
                [] => {}
                [place] if place.title == group => {
                    nodes.extend([source_separator(format!("group-{group}"), ""), node(place)]);
                }
                places => {
                    let id = format!("group-{group}");
                    nodes.push(source_section(id.clone(), group));
                    nodes.extend(places.iter().map(|place| node(place).parent(id.clone())));
                }
            }
        }
        source_list("pages").nodes(nodes).selected_opt(selected.map(Into::into)).on_select(cx.listener(
            |this, to: &SourceSelected, window, cx| {
                if let Some(page) = page(&to.id) {
                    this.show(Shown::Page(place(page).id), window, cx);
                }
            },
        ))
    }

    fn page(&self, is_narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let mut groups = Vec::new();
        let mut advanced = Vec::new();
        let on = |level: Level| {
            let is_it = move |record: &&Record| record.about.level == level && self.shown.has(record);
            records().iter().filter(is_it)
        };
        match &self.shown {
            Shown::App(app) => {
                let rows =
                    |level| on(level).map(|record| self.row(record, &record.key_of(app), cx)).collect::<Vec<_>>();
                groups.push(prefs::group(None).rows(rows(Level::Shown)));
                advanced = rows(Level::Advanced);
            }
            Shown::Page(id) => {
                if *id == place(Page::Apps).id {
                    groups.push(self.apps(cx));
                }
                for (title, records) in page(id).map(homes).unwrap_or_default() {
                    let here = records.into_iter().filter(|record| words::is_shown(record, self.model.read(cx)));
                    let rows: Vec<_> = here.map(|record| self.row(record, &record.key, cx)).collect();
                    groups.push(prefs::group((!title.is_empty()).then(|| title.into())).rows(rows));
                }
                for (record, apps) in self.of_apps(cx) {
                    let rows = apps.into_iter().map(|(app, key)| {
                        row(Said { label: app, of: None, is_found: false }, record, &key, &self.model, cx)
                    });
                    groups.push(prefs::group(Some(record.about.label.into())).rows(rows.collect::<Vec<_>>()));
                }
                let of_all = on(Level::Advanced).filter(|record| !record.key.contains('*'));
                advanced.extend(of_all.map(|record| self.row(record, &record.key, cx)));
            }
        }
        if !advanced.is_empty() {
            groups.push(self.advanced(advanced, cx));
        }
        let mut groups: Vec<_> =
            groups.into_iter().filter(|group| !group.is_empty()).map(|group| group.build(cx)).collect();
        groups.push(self.reset(cx));
        prefs::page(format!("{:?}", self.shown), is_narrow, groups)
    }

    /// The row that opens what few people need, and that under it.
    fn advanced(&self, rows: Vec<AnyElement>, cx: &mut Context<Self>) -> prefs::Group {
        let is_open = self.open.contains(&self.shown);
        let (icon, name) = if is_open {
            (Icon::ChevronDown, "Hide Advanced Settings")
        } else {
            (Icon::ChevronRight, "Show Advanced Settings")
        };
        let toggle = |this: &mut Self, cx: &mut Context<Self>| {
            if !this.open.remove(&this.shown) {
                this.open.insert(this.shown.clone());
            }
            cx.notify();
        };
        let button = icon_button("advanced", icon)
            .tooltip(name)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| toggle(this, cx)));
        let this = cx.weak_entity();
        let press = move |_: &mut Window, cx: &mut App| {
            let _ = this.update(cx, toggle);
        };
        let row = prefs::row("advanced-row".into(), "Advanced").control(button).on_press(press).build(cx);
        prefs::group(None).rows([row]).rows(rows.into_iter().filter(|_| is_open))
    }

    /// A setting on its own page.
    fn row(&self, record: &'static Record, key: &str, cx: &App) -> AnyElement {
        let label = words::short(record).to_owned();
        row(Said { label, of: None, is_found: false }, record, key, &self.model, cx)
    }

    /// What this page has for each app, when it is not the page of apps: the record, and the apps with their keys.
    fn of_apps(&self, cx: &App) -> Vec<(&'static Record, Vec<(String, String)>)> {
        let model = self.model.read(cx);
        let is_here =
            |record: &&Record| self.shown.has(record) && record.key.contains('*') && record.about.page != Page::Apps;
        let apps = |record: &Record| model.apps().into_iter().map(|app| (app.to_owned(), record.key_of(app))).collect();
        records().iter().filter(is_here).map(|record| (record, apps(record))).collect()
    }

    /// The apps that something is set for.
    fn apps(&self, cx: &mut Context<Self>) -> prefs::Group {
        let apps: Vec<_> = self.model.read(cx).apps().into_iter().map(ToOwned::to_owned).collect();
        if apps.is_empty() {
            let help = "An app is here when something is set for it alone.".to_owned();
            return prefs::group(None).rows([prefs::row("no-apps".into(), "No Apps").help([help]).build(cx)]);
        }
        let rows = apps.into_iter().map(|app| {
            let (this, to) = (cx.weak_entity(), app.clone());
            let open = std::rc::Rc::new(move |window: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| this.show(Shown::App(to.clone()), window, cx));
            });
            let press = open.clone();
            let button = icon_button(format!("app-{app}"), Icon::ChevronRight)
                .tooltip(app.clone())
                .on_click(move |_: &ClickEvent, window, cx| open(window, cx));
            let row = prefs::row(format!("app-{app}-row"), app).control(button);
            row.on_press(move |window, cx| press(window, cx)).build(cx)
        });
        prefs::group(None).rows(rows.collect::<Vec<_>>())
    }

    /// What the user has changed on what is shown, and can change here.
    fn changed(&self, cx: &App) -> Vec<(&'static Record, String)> {
        let is_here =
            |record: &Record| self.shown.has(record) && !matches!(record.about.more.waits, Some(Waits::For(_)));
        let mut changed = self.model.read(cx).changed(is_here);
        if let Shown::App(app) = &self.shown {
            changed.retain(|(record, key)| *key == record.key_of(app));
        }
        changed
    }

    fn reset(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_locked = self.model.read(cx).broken().is_some_and(|(_, is_locked)| is_locked);
        let button = button("reset", "Reset This Page…")
            .disabled(is_locked || self.changed(cx).is_empty())
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.ask_to_reset(window, cx)));
        h_flex().justify_center().child(button).into_any_element()
    }

    /// Says what a reset changes, and does it after a yes.
    fn ask_to_reset(&self, window: &mut Window, cx: &mut Context<Self>) {
        let (changed, model) = (self.changed(cx), self.model.clone());
        let line = |(record, key): &(&'static Record, String)| {
            let state = model.read(cx);
            let of = state.app(record, key).filter(|app| self.shown != Shown::App((*app).to_owned()));
            let of = of.map(|app| format!(", {app}")).unwrap_or_default();
            let [now, then] = [state.value(record, key), state.beneath(record, key).1].map(|value| said(record, value));
            format!("{}{of}: {now} → {then}", record.about.label)
        };
        let lines: Vec<_> = changed.iter().map(line).collect();
        let title = format!("Reset {}?", self.shown.title());
        window.confirm(cx, title, Some(lines.join("\n").into()), "Reset", move |yes, cx| {
            if yes {
                model.update(cx, |model, cx| changed.iter().for_each(|(_, key)| model.set(key, None, cx)));
            }
        });
    }

    fn found(&self, text: &str, is_narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let found = search(text);
        let mut pages: Vec<Page> = Vec::new();
        for record in &found {
            if !pages.contains(&record.about.page) {
                pages.push(record.about.page);
            }
        }
        if pages.is_empty() {
            let clear = button("clear-search", "Clear Search")
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.clear(window, cx)));
            let title = format!("No Results for “{text}”");
            return status_page(title).icon(Icon::Search).child(clear).into_any_element();
        }
        let groups = pages.into_iter().map(|page| {
            let place = place(page);
            let rows = found.iter().filter(|record| record.about.page == page);
            let rows: Vec<_> = rows.flat_map(|record| self.found_rows(record, cx)).collect();
            prefs::group(Some(place.title.into())).icon(place.icon).rows(rows).build(cx)
        });
        let groups = groups.collect();
        prefs::page(format!("found-{text}"), is_narrow, groups)
    }

    /// A setting among what was found: once for each app that something is set for where it is of apps.
    fn found_rows(&self, record: &'static Record, cx: &Context<Self>) -> Vec<AnyElement> {
        let label = record.about.label.to_owned();
        if !record.key.contains('*') {
            return vec![row(Said { label, of: None, is_found: true }, record, &record.key, &self.model, cx)];
        }
        let apps: Vec<_> = self.model.read(cx).apps().into_iter().map(ToOwned::to_owned).collect();
        if apps.is_empty() {
            let this = cx.weak_entity();
            let button = button(record.key.clone(), "Open Apps").on_click(move |_: &ClickEvent, window, cx| {
                let _ = this.update(cx, |this, cx| this.show(Shown::Page(place(Page::Apps).id), window, cx));
            });
            return vec![prefs::row(format!("{}-row", record.key), label).control(button).build(cx)];
        }
        let rows = apps.into_iter().map(|app| {
            let key = record.key_of(&app);
            row(Said { label: label.clone(), of: Some(app), is_found: true }, record, &key, &self.model, cx)
        });
        rows.collect()
    }

    fn toolbar(&self, part: Option<Part>, title: SharedString, cx: &mut Context<Self>) -> Toolbar {
        let back = |cx: &mut Context<Self>| {
            icon_button("back", Icon::ArrowLeft)
                .tooltip("Back")
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.back(window, cx)))
        };
        let toolbar = toolbar().title(title);
        match part {
            // The field is no search button of the header, which it is there without something around it.
            None => {
                let field = div().ml(px(6.)).w(SIDEBAR - px(24.)).child(self.field(cx));
                let toolbar = toolbar.sidebar_end(field).navigation(toolbar_sidebar_toggle());
                let is_below = matches!(self.shown, Shown::App(_)) && !self.is_searching(cx);
                if is_below { toolbar.navigation(back(cx)) } else { toolbar }
            }
            Some(Part::List) => toolbar,
            Some(Part::Finding) => toolbar.navigation(back(cx)),
            Some(Part::Page) => {
                let find = icon_button("find", Icon::Search)
                    .tooltip("Search Settings")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.find(cx)));
                toolbar.navigation(back(cx)).flexible_space().item(find)
            }
        }
    }
}

impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = self.searched.read(cx).text().trim().to_owned();
        let is_searching = !text.is_empty();
        let is_narrow = window.viewport_size().width < TWO_PANES;
        let part = is_narrow.then_some(self.part);
        let is_list = part == Some(Part::List) && !is_searching;
        let title = match &self.shown {
            _ if is_searching => "Search Results".into(),
            _ if is_list => "Settings".into(),
            shown => shown.title(),
        };
        if std::mem::take(&mut self.is_to_find) {
            // The field may only come with what is made here.
            let window = window.id();
            nd::system::spawn(async {}, move |(), cx| {
                cx.focus_id(window, "search");
            });
        }
        let mut column = v_flex().size_full();
        if let Some((trouble, _)) = self.model.read(cx).broken() {
            let file = self.model.read(cx).file().to_owned();
            column = column.child(banner("broken", trouble).action("Open File").on_action(move |_, _, _| open(&file)));
        }
        if matches!(part, Some(Part::List | Part::Finding)) || is_narrow && is_searching {
            column = column.child(div().w_full().flex_none().px(px(12.)).py(px(6.)).child(self.field(cx)));
        }
        let content = if is_searching {
            self.found(&text, is_narrow, cx)
        } else if is_list {
            div().flex_1().min_h_0().child(self.list(None, cx)).into_any_element()
        } else {
            self.page(is_narrow, cx)
        };
        let window = scaffold()
            .key_context("Settings")
            .on_action(cx.listener(|this, UseDefault(key): &UseDefault, _, cx| {
                this.model.update(cx, |model, cx| model.set(key, None, cx));
            }))
            .on_action(cx.listener(|this, _: &Find, _, cx| this.find(cx)))
            .on_action(cx.listener(|this, _: &Leave, window, cx| {
                if !this.leave(window, cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(move |this, _: &Back, window, cx| {
                if is_narrow || is_searching || matches!(this.shown, Shown::App(_)) {
                    this.back(window, cx);
                }
            }))
            .toolbar(self.toolbar(part, title, cx));
        let window = if is_narrow {
            window
        } else {
            let selected = match &self.shown {
                _ if is_searching => None,
                Shown::Page(id) => Some(*id),
                Shown::App(_) => Some(place(Page::Apps).id),
            };
            window.sidebar(sidebar().min_w(SIDEBAR).child(self.list(selected, cx)))
        };
        window.content(column.child(content))
    }
}
