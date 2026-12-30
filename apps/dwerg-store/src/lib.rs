//! Dwerg's Store. The view and its headless tests consume the same catalogue and transaction events.
mod browse;
mod built;
mod details;
#[cfg(test)]
#[path = "../tests/film/mod.rs"]
mod film;
mod instance;
mod layout;
mod review_input;
mod settings;
mod transaction;
mod words;

use async_channel::{Receiver, Sender};
use dwerg_store::{App as Entry, AppId, Catalog, Error, Event, Offer, OfferId, Question, Store};
use nd::prelude::*;
use settings::Settings;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    thread,
    time::Duration,
};
use transaction::{Change, Notice, Running};

actions!(store, [Find, Back, Preferences, NoticeAction, RefreshSources]);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Page {
    Explore,
    Installed,
    Updates,
    Category(String),
    Search,
    App(AppId),
    Settings,
}

type Failures = Vec<(String, Error)>;

pub enum News {
    Activate,
    Availability(u64, HashMap<OfferId, Error>, HashMap<OfferId, dwerg_store::Scope>),
    Removal(u64, String, Box<Offer>, Result<dwerg_store::Removal, Error>),
    File(u64, String, Result<bool, Error>),
    Created(u64, Result<(), Error>),
    Loaded(Arc<Catalog>),
    Results(u64, Vec<Arc<Entry>>, Failures),
    Transaction(Event),
    Saved(u64, Result<(), Error>),
}

struct History {
    page: Page,
    source: Option<OfferId>,
    picture: usize,
    batches: usize,
    visible_bottom: f32,
}

pub struct View {
    store: Store,
    catalog: Arc<Catalog>,
    send: Sender<News>,
    searches: Sender<(u64, String, Store)>,
    revision: u64,
    loading: bool,
    searching: bool,
    query: String,
    results: Vec<Arc<Entry>>,
    failed: Failures,
    page: Page,
    previous: Vec<History>,
    restore: Option<f32>,
    packages: bool,
    opened: Option<Arc<Entry>>,
    failure: Option<(Change, Error)>,
    batches: usize,
    source: Option<OfferId>,
    picture: usize,
    confirmation: Option<(String, Offer, String)>,
    checking_removal: bool,
    page_request: u64,
    availability_request: u64,
    checking: bool,
    refused: HashMap<OfferId, Error>,
    scopes: HashMap<OfferId, dwerg_store::Scope>,
    recorded: HashSet<OfferId>,
    focus: Option<&'static str>,
    files_focused: bool,
    settings: Settings,
    running: Option<Running>,
    notice: Option<Notice>,
    undo: Option<(String, Offer)>,
}

pub fn run() -> nd::Result<()> {
    Application::new(nd::manifest!()).run(|cx| {
        let (send, news) = async_channel::unbounded();
        let bus = match async_io::block_on(instance::begin(send.clone())) {
            Ok(Some(bus)) => bus,
            Ok(None) => std::process::exit(0),
            Err(error) => {
                tracing::error!("Could not claim the Store session: {error}");
                std::process::exit(1)
            }
        };
        cx.on_quit(move |_| drop(bus));
        let window = start(cx, Store::open(), 1040., 760., send);
        follow(window.root().clone(), news);
    })
}

fn follow(window: Entity<View>, news: Receiver<News>) {
    let next = news.clone();
    nd::system::spawn(async move { next.recv().await }, move |received, cx| {
        let Ok(message) = received else { return };
        window.update(cx, |view, cx| view.hear(message, cx));
        follow(window, news);
    });
}

pub fn open(cx: &mut App, store: Store) -> (WindowHandle<View>, Receiver<News>) {
    open_at(cx, store, 1040., 760.)
}

pub fn open_at(cx: &mut App, store: Store, width: f32, height: f32) -> (WindowHandle<View>, Receiver<News>) {
    let (send, news) = async_channel::unbounded();
    (start(cx, store, width, height, send), news)
}

fn present(cx: &mut App, view: Entity<View>, width: f32, height: f32) -> WindowHandle<View> {
    cx.set_quit_when_windows_close(true);
    let options =
        WindowOptions::main("main").title("Store").size(size(px(width), px(height))).min_size(size(px(360.), px(420.)));
    cx.open_window(options, move |window, _| {
        let root = view.clone();
        window.on_should_close(move |_, cx| {
            let view = root.read(cx);
            if matches!(view.question(), Some((_, Question::Build(_)))) {
                return false;
            }
            if view.running.is_some() {
                cx.set_quit_when_windows_close(false);
            }
            root.update(cx, |view, _| {
                view.decline();
                view.leave_page();
            });
            true
        });
        view
    })
}

