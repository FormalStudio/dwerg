//! The window: the pages at the side, and the one that is shown or what was found.

use std::{collections::BTreeSet, rc::Rc, time::Duration};

use dwerg_settings::{Font, Level, Page, Record, Waits, records, search};
use nd::prelude::*;
use toml::Value;

use crate::{
    Family, Installed, Model, PAGES, appearance,
    control::{Now, open, said},
    displays::{self, Displays},
    fingers::{self, AddFinger, Shares},
    pages::{homes, page, place},
    prefs,
    row::{Said, dot, row, set, trouble},
    words,
};

/// How wide the window is at least for the pages beside the one that is shown.
const TWO_PANES: f32 = 740.;
const SIDEBAR: Pixels = px(260.);
/// How long a setting that was asked for is marked.
const MARKED: Duration = Duration::from_millis(1500);

/// The setting that is all displays, which have a page made for them.
const DISPLAYS: &str = "display";

/// Takes a key out of the user's file.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = settings, no_json)]
pub struct UseDefault(pub SharedString);

/// Gives a key something else, from a menu.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = settings, no_json)]
pub struct Put(pub SharedString, pub SharedString);

/// Takes away what the display that is picked has of its own under a name.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = settings, no_json)]
pub struct UseDisplayDefault(pub SharedString);

/// Shows the page on which a key is chosen.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = settings, no_json)]
pub struct Choose(pub SharedString);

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
    /// The page on which a setting is chosen, by its key.
    Choice(&'static str),
    /// The step in which a finger is added.
    Finger,
}

impl Shown {
    fn title(&self, model: &Model) -> SharedString {
        match self {
            Self::Page(id) => page(id).map_or("Settings", |page| fingers::title(page, model.reader())).into(),
            Self::Finger => fingers::title(Page::Fingerprint, model.reader()).into(),
            Self::App(app) => app.clone().into(),
            Self::Choice(key) => record(key).map_or("Settings", |record| record.about.label).into(),
        }
    }

    /// Whether a setting is on it.
    fn has(&self, record: &Record) -> bool {
        match self {
            Self::Page(id) => place(record.about.page).id == *id,
            Self::App(_) => record.key.contains('*'),
            Self::Choice(key) => record.key == *key,
            Self::Finger => false,
        }
    }

    /// The page above it.
    fn above(&self) -> Option<Page> {
        match self {
            Self::Page(_) => None,
            Self::App(_) => Some(Page::Apps),
            Self::Choice(key) => record(key).map(|record| record.about.page),
            Self::Finger => Some(Page::Fingerprint),
        }
    }
}

fn record(key: &str) -> Option<&'static Record> {
    records().iter().find(|record| record.key == key)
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
    /// What was searched for where a setting was opened from.
    left: String,
    /// What there is to choose from, once it has been read.
    installed: Option<Rc<Installed>>,
    /// How often that was read.
    reads: u64,
    /// The font that is looked at, before it is chosen.
    font: Option<Font>,
    families: Entity<TextFieldState>,
    displays: Entity<Displays>,
    shares: Entity<Shares>,
    /// A page or a setting that is to be shown.
    wanted: Option<String>,
    /// The setting that is marked, and how often one was.
    marked: (Option<String>, u64),
    /// The setting that was asked for, which its page has until another one is shown.
    asked: Option<String>,
}

impl View {
    /// The window with a page.
    pub fn new(model: Entity<Model>, first: Page, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let searched = cx.new(|cx| TextFieldState::new(window, cx).placeholder("Search Settings"));
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        let search = |this: &mut Self, _, cx: &mut Context<Self>| {
            if this.is_searching(cx) {
                this.end_step(cx);
            }
            cx.notify();
        };
        cx.observe(&searched, search).detach();
        let families = cx.new(|cx| TextFieldState::new(window, cx).placeholder("Search Fonts"));
        cx.observe(&families, |_, _, cx| cx.notify()).detach();
        let displays = cx.new(|cx| Displays::new(model.clone(), cx));
        cx.observe(&displays, |_, _, cx| cx.notify()).detach();
        let shares = cx.new(|_| Shares::new());
        cx.observe(&shares, |_, _, cx| cx.notify()).detach();
        let ink = shares.clone();
        cx.observe(&model, move |_, model, cx| fingers::follow(&ink, &model, cx)).detach();
        // Whether the file can be written changes without a word of it in the file, and a reader says not when it is there.
        let looks = model.clone();
        window.on_activate(move |_, cx| {
            looks.update(cx, |model, cx| {
                model.look(cx);
                model.look_for_reader();
            });
        });
        Self {
            model,
            shown: Shown::Page(place(first).id),
            searched,
            open: BTreeSet::new(),
            part: Part::Page,
            is_to_find: false,
            left: String::new(),
            installed: None,
            reads: 0,
            font: None,
            families,
            displays,
            shares,
            wanted: None,
            marked: (None, 0),
            asked: None,
        }
    }

    /// Shows a page by its id, or a setting by its key, as soon as the window draws.
    pub fn open(&mut self, wanted: &str, cx: &mut Context<Self>) {
        self.wanted = Some(wanted.to_owned());
        cx.notify();
    }

    /// The setting that is marked, by its key.
    pub fn marked(&self) -> Option<&str> {
        self.marked.0.as_deref()
    }

    fn go_to(&mut self, wanted: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(page) = page(wanted) {
            return self.show(Shown::Page(page.id()), window, cx);
        }
        let model = self.model.read(cx);
        let of_app = |record: &Record| {
            let is_it = |app: &&str| record.key.contains('*') && record.key_of(app) == wanted;
            model.apps().into_iter().find(is_it).map(ToOwned::to_owned)
        };
        let found = records().iter().find_map(|record| match of_app(record) {
            Some(app) => Some((record, Shown::App(app))),
            None => (record.key == wanted).then(|| (record, Shown::Page(record.about.page.id()))),
        });
        let Some((record, shown)) = found else {
            return tracing::warn!("there is no page and no setting {wanted}");
        };
        if record.about.level == Level::File {
            return open(self.model.read(cx).file());
        }
        self.show(shown, window, cx);
        // What can be set for each app has its place on the page of an app.
        if record.key.contains('*') && self.shown.above().is_none() {
            return;
        }
        self.asked = Some(wanted.to_owned());
        if record.about.level == Level::Advanced {
            self.open.insert(self.shown.clone());
        }
        window.scroll_into_view(cx, &format!("{wanted}-row"));
        let mark = self.marked.1 + 1;
        self.marked = (Some(wanted.to_owned()), mark);
        let this = cx.weak_entity();
        nd::system::after(MARKED, move |cx| {
            let _ = this.update(cx, |this, cx| {
                if this.marked.1 == mark {
                    this.marked.0 = None;
                    cx.notify();
                }
            });
        });
    }

    /// Shows a page.
    pub fn show(&mut self, shown: Shown, window: &mut Window, cx: &mut Context<Self>) {
        if shown != Shown::Finger {
            self.model.update(cx, Model::stop_adding);
        }
        self.shown = shown;
        self.part = Part::Page;
        self.left.clear();
        self.font = None;
        self.asked = None;
        self.marked.0 = None;
        self.clear(window, cx);
    }

    /// Opens the page on which a setting is chosen.
    fn choose(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(record) = record(key).filter(|record| appearance::has_page(record)) else { return };
        let left = self.searched.read(cx).text().to_string();
        self.show(Shown::Choice(&record.key), window, cx);
        self.left = left;
        self.families.update(cx, |families, cx| families.set_text("", window, cx));
        if !appearance::is_wallpaper(key) {
            // Something may have been installed since the last time. What was there is shown until this is read.
            self.reads += 1;
            let read = self.reads;
            let size = self.model.read(cx).now("appearance.cursor-size").and_then(Value::as_integer);
            let size = size.and_then(|size| size.try_into().ok()).unwrap_or(24);
            let this = cx.weak_entity();
            nd::system::spawn(async move { Installed::read(size) }, move |installed, cx| {
                let _ = this.update(cx, |this, cx| {
                    if this.reads == read {
                        this.offer(installed, cx);
                    }
                });
            });
        }
    }

    /// Takes what there is to choose from.
    pub fn offer(&mut self, installed: Installed, cx: &mut Context<Self>) {
        self.installed = Some(Rc::new(installed));
        cx.notify();
    }

    fn clear(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.searched.update(cx, |searched, cx| searched.set_text("", window, cx));
        cx.notify();
    }

    /// Lets go of the reader, which nobody would see any more.
    fn end_step(&mut self, cx: &mut Context<Self>) {
        if self.shown == Shown::Finger {
            self.model.update(cx, Model::stop_adding);
            self.shown = Shown::Page(place(Page::Fingerprint).id);
        }
    }