fn start(cx: &mut App, store: Store, width: f32, height: f32, send: Sender<News>) -> WindowHandle<View> {
    built::bind_keys(cx);
    cx.bind_keys([
        KeyBinding::new("space", nd::actions::Confirm, Some("StoreChoice")),
        KeyBinding::new("enter", NoticeAction, Some("StoreNotice")),
        KeyBinding::new("space", NoticeAction, Some("StoreNotice")),
        KeyBinding::new("enter", RefreshSources, Some("StoreRetry")),
        KeyBinding::new("space", RefreshSources, Some("StoreRetry")),
        KeyBinding::new("ctrl-r", RefreshSources, Some("Store")),
        KeyBinding::new("ctrl-f", Find, Some("Store")),
        KeyBinding::new("ctrl-,", Preferences, Some("Store")),
        KeyBinding::new("alt-left", Back, Some("Store")),
        KeyBinding::new("escape", Back, Some("Store")),
    ]);
    let (searches, requests) = async_channel::unbounded::<(u64, String, Store)>();
    let replies = send.clone();
    thread::spawn(move || {
        while let Ok(mut request) = requests.recv_blocking() {
            thread::sleep(Duration::from_millis(140));
            while let Ok(newer) = requests.try_recv() {
                request = newer;
            }
            let (revision, query, store) = request;
            let (results, failed) = async_io::block_on(store.search(&query));
            if replies.send_blocking(News::Results(revision, results, failed)).is_err() {
                break;
            }
        }
    });
    let view = cx.new(|_| {
        let settings = Settings::new(&store);
        let mut view = View {
            store,
            catalog: Arc::default(),
            send,
            searches,
            revision: 0,
            loading: false,
            searching: false,
            query: String::new(),
            results: vec![],
            failed: vec![],
            page: Page::Explore,
            previous: vec![],
            batches: 1,
            source: None,
            picture: 0,
            confirmation: None,
            checking_removal: false,
            page_request: 0,
            availability_request: 0,
            checking: false,
            refused: HashMap::new(),
            scopes: HashMap::new(),
            recorded: HashSet::new(),
            failure: None,
            opened: None,
            packages: false,
            restore: None,
            focus: None,
            files_focused: false,
            settings,
            running: None,
            notice: None,
            undo: None,
        };
        view.load(false);
        view
    });
    let root = view.clone();
    cx.on_reopen(move |cx| {
        let active = cx.window_ids().next();
        let id = active.unwrap_or_else(|| present(cx, root.clone(), width, height).id());
        cx.activate_window(id);
    });
    present(cx, view, width, height)
}

impl View {
    fn load(&mut self, refresh: bool) {
        if self.loading || self.running.is_some() || self.checking_removal || self.settings.busy() {
            return;
        }
        self.loading = true;
        let (store, send) = (self.store.clone(), self.send.clone());
        thread::spawn(move || {
            let catalog = if refresh { async_io::block_on(store.refresh()) } else { async_io::block_on(store.load()) };
            let _ = send.send_blocking(News::Loaded(catalog));
        });
    }

    fn search(&mut self) {
        self.revision += 1;
        self.failed.clear();
        self.searching = !self.query.trim().is_empty();
        self.results = self.catalog.search(&self.query);
        if self.searching {
            let _ = self.searches.try_send((self.revision, self.query.clone(), self.store.clone()));
        }
    }

    fn check_actions(&mut self) {
        self.availability_request += 1;
        self.refused.clear();
        self.scopes.clear();
        let offers: Vec<_> = match self.page {
            Page::App(_) => self
                .current()
                .into_iter()
                .flat_map(|app| &app.offers)
                .filter(|o| o.installed.is_none() && !self.recorded.contains(&o.id))
                .map(|o| o.id.clone())
                .collect(),
            Page::Updates => dwerg_store::updates(&self.catalog).into_iter().map(|u| u.offer).collect(),
            _ => vec![],
        };
        self.checking = !offers.is_empty();
        if self.checking && !self.settings.saving {
            let (store, send, request) = (self.store.clone(), self.send.clone(), self.availability_request);
            let updates = self.page == Page::Updates;
            thread::spawn(move || {
                let mut scopes = HashMap::new();
                let mut refused = HashMap::new();
                if updates {
                    refused.extend(store.update_refusals(&offers));
                } else {
                    for id in offers {
                        match store.scope(&id) {
                            Ok(scope) => {
                                scopes.insert(id, scope);
                            }
                            Err(error) => {
                                refused.insert(id, error);
                            }
                        }
                    }
                }
                let _ = send.send_blocking(News::Availability(request, refused, scopes));
            });
        }
    }

    pub fn hear(&mut self, news: News, cx: &mut Context<Self>) {
        match news {
            News::Activate => cx.defer(App::reopen),
            News::Availability(request, refused, scopes) if request == self.availability_request => {
                self.checking = false;
                self.refused = refused;
                self.scopes = scopes;
            }
            News::Availability(..) => return,
            News::Removal(id, name, offer, result) if id == self.page_request => {
                self.removal_route(name, *offer, result)
            }
            News::File(id, file, result) if id == self.page_request => self.settings.checked(file, result),
            News::Created(id, result) if id == self.page_request => self.settings.created(result),
            News::Saved(id, result) => self.saved(id, result, cx),
            News::Removal(..) | News::File(..) | News::Created(..) => return,
            News::Loaded(catalog) => {
                self.replace_catalog(catalog);
                self.loading = false;
                self.search();
                self.check_actions();
            }
            News::Results(id, found, failed) if id == self.revision => {
                self.results = found;
                self.failed = failed;
                self.searching = false;
                if matches!(self.page, Page::App(_)) {
                    self.check_actions();
                }
            }
            News::Results(..) => return,
            News::Transaction(event) => {
                self.transaction(event);
                if self.running.is_none() {
                    self.check_actions();
                }
                if (self.reviewing() || self.running.is_none()) && cx.window_ids().next().is_none() {
                    cx.defer(App::reopen);
                }
            }
        }
        cx.notify();
    }

    fn current(&self) -> Option<&Entry> {
        let Page::App(id) = &self.page else { return None };
        self.results
            .iter()
            .find(|app| &app.id == id)
            .or_else(|| self.catalog.get(id))
            .or_else(|| self.opened.as_ref().filter(|e| &e.id == id))
            .map(AsRef::as_ref)
    }

    fn leave_page(&mut self) {
        self.page_request += 1;
        self.checking_removal = false;
        self.confirmation = None;
        self.settings.creating = false;
    }

    fn show(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.reviewing() {
            return;
        }
        if page == Page::Search
            && let Some(at) = self.previous.iter().rposition(|entry| entry.page == Page::Search)
        {
            self.previous.truncate(at + 1);
            self.back(cx);
            return;
        }
        if self.page != page {
            self.leave_page();
        }
        if page == Page::Settings && self.page != page && !self.settings.saving {
            self.settings = Settings::new(&self.store);
            self.check_file();
        }
        if matches!(page, Page::Explore | Page::Installed | Page::Updates) {
            self.previous.clear();
            self.query.clear();
            self.search();
        } else if page != self.page {
            self.previous.push(History {
                page: self.page.clone(),
                source: self.source.clone(),
                picture: self.picture,
                batches: self.batches,
                visible_bottom: 0.,
            });
            // Event handlers borrow the tree. Read its last frame once dispatch gives it back.
            let view = cx.entity();
            let id = self.page_id();
            cx.defer(move |cx| {
                let Some(window) = cx.window_ids().next() else { return };
                if let (Some(port), Some(start)) = (cx.bounds_of(window, &id), cx.bounds_of(window, "page-origin")) {
                    view.update(cx, |v, _| {
                        if let Some(entry) = v.previous.last_mut() {
                            let offset = port.origin.y - start.origin.y;
                            if offset > 0. {
                                entry.visible_bottom = offset + port.size.height;
                            }
                        }
                    });
                }
            });
        }
        if let Page::App(id) = &page {
            self.opened = self.results.iter().find(|e| &e.id == id).cloned().or_else(|| self.catalog.get(id).cloned());
        }
        if page == Page::Installed {
            self.packages = false;
        }
        self.page = page;
        self.check_actions();
        self.source = None;
        self.picture = 0;
        self.batches = 1;

        self.focus = (self.page == Page::Search).then_some("search");
        cx.notify();
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        self.leave_page();
        if let Some((id, _)) = self.question() {
            self.answer_key(id, false);
        } else if let Some(History { page, source, picture, batches, visible_bottom }) = self.previous.pop() {
            self.restore = (visible_bottom > 0.).then_some(visible_bottom - 1.);
            if self.page == Page::Search {
                self.query.clear();
                self.search();
            }
            self.page = page;
            if self.page == Page::Settings && !self.settings.saving {
                self.settings = Settings::new(&self.store);
                self.check_file();
            }
            self.check_actions();
            self.source = source;
            self.picture = picture;
            self.batches = batches;
            self.focus = (self.page == Page::Search).then_some("search");
        } else {
            self.show(Page::Explore, cx);
        }
        cx.notify();
    }