    fn find(&mut self, cx: &mut Context<Self>) {
        self.end_step(cx);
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
        if let Some(page) = self.shown.above() {
            let left = std::mem::take(&mut self.left);
            self.show(Shown::Page(place(page).id), window, cx);
            self.searched.update(cx, |searched, cx| searched.set_text(left, window, cx));
        } else {
            self.part = Part::List;
            cx.notify();
        }
    }

    fn is_searching(&self, cx: &App) -> bool {
        !self.searched.read(cx).text().trim().is_empty()
    }

    fn field(&self, cx: &App) -> TextField {
        let length = self.searched.read(cx).text().chars().count();
        search_field("search", &self.searched).label("Search Settings").select_on_focus(0..length)
    }

    /// Whether there is anything a page is for.
    fn has_page(&self, page: Page, cx: &App) -> bool {
        page != Page::Fingerprint || self.model.read(cx).reader().is_some()
    }

    fn list(&self, selected: Option<&'static str>, cx: &mut Context<Self>) -> impl IntoElement {
        let title = |place: &crate::Place| match page(place.id) {
            Some(page) => fingers::title(page, self.model.read(cx).reader()),
            None => place.title,
        };
        let mut nodes = Vec::new();
        for (group, pages) in PAGES {
            let has_settings = |page: &&Page| records().iter().any(|record| record.about.page == **page);
            let places: Vec<_> = pages
                .iter()
                .filter(has_settings)
                .filter(|page| self.has_page(**page, cx))
                .map(|page| place(*page))
                .collect();
            let node = |place: &crate::Place| source_node(place.id, title(place)).icon(place.icon);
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
            Shown::Choice(key) => return self.choice(key, is_narrow, cx),
            Shown::Finger => return self.finger(cx),
            Shown::App(app) => {
                let rows = |level| {
                    on(level).map(|record| self.row(record, &record.key_of(app), is_narrow, cx)).collect::<Vec<_>>()
                };
                groups.push(prefs::group(None).rows(rows(Level::Shown)));
                advanced = rows(Level::Advanced);
            }
            Shown::Page(id) => {
                if *id == place(Page::Apps).id {
                    groups.push(self.apps(cx));
                }
                if *id == place(Page::Fingerprint).id {
                    groups.extend(fingers::groups(&self.model, cx));
                }
                let displays = if *id == place(Page::Displays).id {
                    displays::groups(&self.displays, is_narrow, self.marked() == Some(DISPLAYS), cx)
                } else {
                    Vec::new()
                };
                let has_displays = !displays.is_empty();
                groups.extend(displays);
                for (title, records) in page(id).map(homes).unwrap_or_default() {
                    let is_asked = |record: &Record| self.asked.as_ref() == Some(&record.key);
                    let is_here = |record: &&Record| is_asked(record) || words::is_shown(record, self.model.read(cx));
                    let here = records.into_iter().filter(is_here);
                    let here = here.filter(|record| !has_displays || record.key != DISPLAYS);
                    let (pictures, here): (Vec<_>, Vec<_>) = here.partition(|record| record.key == appearance::STYLE);
                    let rows: Vec<_> =
                        here.into_iter().map(|record| self.row(record, &record.key, is_narrow, cx)).collect();
                    let mut group = prefs::group((!title.is_empty()).then(|| title.into())).rows(rows);
                    for record in pictures {
                        let pictures =
                            self.with(record, cx, |now, set| appearance::styles(now, is_narrow, set, &self.model, cx));
                        let trouble = trouble(&record.key, &self.model, cx);
                        let mark = (self.marked() == Some(&*record.key)).then(|| prefs::mark(cx).inset(px(-8.)));
                        let pictures = v_flex()
                            .id(format!("{}-row", record.key))
                            .relative()
                            .w_full()
                            .gap(px(8.))
                            .children(mark)
                            .child(pictures)
                            .children(trouble);
                        group = group.beside(dot(record, self.model.read(cx), cx)).above(pictures.into_any_element());
                    }
                    groups.push(group);
                }
                for (record, apps) in self.of_apps(cx) {
                    let rows = apps
                        .into_iter()
                        .map(|(app, key)| row(Said { label: app, ..Said::default() }, record, &key, &self.model, cx));
                    groups.push(prefs::group(Some(record.about.label.into())).rows(rows.collect::<Vec<_>>()));
                }
                let of_all = on(Level::Advanced).filter(|record| !record.key.contains('*'));
                advanced.extend(of_all.map(|record| self.row(record, &record.key, is_narrow, cx)));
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
    fn row(&self, record: &'static Record, key: &str, is_narrow: bool, cx: &App) -> AnyElement {
        let label = words::short(record, self.model.read(cx)).to_owned();
        let is_marked = self.marked() == Some(key);
        row(Said { label, is_narrow, is_marked, ..Said::default() }, record, key, &self.model, cx)
    }

    /// Makes something of a setting that is no row.
    fn with<T>(&self, record: &'static Record, cx: &App, make: impl FnOnce(&Now<'_>, &crate::control::Set) -> T) -> T {
        let state = self.model.read(cx);
        let now = Now {
            record,
            name: record.about.label.to_owned(),
            key: &record.key,
            value: state.value(record, &record.key),
            disabled: self.is_locked(cx),
        };
        make(&now, &set(&record.key, &self.model))
    }

    /// The step in which a finger is added.
    fn finger(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let leave = move |window: &mut Window, cx: &mut App| _ = this.update(cx, |this, cx| this.back(window, cx));
        fingers::step(self.shares.read(cx), &self.model, leave, cx)
    }

    /// The page on which a setting is chosen.
    fn choice(&self, key: &'static str, is_narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let Some(record) = record(key) else { return div().into_any_element() };
        let installed = self.installed.clone().unwrap_or_default();
        let id = format!("{:?}", self.shown);
        if appearance::is_font(key) {
            return self.font_choice(record, &installed, id, is_narrow, cx);
        }
        let groups = self.with(record, cx, |now, set| {
            if appearance::is_wallpaper(key) {
                let said = Said { label: record.about.label.to_owned(), is_chosen: true, is_narrow, ..Said::default() };
                appearance::wallpaper_page(now, row(said, record, key, &self.model, cx), is_narrow, &self.model, cx)
            } else {
                let themes = if key == "appearance.icons" { &installed.icons } else { &installed.cursors };
                let mut groups = appearance::themes_page(now, themes, set, cx);
                if let Some(trouble) = trouble(key, &self.model, cx) {
                    groups.insert(0, trouble);
                }
                groups
            }
        });
        prefs::page(id, is_narrow, groups)
    }

    /// Whether nothing can be written now.
    fn is_locked(&self, cx: &App) -> bool {
        self.model.read(cx).broken().is_some_and(|(_, is_locked)| is_locked)
    }

    /// The font that is looked at, or that is set.
    fn looked_at(&self, key: &str, cx: &App) -> Font {
        let now = || Font::read(self.model.read(cx).now(key).and_then(Value::as_str).unwrap_or_default());
        self.font.clone().unwrap_or_else(now)
    }

    fn font_choice(
        &self,
        record: &'static Record,
        installed: &Installed,
        id: String,
        is_narrow: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let font = self.looked_at(&record.key, cx);
        let is_code = record.key == "fonts.monospace";
        let wanted = self.families.read(cx).text().trim().to_lowercase();
        let is_it =
            |family: &&Family| (family.is_monospaced || !is_code) && family.name.to_lowercase().contains(&wanted);
        // The one that is set stays in the list when it is not installed, or not made for this.
        let set = Font::read(self.model.read(cx).now(&record.key).and_then(Value::as_str).unwrap_or_default());
        let set = Some(set.family()).filter(|set| {
            let is_there = |family: &Family| family.name == *set && (family.is_monospaced || !is_code);
            !set.is_empty() && set.to_lowercase().contains(&wanted) && !installed.fonts.iter().any(is_there)
        });
        let names = set.into_iter().chain(installed.fonts.iter().filter(is_it).map(|family| &*family.name));
        let nodes = names.map(|name| source_node(name.to_owned(), name.to_owned()));
        let list = source_list("families").nodes(nodes).selected(font.family().to_owned()).on_select(cx.listener(
            |this, to: &SourceSelected, _, cx| {
                let Shown::Choice(key) = this.shown else { return };
                if this.is_locked(cx) {
                    return;
                }
                let font = this.looked_at(key, cx);
                if font.family() != &*to.id {
                    this.font = Some(Font { families: to.id.to_string(), size: font.size, ..Font::default() });
                    cx.notify();
                }
            },
        ));
        let this = cx.weak_entity();
        let to: appearance::ToFont = Rc::new(move |font, cx| {
            let _ = this.update(cx, |this, cx| {
                this.font = Some(font);
                cx.notify();
            });
        });
        let mut parts = self.with(record, cx, |now, _| appearance::font_page(now, &font, &installed.fonts, &to, cx));
        let length = self.families.read(cx).text().chars().count();
        let field = search_field("search-fonts", &self.families).label("Search Fonts").select_on_focus(0..length);
        parts.push(field.into_any_element());
        parts.push(div().flex_1().min_h_0().w_full().child(list).into_any_element());
        prefs::still_page(id, is_narrow, parts)
    }

    /// Sets the font that is looked at, and goes back.
    fn take_font(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let (Shown::Choice(key), Some(font)) = (&self.shown, self.font.take()) {
            self.model.update(cx, |model, cx| model.set(key, Some(font.to_string().into()), cx));
        }
        self.back(window, cx);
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
        // It has more than its page shows, and is asked about.
        changed.retain(|(record, _)| record.key != DISPLAYS);
        if let Shown::App(app) = &self.shown {
            changed.retain(|(record, key)| *key == record.key_of(app));
        }
        changed
    }

    fn reset(&self, cx: &mut Context<Self>) -> AnyElement {
        let button = button("reset", "Reset This Page…")
            .disabled(self.is_locked(cx) || self.changed(cx).is_empty() && self.changed_displays(cx).is_empty())
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.ask_to_reset(window, cx)));
        h_flex().justify_center().child(button).into_any_element()
    }

    /// What a reset changes of the displays.
    fn changed_displays(&self, cx: &App) -> Vec<String> {
        let is_here = self.shown == Shown::Page(place(Page::Displays).id);
        if is_here { self.displays.read(cx).lines(cx) } else { Vec::new() }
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
        let displays = self.changed_displays(cx);
        let lines: Vec<_> = changed.iter().map(line).chain(displays.iter().cloned()).collect();
        let displays = (!displays.is_empty()).then(|| self.displays.clone());
        let title = format!("Reset {}?", self.shown.title(self.model.read(cx)));
        window.confirm(cx, title, Some(lines.join("\n").into()), "Reset", move |yes, cx| {
            if yes {
                model.update(cx, |model, cx| changed.iter().for_each(|(_, key)| model.set(key, None, cx)));
                if let Some(displays) = displays {
                    displays.update(cx, |displays, cx| displays.reset(cx));
                }
            }
        });
    }

    fn found(&self, text: &str, is_narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let mut found = search(text);
        found.retain(|record| self.has_page(record.about.page, cx));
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
            let rows: Vec<_> = rows.flat_map(|record| self.found_rows(record, is_narrow, cx)).collect();
            prefs::group(Some(fingers::title(page, self.model.read(cx).reader()).into()))
                .icon(place.icon)
                .rows(rows)
                .build(cx)
        });
        let groups = groups.collect();
        prefs::page(format!("found-{text}"), is_narrow, groups)
    }

    /// A setting among what was found: once for each app that something is set for where it is of apps.
    fn found_rows(&self, record: &'static Record, is_narrow: bool, cx: &Context<Self>) -> Vec<AnyElement> {
        let label = words::found(record, self.model.read(cx)).to_owned();
        if record.key == DISPLAYS && !self.model.read(cx).outputs().is_empty() {
            let open = self.opens(record, "Open Displays", Page::Displays, cx);
            return vec![prefs::row(format!("{}-row", record.key), label).control(open).build(cx)];
        }
        if !record.key.contains('*') {
            return vec![row(
                Said { label, is_found: true, is_narrow, ..Said::default() },
                record,
                &record.key,
                &self.model,
                cx,
            )];
        }
        let apps: Vec<_> = self.model.read(cx).apps().into_iter().map(ToOwned::to_owned).collect();
        if apps.is_empty() {
            let open = self.opens(record, "Open Apps", Page::Apps, cx);
            return vec![prefs::row(format!("{}-row", record.key), label).control(open).build(cx)];
        }
        let rows = apps.into_iter().map(|app| {
            let key = record.key_of(&app);
            row(
                Said { label: label.clone(), of: Some(app), is_found: true, ..Said::default() },
                record,
                &key,
                &self.model,
                cx,
            )
        });
        rows.collect()
    }

    /// A button in place of a control, that opens the page with it.
    fn opens(&self, record: &Record, name: &'static str, to: Page, cx: &Context<Self>) -> Button {
        let this = cx.weak_entity();
        button(record.key.clone(), name).on_click(move |_: &ClickEvent, window, cx| {
            let _ = this.update(cx, |this, cx| this.show(Shown::Page(place(to).id), window, cx));
        })
    }

    /// What is done with all of what is shown, at the end of the header.
    fn ends(&self, cx: &mut Context<Self>) -> Vec<Button> {
        if self.is_searching(cx) {
            return Vec::new();
        }
        if matches!(self.shown, Shown::Choice(key) if appearance::is_font(key)) {
            let select = button("select-font", "Select")
                .variant(ButtonVariant::Accent)
                .disabled(self.font.is_none() || self.is_locked(cx))
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.take_font(window, cx)));
            return vec![select];
        }
        if self.shown == Shown::Page(place(Page::Displays).id) && self.displays.read(cx).is_noted() {
            let [cancel, apply] = [self.displays.clone(), self.displays.clone()];
            return vec![
                button("cancel-displays", "Cancel")
                    .on_click(move |_: &ClickEvent, _, cx| cancel.update(cx, Displays::cancel)),
                button("apply-displays", "Apply")
                    .variant(ButtonVariant::Accent)
                    .on_click(move |_: &ClickEvent, _, cx| apply.update(cx, Displays::apply)),
            ];
        }
        Vec::new()
    }

    fn toolbar(&self, part: Option<Part>, title: SharedString, cx: &mut Context<Self>) -> Toolbar {
        let ends = self.ends(cx);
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
                let is_below = self.shown.above().is_some() && !self.is_searching(cx);
                let toolbar = if is_below { toolbar.navigation(back(cx)) } else { toolbar };
                if ends.is_empty() {
                    return toolbar;
                }
                ends.into_iter().fold(toolbar.flexible_space(), Toolbar::item)
            }
            Some(Part::List) => toolbar,
            Some(Part::Finding) => toolbar.navigation(back(cx)),
            Some(Part::Page) => {
                let find = icon_button("find", Icon::Search)
                    .tooltip("Search Settings")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.find(cx)));
                let toolbar = toolbar.navigation(back(cx)).flexible_space();
                if ends.is_empty() {
                    return toolbar.item(find);
                }
                ends.into_iter().fold(toolbar, Toolbar::item)
            }
        }
    }
}

impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(wanted) = self.wanted.take() {
            self.go_to(&wanted, window, cx);
        }
        let text = self.searched.read(cx).text().trim().to_owned();
        let is_searching = !text.is_empty();
        let is_narrow = window.viewport_size().width < TWO_PANES;
        let part = is_narrow.then_some(self.part);
        let is_list = part == Some(Part::List) && !is_searching;
        let title = match &self.shown {
            _ if is_searching => "Search Results".into(),
            _ if is_list => "Settings".into(),
            shown => shown.title(self.model.read(cx)),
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
            .on_action(cx.listener(|this, Put(key, value): &Put, _, cx| {
                this.model.update(cx, |model, cx| model.set(key, Some(value.to_string().into()), cx));
            }))
            .on_action(cx.listener(|this, UseDisplayDefault(name): &UseDisplayDefault, _, cx| {
                this.displays.update(cx, |displays, cx| displays.use_default(name, cx));
            }))
            .on_action(cx.listener(|this, Choose(key): &Choose, window, cx| this.choose(key, window, cx)))
            .on_action(cx.listener(|this, AddFinger(finger): &AddFinger, window, cx| {
                this.show(Shown::Finger, window, cx);
                this.model.update(cx, |model, cx| model.add_finger(finger, cx));
            }))
            .on_action(cx.listener(|this, _: &Find, _, cx| this.find(cx)))
            .on_action(cx.listener(|this, _: &Leave, window, cx| {
                if this.leave(window, cx) {
                    return;
                }
                if matches!(this.shown, Shown::Choice(_) | Shown::Finger) {
                    this.back(window, cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(move |this, _: &Back, window, cx| {
                if is_narrow || is_searching || this.shown.above().is_some() {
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
                shown => shown.above().map(|page| place(page).id),
            };
            window.sidebar(sidebar().min_w(SIDEBAR).child(self.list(selected, cx)))
        };
        let window = match displays::question(&self.model, cx) {
            Some(question) => window.overlay(question),
            None => window,
        };
        window.content(column.child(content))
    }
}