    fn page_id(&self) -> String {
        if self.reviewing() { "review".into() } else { format!("page-{:?}", self.page) }
    }

    fn refresh_button(&self, cx: &Context<Self>) -> Button {
        let busy = self.loading || self.running.is_some() || self.settings.busy();
        button("refresh", "Check again").tab_stop(!busy).disabled(busy).on_click(cx.listener(
            |this, _: &ClickEvent, _, cx| {
                this.load(true);
                cx.notify();
            },
        ))
    }

    fn empty(&self, title: &str, hint: &str, cx: &Context<Self>) -> AnyElement {
        status_page(title.to_owned())
            .icon(Icon::Globe)
            .description(hint.to_owned())
            .child(self.refresh_button(cx))
            .into_any_element()
    }

    fn body(&self, layout: layout::Layout, cx: &Context<Self>) -> AnyElement {
        if let Some(review) = self.review(cx) {
            return review;
        }
        if self.page == Page::Settings {
            return self.preferences(cx);
        }
        if self.loading && self.catalog.apps().is_empty() {
            return status_page("Loading apps…").icon(Icon::Clock).into_any_element();
        }
        if self.current().is_none()
            && self.catalog.apps().is_empty()
            && let Some((_, error)) = self.catalog.failed.first()
        {
            return if matches!(error, Error::Offline(_)) {
                self.empty("You’re offline", "Connect to the internet and try again.", cx)
            } else {
                self.empty("Couldn’t load apps", &transaction::reason(error), cx)
            };
        }
        match &self.page {
            Page::App(_) => match self.current() {
                Some(entry) => self.details(entry, layout, cx),
                None if self.searching => status_page("Checking sources…").icon(Icon::Clock).into_any_element(),
                None => self.empty("App unavailable", "Check your sources for changes.", cx),
            },
            Page::Search if self.query.trim().is_empty() => status_page("Search apps")
                .icon(Icon::Search)
                .description("Type an app name or keyword.")
                .into_any_element(),
            Page::Search if self.searching && self.results.is_empty() => {
                status_page("Searching…").icon(Icon::Search).into_any_element()
            }
            Page::Search => {
                self.filtered(&self.results.iter().map(AsRef::as_ref).collect::<Vec<_>>(), layout.narrow, cx)
            }
            Page::Installed | Page::Category(_) => self.filtered(&self.entries(), layout.narrow, cx),
            Page::Updates => self.updates(cx),
            _ => self.explore(&self.entries(), layout, cx),
        }
    }

    fn entries(&self) -> Vec<&Entry> {
        self.catalog.apps().iter().map(AsRef::as_ref).collect()
    }

    fn header(&self, narrow: bool, cx: &Context<Self>) -> Toolbar {
        if let Some((_, question)) = self.question() {
            return toolbar().title(match question {
                Question::Build(_) => "Review PKGBUILD",
                Question::Built(_) => words::current().title,
            });
        }
        let mut bar = toolbar();
        if !self.previous.is_empty() {
            bar = bar.navigation(icon_button("back", Icon::ArrowLeft).focusable().tooltip("Back").dispatch(Back));
        }
        if self.page != Page::Search && self.page != Page::Settings {
            bar = bar.navigation(icon_button("find", Icon::Search).focusable().tooltip("Search apps").dispatch(Find));
        }
        bar = match &self.page {
            Page::App(_) => bar.title("App details"),
            Page::Category(_) => bar.title("Category"),
            Page::Settings => bar.title("Store settings"),
            Page::Search => bar.hide_title().persistent_search(
                text_field("search")
                    .search()
                    .label("Search apps")
                    .placeholder("Search apps")
                    .text(self.query.clone())
                    .w(px(if narrow { 170. } else { 360. }))
                    .on_cancel(cx.listener(|this, _: &TextCancelled, _, cx| this.back(cx)))
                    .on_change(cx.listener(|this, event: &TextChanged, _, cx| {
                        this.query = event.text.to_string();
                        this.batches = 1;
                        this.search();
                        cx.notify();
                    })),
            ),
            _ => {
                let pages = ["Explore", "Installed", "Updates"];
                let choice = if narrow { select("pages", pages) } else { segmented("pages", pages) };
                bar.hide_title().centered_item(
                    choice
                        .focusable()
                        .label("Store pages")
                        .selected(match self.page {
                            Page::Installed => 1,
                            Page::Updates => 2,
                            _ => 0,
                        })
                        .on_change(cx.listener(|this, event: &SelectChanged, _, cx| {
                            this.show(
                                match event.index {
                                    1 => Page::Installed,
                                    2 => Page::Updates,
                                    _ => Page::Explore,
                                },
                                cx,
                            );
                        })),
                )
            }
        };
        if self.page != Page::Settings {
            bar = bar.flexible_space().item(
                icon_button("settings", Icon::Settings).focusable().tooltip("Store settings").dispatch(Preferences),
            );
        }
        bar
    }
}

impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = layout::Layout::new(window.viewport_size().width);
        self.show_question(window, cx);
        if let Some(id) = self.focus.take() {
            window.focus(id);
        }
        let mut column = v_flex().size_full().bg(cx.theme().surface.base);
        if !self.reviewing() {
            column = column.children(self.activity(layout.narrow, cx));
            if !self.catalog.apps().is_empty() {
                let failed = self.failed.first().or_else(|| self.catalog.failed.first());
                if let Some((name, error)) = failed {
                    let notice = if matches!(error, Error::Offline(_)) {
                        Notice::new("You’re offline", format!("Couldn’t reach {name}."))
                    } else {
                        Notice::new(
                            "Source unavailable",
                            format!("Couldn’t read {name}. {}", transaction::reason(error)),
                        )
                    };
                    let busy = self.loading || self.running.is_some() || self.settings.busy();
                    let retry = button("failed", "Try again").tab_stop(!busy).disabled(busy).dispatch(RefreshSources);
                    column = column.child(notice.strip(
                        "failed-title",
                        h_flex().key_context("StoreRetry").child(retry),
                        layout.narrow,
                        cx,
                    ));
                }
            }
        }
        self.confirm_removal(window, cx);
        let restore = self.restore.take();
        if restore.is_some() {
            window.scroll_into_view(cx, "scroll-position");
        }
        if let Some((id, question @ Question::Built(packages))) = self.question() {
            let words = words::current();
            let files = layout::page(built::scroll(words, cx), layout, built::files(packages, words, cx), restore, cx);
            column = column
                .role(nd::native::Role::Dialog, words.title)
                .focus_scope(nd::dispatch::FocusScope { trap: true, dismiss_on_escape: false })
                .on_action(cx.listener(|_, _: &nd::actions::FocusNext, w, cx| built::track_focus(w, cx)))
                .on_action(cx.listener(|_, _: &nd::actions::FocusPrevious, w, cx| built::track_focus(w, cx)))
                .child(files.when(self.files_focused, |d| {
                    d.child(div().absolute().inset_0().border_2().border_color(cx.theme().accent))
                }))
                .child(
                    self.review_buttons(id, transaction::complete(question), words.cancel, words.install, cx)
                        .w(px(layout.width))
                        .mx_auto()
                        .flex_none()
                        .pt(px(8.))
                        .pb(px(20.)),
                );
        } else {
            column = column.child(layout::page(div().id(self.page_id()), layout, self.body(layout, cx), restore, cx));
        }
        scaffold()
            .key_context("Store")
            .on_action(cx.listener(|this, _: &NoticeAction, _, cx| this.notice_action(cx)))
            .on_action(cx.listener(|this, _: &RefreshSources, _, cx| {
                this.load(true);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &Find, _, cx| this.show(Page::Search, cx)))
            .on_action(cx.listener(|this, _: &Preferences, _, cx| this.show(Page::Settings, cx)))
            .on_action(cx.listener(|this, _: &Back, _, cx| this.back(cx)))
            .toolbar(self.header(layout.narrow, cx))
            .content(column)
    }
}
