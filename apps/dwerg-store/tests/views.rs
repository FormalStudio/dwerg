#![allow(clippy::unwrap_used, clippy::panic, reason = "a missing control or event fails the test")]

use async_channel::Receiver;
use dwerg_store::{
    Catalog, Error, Event,
    fake::{self, Behaviour},
};
use dwerg_store_app::{Back, Find, News, Preferences, View, open};
use nd::{
    prelude::*,
    test::{Role, SemanticNode, TestApp},
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use nd::chrome::{
    Chrome, ChromeServices,
    services::{AlertCallback, OpenCallback, SaveCallback},
};
use nd::core::{NodeId, WindowId};
use std::{cell::RefCell, rc::Rc};

#[derive(Default)]
struct Dialog(RefCell<Option<(Alert, AlertCallback)>>);
impl ChromeServices for Dialog {
    fn set_menus(&self, _: &mut App, _: Vec<Menu>) {}
    fn show_context_menu(&self, _: &mut App, _: WindowId, _: NodeId, _: f32, _: f32, _: ContextMenu) {}
    fn alert(&self, _: &mut App, _: WindowId, alert: Alert, done: AlertCallback) {
        *self.0.borrow_mut() = Some((alert, done));
    }
    fn open_dialog(&self, cx: &mut App, _: WindowId, _: OpenDialog, done: OpenCallback) {
        done(None, cx)
    }
    fn save_dialog(&self, cx: &mut App, _: WindowId, _: SaveDialog, done: SaveCallback) {
        done(None, cx)
    }
}

struct StoreWindow<'a> {
    cx: &'a mut TestApp,
    window: WindowHandle<View>,
    news: Receiver<News>,
}

impl<'a> StoreWindow<'a> {
    fn new(cx: &'a mut TestApp, fails: bool) -> Self {
        let store = fake::store(Behaviour { step: Duration::from_millis(8), fails });
        let (window, news) = open(cx, store);
        let mut this = Self { cx, window, news };
        this.idle();
        assert!(this.text().contains("Loading apps"));
        this.wait(|n| matches!(n, News::Loaded(_)));
        this
    }

    fn idle(&mut self) {
        self.cx.run_until_idle();
    }

    fn text(&mut self) -> String {
        nd::test::text(self.cx, self.window.id())
    }

    fn node(&mut self, id: &str) -> SemanticNode {
        nd::test::by_test_id(self.cx, self.window.id(), id).unwrap_or_else(|| panic!("{id} missing in {}", self.text()))
    }

    fn click(&mut self, id: &str) {
        if matches!(id, "install" | "update-all" | "update-system") || id.starts_with("apply-") {
            self.ready();
        }
        self.node(id);
        nd::test::click(self.cx, self.window.id(), id);
        self.idle();
    }

    fn key(&mut self, control: &str, key: &'static str) {
        let target = self.node(control).id;
        assert!(self.cx.focus(self.window.id(), target));
        self.cx.dispatch_keystroke(self.window.id(), &gpui::Keystroke::parse(key).unwrap());
        self.idle();
    }

    fn emit<E: 'static>(&mut self, id: &str, event: E) {
        let node = self.node(id);
        self.cx.emit(node.id, event);
        self.idle();
    }

    fn act(&mut self, action: &dyn Action) {
        assert!(self.cx.dispatch_action(self.window.id(), action));
        self.idle();
    }

    fn hear(&mut self, news: News) {
        self.window.root().update(self.cx, |view, cx| view.hear(news, cx));
        self.idle();
    }

    fn wait(&mut self, until: impl Fn(&News) -> bool) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(8) {
            if let Ok(news) = self.news.try_recv() {
                let ready = until(&news);
                self.hear(news);
                if ready {
                    return;
                }
            } else {
                std::thread::sleep(Duration::from_millis(4));
            }
        }
        panic!("no event in {}", self.text());
    }

    fn after_delay(&mut self) {
        let id = self.cx.window_ids().next().unwrap();
        self.cx.advance_clock(0.5);
        self.cx.refresh_window(id);
        self.idle();
    }

    fn finished(&mut self) {
        self.wait(|n| matches!(n, News::Transaction(Event::Ended(_))));
    }

    fn ready(&mut self) {
        while self.text().contains("Checking availability…") {
            self.wait(|n| matches!(n, News::Availability(..)));
        }
    }

    fn remove(&mut self, confirm: bool) -> String {
        let dialog = Rc::new(Dialog::default());
        self.cx.set_global(Chrome(dialog.clone()));
        self.check_names();
        self.click("remove");
        if dialog.0.borrow().is_none() {
            self.wait(|n| matches!(n, News::Removal(..)));
        }
        let (alert, done) = dialog.0.borrow_mut().take().unwrap();
        assert!(alert.title.starts_with("Remove "));
        assert_eq!(alert.default_index(), Some(1));
        assert_eq!(alert.buttons[0].label.as_ref(), "Remove");
        done(AlertResponse::Button(usize::from(!confirm)), self.cx);
        self.idle();
        if !confirm {
            assert!(self.node("remove").focused);
        }
        alert.message.unwrap().to_string()
    }

    fn check_names(&mut self) {
        let tree = nd::test::tree(self.cx, self.window.id());
        let order = self.cx.focus_order(self.window.id());
        let reading = tree.iter().filter(|n| order.contains(&n.id)).map(|n| n.id).collect::<Vec<_>>();
        assert_eq!(order, reading, "Tab and reading order differ");
        for node in tree.iter().filter(|n| {
            matches!(
                n.role,
                Role::Button
                    | Role::Switch
                    | Role::PopUpButton
                    | Role::SegmentedControl
                    | Role::SearchBox
                    | Role::TextField
            )
        }) {
            assert!(!node.name.is_empty(), "unnamed {:?}", node.test_id);
            if node.enabled && node.test_id.is_some() {
                assert!(order.contains(&node.id), "Tab misses {:?}", node.test_id);
            }
        }
    }
}

#[nd::test]
fn explore_category_details_and_sources(cx: &mut TestApp) {
    let mut store = StoreWindow::new(cx, false);
    store.check_names();
    assert!(store.text().contains("Featured"));
    store.click("feature");
    store.node("remove");
    store.act(&Back);
    store.click("category-Graphics");
    assert!(!store.text().contains("Firefox"));
    store.click("app-org.inkscape.Inkscape");
    store.ready();
    store.check_names();
    let page = store.text();
    for phrase in ["GPL-3.0-or-later", "78.4 MB", "264.0 MB", "Releases", "1 of 3", "everyone"] {
        assert!(page.contains(phrase), "{phrase} missing in {page}");
    }
    store.click("previous");
    assert!(store.text().contains("3 of 3"));
    store.click("next");
    store.emit("source", SelectChanged { index: 1 });
    assert!(store.text().contains("Installs a Flatpak for this user."));
    assert!(!store.node("source").value.unwrap().contains("(user)"));
    store.click("install");
    store.finished();
    assert!(store.remove(false).contains("Flathub"));
    store.remove(true);
    store.finished();
    store.node("install");
}

#[nd::test]
fn search_replaces_older_answers_and_remembers_the_query(cx: &mut TestApp) {
    let mut store = StoreWindow::new(cx, false);
    store.act(&Find);
    store.check_names();
    store.emit("search", TextChanged { text: "Fire".into() });
    store.emit("search", TextChanged { text: "vector".into() });
    store.hear(News::Results(0, vec![], vec![]));
    store.click("app-org.inkscape.Inkscape");
    store.act(&Back);
    assert!(!store.text().contains("Firefox"));
    assert_eq!(store.node("search").value.as_deref(), Some("vector"));
    store.emit("search", TextChanged { text: "nonexistent".into() });
    store.wait(|n| matches!(n,News::Results(_,apps,_) if apps.is_empty()));
    if !store.text().contains("No results") {
        store.wait(|n| matches!(n, News::Results(..)));
    }
    assert!(store.text().contains("nonexistent"));
    store.click("clear");
    store.act(&Preferences);
    store.check_names();
    assert!(!store.node("formal").enabled);
    store.act(&Back);
    store.node("feature");
}

#[nd::test]
fn aur_review_precedes_approval_or_cancellation(cx: &mut TestApp) {
    let mut store = StoreWindow::new(cx, false);
    store.click("app-com.spotify.Client");
    store.emit("source", SelectChanged { index: 1 });
    for response in ["decline", "approve"] {
        store.click("install");
        store.wait(|n| matches!(n, News::Transaction(Event::Question(_, _))));
        assert!(store.text().contains("pkgname=spotify"));
        store.check_names();
        store.after_delay();
        store.click(response);
        store.finished();
    }
    store.node("remove");
}

#[nd::test]
fn direct_system_upgrade_groups_repository_packages_and_can_cancel(cx: &mut TestApp) {
    let mut store = StoreWindow::new(cx, false);
    store.emit("pages", SelectChanged { index: 1 });
    assert!(store.text().contains("Firefox"));
    store.emit("pages", SelectChanged { index: 2 });
    store.ready();
    store.check_names();
    assert!(store.text().contains("System packages"));
    assert!(nd::test::by_test_id(store.cx, store.window.id(), "apply-distro:firefox").is_none());
    assert!(nd::test::by_test_id(store.cx, store.window.id(), "update-all").is_none());
    assert!(store.text().contains("151.0-1"));
    store.click("update-system");
    store.wait(|n| matches!(n,News::Transaction(Event::Progress(p)) if p.can_cancel));
    store.check_names();
    store.click("cancel");
    store.finished();
    assert!(store.text().contains("Cancelled"));
    store.click("update-system");
    store.finished();
    assert!(store.text().contains("up to date"));
}

#[nd::test]
fn failure_offline_and_empty_catalogue_have_a_way_out(cx: &mut TestApp) {
    let mut store = StoreWindow::new(cx, true);
    store.click("app-org.inkscape.Inkscape");
    store.click("install");
    store.finished();
    assert!(store.text().contains("Reconnect to install Inkscape.") && store.text().contains("Try again"));
    store.click("notice");
    store.node("cancel");
    store.finished();
    store.click("dismiss");
    store.act(&Back);
    let mut catalog = Catalog::default();
    catalog.failed.push(("Flathub".into(), Error::Offline("No connection".into())));
    store.hear(News::Loaded(Arc::new(catalog)));
    assert!(store.text().contains("offline"));
    store.hear(News::Loaded(Arc::default()));
    assert!(store.text().contains("No apps"));
    store.click("refresh");
    store.wait(|n| matches!(n, News::Loaded(_)));
    store.node("feature");
}

mod support;

#[nd::test]
fn unavailable_source_keeps_the_other_results_and_can_retry(cx: &mut TestApp) {
    let mut store = StoreWindow::new(cx, false);
    store.act(&Find);
    store.emit("search", TextChanged { text: "ink".into() });
    let mut catalog = (*async_io::block_on(fake::store(Behaviour::default()).load())).clone();
    catalog.failed.push(("Flathub".into(), Error::Offline("No connection".into())));
    store.hear(News::Loaded(Arc::new(catalog)));
    store.node("failed");
    store.check_names();
    store.click("app-org.inkscape.Inkscape");
    store.act(&Find);
    assert_eq!(store.node("search").value.as_deref(), Some("ink"));
    store.key("failed", "space");
    store.wait(|n| matches!(n, News::Loaded(_)));
    assert!(!store.text().contains("offline"));
    store.act(&Back);
    store.node("feature");
}

#[nd::test]
fn a_missing_recipe_cannot_be_approved(cx: &mut TestApp) {
    let (mut store, engine) = recorded_window(cx, true);
    store.click("app-com.spotify.Client");
    store.emit("source", SelectChanged { index: 1 });
    let mut check = |scripts, name: &str| {
        *engine.questions.lock().unwrap() = vec![dwerg_store::Question::Build(scripts)];
        store.click("install");
        store.wait(|n| matches!(n, News::Transaction(Event::Question(_, _))));
        assert!(store.text().contains(name));
        store.after_delay();
        assert!(!store.node("approve").enabled);
        store.act(&Back);
        store.finished();
        store.node("install");
    };
    check(vec![], "Couldn’t read every build script");
    let bad_bytes = vec![0xff, 0x80];
    for file in ["PKGBUILD", "hook.install", "cover.png"] {
        let mut recipe =
            dwerg_store::BuildScript { not_text: vec![], package: "spotify".into(), files: vec![], unreadable: vec![] };
        if file != "PKGBUILD" {
            recipe.files.push(("PKGBUILD".into(), "pkgname=spotify".into()));
        }
        match String::from_utf8(bad_bytes.clone()) {
            Ok(text) => recipe.files.push((file.into(), text)),
            Err(_) => recipe.unreadable.push(file.into()),
        }
        check(vec![recipe], file);
    }
}

#[test]
fn destination_and_undo() {
    // A separate process gives Store::save an isolated settings directory while the other tests run.
    if std::env::var_os("STORE_TEST_SETTINGS").is_none() {
        let config = tempfile::tempdir().unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "destination_and_undo", "--nocapture"])
            .env("STORE_TEST_SETTINGS", config.path())
            .env("XDG_CONFIG_HOME", config.path())
            .status()
            .unwrap();
        assert!(result.success());
        let file = std::fs::read_to_string(config.path().join("dwerg/settings.toml")).unwrap();
        assert!(file.contains("hosts/laptop/apps.star") && file.contains("user") && file.contains("direct"), "{file}");
        return;
    }
    assert_eq!(std::env::var_os("STORE_TEST_SETTINGS"), std::env::var_os("XDG_CONFIG_HOME"));
    let mut cx = TestApp::new();
    let catalog = async_io::block_on(fake::store(Behaviour::default()).load());
    let (backend, spec) = support::recorded(catalog);
    let (window, news) = open(&mut cx, backend.clone());
    let mut store = StoreWindow { cx: &mut cx, window, news };
    store.wait(|n| matches!(n, News::Loaded(_)));
    store.click("app-com.spotify.Client");
    store.emit("source", SelectChanged { index: 1 });
    store.ready();
    assert!(store.text().contains("FormalSpec commits") && store.text().contains("machine list laptop in apps.star"));
    store.click("install");
    store.wait(|n| matches!(n, News::Transaction(Event::Question(_, _))));
    store.after_delay();
    store.click("approve");
    store.finished();
    assert_eq!(spec.calls.lock().unwrap().pop().as_deref(), Some("install spotify"));
    store.click("dismiss");
    store.act(&Back);
    store.click("app-net.supertuxkart.SuperTuxKart");
    store.ready();
    assert!(
        store.text().contains("This source isn’t supported.") && store.text().contains("Your spec stays unchanged.")
    );
    assert!(!store.node("install").enabled);
    assert!(spec.calls.lock().unwrap().is_empty());
    store.act(&Back);
    store.click("app-org.mozilla.firefox");
    store.click("remove");
    store.wait(|n| matches!(n, News::Removal(..)));
    assert!(store.text().contains("hosts/laptop/desktop.star"));
    assert!(store.text().contains("Your spec stays unchanged."));
    store.click("notice");
    store.act(&Back);
    store.click("feature");
    assert!(store.remove(true).contains("commits"));
    store.finished();
    assert_eq!(spec.calls.lock().unwrap().pop().as_deref(), Some("remove org.gnome.Boxes"));
    store.act(&Back);
    store.act(&Preferences);
    store.check_names();
    store.emit("scope", SelectChanged { index: 2 });
    store.emit("file", TextChanged { text: "../apps.star".into() });
    assert!(!store.node("save").enabled);
    store.emit("file", TextChanged { text: "apps.txt".into() });
    assert!(!store.node("save").enabled);
    store.emit("file", TextChanged { text: "hosts/laptop/apps.star".into() });
    store.wait(|n| matches!(n,News::File(_,file,_) if file=="hosts/laptop/apps.star"));
    assert!(!store.node("save").enabled);
    store.click("create");
    store.wait(|n| matches!(n, News::Created(_, Ok(()))));
    assert_eq!(*spec.created.lock().unwrap(), ["hosts/laptop/apps.star"]);
    assert!(store.node("save").enabled);
    store.click("save");
    store.wait(|n| matches!(n, News::Saved(_, Ok(()))));
    assert_eq!(backend.preferences().spec_list, dwerg_store::StoreList::User);
    *spec.entry.lock().unwrap() = Some(dwerg_store::SpecEntry {
        file: backend.preferences().spec_file.unwrap(),
        list: dwerg_store::StoreList::User,
        key: "laptop/ana".into(),
    });
    store.click("app-org.inkscape.Inkscape");
    store.ready();
    let page = store.text();
    assert!(page.contains("user list laptop/ana in hosts/laptop/apps.star"), "{page}");
    store.click("install");
    store.finished();
    assert!(store.text().contains("Undo commits"));
    store.check_names();
    store.key("notice", "enter");
    store.finished();
    assert_eq!(*spec.calls.lock().unwrap(), ["install inkscape", "undo inkscape"]);
    store.act(&Find);
    store.emit("search", TextChanged { text: "lens".into() });
    store.wait(|n| matches!(n, News::Results(..)));
    store.node("app-org.example.Lens");
    store.act(&Preferences);
    store.emit("formal", Toggled { checked: false });
    store.click("save");
    store.wait(|n| matches!(n, News::Saved(_, Ok(()))));
    assert_eq!(backend.engine(), dwerg_store::EngineKind::Direct);
    store.wait(|n| matches!(n, News::Results(..)));
    assert!(store.text().contains("No results"));
    assert_eq!(*spec.calls.lock().unwrap(), ["install inkscape", "undo inkscape", "search lens"]);
}

#[nd::test]
fn one_change_survives_navigation_and_window_close(cx: &mut TestApp) {
    let mut store = StoreWindow::new(cx, false);
    store.click("app-org.inkscape.Inkscape");
    store.click("install");
    store.act(&Back);
    store.click("app-com.spotify.Client");
    assert!(!store.node("install").enabled);
    store.emit("install", ClickEvent);
    store.check_names();
    assert!(store.text().contains("Preparing  ·  Inkscape"));
    let first = store.window.id();
    assert!(store.cx.request_close(first));
    assert!(store.cx.window_ids().next().is_none());
    store.hear(News::Activate);
    let active = store.cx.window_ids().next().unwrap();
    assert_ne!(first, active);
    assert!(nd::test::text(store.cx, active).contains("Inkscape"));
    assert!(store.cx.request_close(active));
    store.finished();
    let latest = store.cx.window_ids().next().unwrap();
    assert!(nd::test::text(store.cx, latest).contains("Installed Inkscape."));
}

#[nd::test]
fn motion_only_animates_indeterminate_progress_when_allowed(cx: &mut TestApp) {
    let mut store = StoreWindow::new(cx, false);
    store.click("app-org.inkscape.Inkscape");
    store.click("install");
    for reduce in [false, true] {
        store.cx.set_reduce_motion(reduce);
        for done in [None, Some(0.5)] {
            store.hear(News::Transaction(Event::Progress(dwerg_store::Progress {
                phase: dwerg_store::Phase::Downloading,
                offer: None,
                done,
                item: None,
                can_cancel: true,
            })));
            assert_eq!(
                nd::test::by_test_id(store.cx, store.window.id(), "progress").is_some(),
                !reduce || done.is_some()
            );
            assert!(store.text().contains("Downloading"));
        }
    }
    store.finished();
}

#[nd::test]
fn packages_are_separate_and_updates_are_batched(cx: &mut TestApp) {
    let mut machine = support::packages(30);
    machine[0].id.source = dwerg_store::SourceId::Flatpak("flathub".into());
    machine[0].id.reference = "app/libexample00/x86_64/stable".into();
    let first = machine[0].id.clone();
    let (backend, spec) = support::recorded(Arc::new(Catalog::new(vec![], vec![], &machine)));
    let (window, news) = open(cx, backend);
    let mut store = StoreWindow { cx, window, news };
    store.wait(|n| matches!(n, News::Loaded(_)));
    store.emit("pages", SelectChanged { index: 1 });
    assert!(!store.text().contains("libexample"));
    store.emit("installed-filter", SelectChanged { index: 1 });
    assert!(store.text().contains("libexample00"));
    store.emit("pages", SelectChanged { index: 2 });
    store.check_names();
    assert!(!store.text().contains("libexample29"));
    store.click("more");
    assert!(store.text().contains("libexample29"));
    assert!(store.text().contains("FormalSpec commits updates"));
    store.click(&format!("apply-{first}"));
    store.finished();
    assert_eq!(*spec.calls.lock().unwrap(), ["update libexample00"]);
    assert!(!store.text().contains("libexample00"));
    assert!(store.text().contains("libexample01"));
}

#[nd::test]
fn refused_source_disables_install_and_keeps_alternatives(cx: &mut TestApp) {
    let catalog = async_io::block_on(fake::store(Behaviour::default()).load());
    let (backend, spec) = support::recorded(catalog);
    let (window, news) = open(cx, backend);
    let mut store = StoreWindow { cx, window, news };
    store.wait(|n| matches!(n, News::Loaded(_)));
    store.click("app-org.inkscape.Inkscape");
    store.emit("source", SelectChanged { index: 1 });
    assert!(!store.node("install").enabled);
    store.ready();
    assert!(!store.node("install").enabled);
    assert!(store.text().contains("Only this user has the Testing remote."));
    assert!(store.text().contains("Your spec stays unchanged."));
    assert!(!store.text().contains("/x86_64/"));
    store.check_names();
    store.emit("install", ClickEvent);
    assert!(nd::test::by_test_id(store.cx, store.window.id(), "cancel").is_none());
    assert!(spec.calls.lock().unwrap().is_empty());
    store.emit("source", SelectChanged { index: 0 });
    assert!(store.node("install").enabled);
    assert!(!store.text().contains("Testing remote."));
}

#[nd::test]
fn partial_update_reports_both_outcomes_and_retries_only_the_rest(cx: &mut TestApp) {
    let mut machine = support::packages(3);
    machine[0].name = "Boxes".into();
    machine[0].id.source = dwerg_store::SourceId::Flatpak("flathub".into());
    machine[0].id.reference = "app/org.gnome.Boxes/x86_64/stable".into();
    machine[0].installed.reach = dwerg_store::Reach::User;
    let (backend, spec) = support::recorded(Arc::new(Catalog::new(vec![], vec![], &machine)));
    *spec.interrupt_update.lock().unwrap() = Some(Error::Offline("lost connection".into()));
    let (window, news) = open(cx, backend);
    let mut store = StoreWindow { cx, window, news };
    store.wait(|n| matches!(n, News::Loaded(_)));
    store.emit("pages", SelectChanged { index: 2 });
    store.click("update-all");
    store.wait(|n| matches!(n, News::Transaction(Event::Ended(Err(Error::Partly { .. })))));
    store.ready();
    let text = store.text();
    assert!(text.contains("Updated Boxes."), "{text}");
    assert!(text.contains("Couldn’t update libexample01 and libexample02."), "{text}");
    assert!(text.contains("Try again") && !text.contains("/x86_64/"));
    store.check_names();
    store.key("notice", "enter");
    store.finished();
    assert!(store.text().contains("Everything is up to date"));
    assert_eq!(*spec.calls.lock().unwrap(), ["update org.gnome.Boxes", "update libexample01", "update libexample02"]);
}

#[nd::test]
fn incomplete_install_keeps_the_build_log_and_stale_recovery(cx: &mut TestApp) {
    let mut store = StoreWindow::new(cx, false);
    store.click("app-org.inkscape.Inkscape");
    let partial = |cause| {
        News::Transaction(Event::Ended(Err(Error::Partly { done: vec!["libexample".into()], error: Box::new(cause) })))
    };
    store.click("install");
    store.hear(partial(Error::Build { package: "inkscape".into(), log: "build.log".into() }));
    store.node("open-log");
    assert!(store.text().contains("Already changed libexample. Couldn’t finish installing Inkscape."));
    store.click("notice");
    store.hear(partial(Error::Stale));
    assert!(store.text().contains("Refresh"));
    store.click("notice");
    assert!(store.text().contains("Checking for updates"));
}

#[nd::test]
fn updates_check_ownership_once_and_exclude_unmanaged_apps(cx: &mut TestApp) {
    let mut machine = support::packages(4);
    machine[0].id.source = dwerg_store::SourceId::Flatpak("flathub".into());
    machine[0].id.reference = "app/libexample00/x86_64/stable".into();
    machine[0].installed.reach = dwerg_store::Reach::User;
    machine[1].id.source = dwerg_store::SourceId::Aur;
    let blocked = format!("apply-{}", machine[0].id);
    let allowed = format!("apply-{}", machine[1].id);
    let (backend, spec) = support::recorded(Arc::new(Catalog::new(vec![], vec![], &machine)));
    *spec.outside_spec.lock().unwrap() = Some("libexample00".into());
    assert!(backend.refusal(&machine[0].id).is_none());
    let (window, news) = open(cx, backend);
    let mut store = StoreWindow { cx, window, news };
    store.wait(|n| matches!(n, News::Loaded(_)));
    store.emit("pages", SelectChanged { index: 2 });
    store.ready();
    store.check_names();
    assert_eq!(*spec.update_checks.lock().unwrap(), [machine.iter().map(|m| m.id.clone()).collect::<Vec<_>>()]);
    assert!(nd::test::by_test_id(store.cx, store.window.id(), &blocked).is_none());
    assert!(store.node(&allowed).enabled);
    assert!(store.text().contains("libexample00 was installed outside of the spec, and FormalSpec leaves it alone."));
    assert!(store.text().contains("Update others"));
    store.click("update-all");
    store.finished();
    store.ready();
    assert!(nd::test::by_test_id(store.cx, store.window.id(), "update-all").is_none());
    assert_eq!(*spec.calls.lock().unwrap(), ["update libexample01", "update libexample02", "update libexample03"]);
}

#[nd::test]
fn one_system_action_covers_every_batch_without_updating_apps(cx: &mut TestApp) {
    let mut machine = support::packages(30);
    machine[0].id.source = dwerg_store::SourceId::Aur;
    machine[1].id.source = dwerg_store::SourceId::Flatpak("flathub".into());
    machine[1].id.reference = "app/libexample01/x86_64/stable".into();
    let (backend, spec) = support::recorded(Arc::new(Catalog::new(vec![], vec![], &machine)));
    let (window, news) = open(cx, backend);
    let mut store = StoreWindow { cx, window, news };
    store.wait(|n| matches!(n, News::Loaded(_)));
    store.emit("pages", SelectChanged { index: 2 });
    store.ready();
    store.check_names();
    for app in &machine[..2] {
        assert!(store.node(&format!("apply-{}", app.id)).enabled);
    }
    let text = store.text();
    assert!(text.find("Update system").unwrap() < text.find("libexample02").unwrap());
    assert!(!text.contains("libexample29"));
    assert!(nd::test::by_test_id(store.cx, store.window.id(), "apply-distro:libexample02").is_none());
    store.click("update-system");
    store.finished();
    store.ready();
    let expected: Vec<_> = (2..30).map(|i| format!("update libexample{i:02}")).collect();
    assert_eq!(*spec.calls.lock().unwrap(), expected);
    assert!(!store.text().contains("System packages"));
    assert!(store.text().contains("libexample00") && store.text().contains("libexample01"));
}

#[nd::test]
fn stale_lists_refresh_instead_of_retrying_the_install(cx: &mut TestApp) {
    let catalog = async_io::block_on(fake::store(Behaviour::default()).load());
    let (backend, spec) = support::recorded(catalog);
    *spec.install_error.lock().unwrap() = Some(Error::Stale);
    let (window, news) = open(cx, backend);
    let mut store = StoreWindow { cx, window, news };
    store.wait(|n| matches!(n, News::Loaded(_)));
    store.click("app-org.inkscape.Inkscape");
    store.click("install");
    store.finished();
    assert!(store.text().contains("The package lists are out of date.") && store.text().contains("Refresh"));
    assert!(!store.text().contains("offline"));
    store.key("notice", "enter");
    store.wait(|n| matches!(n, News::Loaded(_)));
    store.ready();
    assert_eq!(*spec.calls.lock().unwrap(), ["refresh"]);
    assert!(store.node("update-system").enabled);
}

#[nd::test]
fn offline_spec_refuses_installs_and_commits_removals_locally(cx: &mut TestApp) {
    let catalog = async_io::block_on(fake::store(Behaviour::default()).load());
    let (backend, spec) = support::recorded(catalog);
    *spec.install_error.lock().unwrap() = Some(Error::Offline("No network".into()));
    let (window, news) = open(cx, backend);
    let mut store = StoreWindow { cx, window, news };
    store.wait(|n| matches!(n, News::Loaded(_)));
    store.click("app-org.inkscape.Inkscape");
    store.click("install");
    store.finished();
    assert!(store.text().contains("Reconnect to install Inkscape. Your spec stays unchanged."));
    assert!(store.text().contains("Try again") && !store.text().contains("Refresh"));
    assert!(spec.calls.lock().unwrap().is_empty());
    store.act(&Back);
    store.click("feature");
    store.remove(true);
    store.finished();
    let message = store.text();
    assert!(
        message.contains("Removed Boxes") && message.contains("saved the change locally but couldn’t push the commit."),
        "{message}"
    );
    assert!(!message.contains("Try again") && !message.contains("Your spec stays unchanged."));
    *spec.install_error.lock().unwrap() = None;
    store.act(&Back);
    store.click("app-org.inkscape.Inkscape");
    store.click("install");
    store.finished();
    assert!(store.text().contains("Installed Inkscape"));
    assert_eq!(*spec.calls.lock().unwrap(), ["remove org.gnome.Boxes", "install inkscape"]);
}

#[nd::test]
fn remote_entry_survives_failed_install(cx: &mut TestApp) {
    let mut store = StoreWindow::new(cx, true);
    let catalog = async_io::block_on(fake::store(Behaviour::default()).load());
    let mut app = (**catalog.get(&dwerg_store::AppId("org.inkscape.Inkscape".into())).unwrap()).clone();
    app.name = "Remote Lens".into();
    app.id = dwerg_store::AppId("org.example.Remote".into());
    store.act(&Find);
    store.emit("search", TextChanged { text: "Remote Lens".into() });
    store.hear(News::Results(2, vec![Arc::new(app)], vec![]));
    store.click("app-org.example.Remote");
    store.click("install");
    store.finished();
    store.node("install");
    store.node("dismiss");
    store.hear(News::Results(3, vec![], vec![]));
    assert!(store.text().contains("Remote Lens"));
    store.node("install");
}

#[nd::test]
fn failures_offer_the_matching_recovery(cx: &mut TestApp) {
    let mut store = StoreWindow::new(cx, false);
    store.click("app-org.inkscape.Inkscape");
    store.click("install");
    store.hear(News::Transaction(Event::Ended(Err(Error::Build {
        package: "inkscape".into(),
        log: "build.log".into(),
    }))));
    store.node("open-log");
    store.click("notice");
    store.hear(News::Transaction(Event::Ended(Err(Error::Stale))));
    assert!(store.text().contains("Refresh"));
    store.click("notice");
    assert!(store.text().contains("Checking for updates"));
}

#[nd::test]
fn rejected_cancellation_keeps_the_current_step(cx: &mut TestApp) {
    let mut store = StoreWindow::new(cx, false);
    store.click("app-org.inkscape.Inkscape");
    store.click("install");
    store.wait(|n|matches!(n,News::Transaction(Event::Progress(p)) if p.phase==dwerg_store::Phase::Installing && !p.can_cancel));
    // The worker has crossed the cancellable boundary since the frame that offered Cancel.
    store.hear(News::Transaction(Event::Progress(dwerg_store::Progress {
        phase: dwerg_store::Phase::Downloading,
        offer: None,
        done: Some(1.),
        item: None,
        can_cancel: true,
    })));
    store.click("cancel");
    assert!(!store.text().contains("Cancelling"));
    store.finished();
    assert!(store.text().contains("Installed Inkscape"));
}

#[nd::test]
fn a_hidden_build_reopens_for_approval(cx: &mut TestApp) {
    let mut store = StoreWindow::new(cx, false);
    store.click("app-com.spotify.Client");
    store.emit("source", SelectChanged { index: 1 });
    store.click("install");
    assert!(store.cx.request_close(store.window.id()));
    store.wait(|n| matches!(n, News::Transaction(Event::Question(_, _))));
    let id = store.cx.window_ids().next().unwrap();
    assert!(nd::test::text(store.cx, id).contains("pkgname=spotify"));
    assert!(!store.cx.request_close(id));
    store.after_delay();
    nd::test::click(store.cx, id, "approve");
    store.finished();
    assert!(nd::test::text(store.cx, id).contains("Installed Spotify"));
}

#[test]
fn create_a_missing_custom_list_only_on_request() {
    let cx = &mut TestApp::new();
    use dwerg_store::{Environment, Store, StoreEngine, StoreList};
    use std::{fs, os::unix::fs::PermissionsExt};
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let mut env = Environment::of_process();
    env.root = dir.into();
    env.home = dir.into();
    env.cache = dir.join("cache");
    env.data = dir.join("data");
    env.runtime = Some(dir.into());
    env.path = dir.as_os_str().into();
    env.spec = Some(dir.join("spec.star"));
    fs::write(dir.join("spec.star"), "").unwrap();
    let fspec = dir.join("fspec");
    fs::write(
        &fspec,
        r#"#!/bin/sh
set -eu
[ "$1" = --spec ] && [ "$2" = "$HOME/spec.star" ] || exit 1
if [ "$4 $5" = "install --help" ]; then echo --approve-built; exit 0; fi
if [ "$4" = where ]; then
    printf '%s\n' '{"file":"desktop.star","list":"laptop","for":"machine","exists":false}'
    exit 0
fi
[ "$3" = app ] && [ "$4" = init ] && [ "$5" = --file ] && [ "$6" = desktop.star ] || exit 1
printf 'APPS = {}\n' > "$HOME/desktop.star"
"#,
    )
    .unwrap();
    fs::set_permissions(&fspec, fs::Permissions::from_mode(0o700)).unwrap();
    let store = Store::of(
        env,
        dwerg_store::Preferences {
            engine: StoreEngine::FormalSpec,
            spec_list: StoreList::Machine,
            ..Default::default()
        },
    );
    let (window, news) = open(cx, store);
    let mut app = StoreWindow { cx, window, news };
    app.wait(|n| matches!(n, News::Loaded(_)));
    app.act(&Preferences);
    app.emit("file", TextChanged { text: "desktop.star".into() });
    app.wait(|n| matches!(n,News::File(_,file,_) if file=="desktop.star"));
    assert!(!dir.join("desktop.star").exists());
    assert!(!app.node("save").enabled);
    app.check_names();
    app.click("create");
    app.wait(|n| matches!(n, News::Created(..)));
    assert!(app.node("save").enabled, "{}", app.text());
    assert!(dir.join("desktop.star").is_file());
}

fn recorded_window(cx: &mut TestApp, configured: bool) -> (StoreWindow<'_>, Arc<support::Recorded>) {
    let catalog = async_io::block_on(fake::store(Behaviour::default()).load());
    let (backend, engine) = support::with_spec(catalog, configured);
    let (window, news) = open(cx, backend);
    let mut store = StoreWindow { cx, window, news };
    store.wait(|n| matches!(n, News::Loaded(_)));
    (store, engine)
}

#[nd::test]
fn direct_system_remote_installs_for_the_scope_the_engine_reports(cx: &mut TestApp) {
    let (mut store, _) = recorded_window(cx, false);
    store.click("app-org.inkscape.Inkscape");
    store.emit("source", SelectChanged { index: 1 });
    store.ready();
    assert!(store.text().contains("Installs a Flatpak for everyone on this machine."));
    let source = store.node("source");
    let value = source.value.as_deref().unwrap();
    assert_eq!(value.matches("(system)").count(), 1, "{value}");
    store.click("install");
    store.finished();
    assert!(store.text().contains("installed on this machine."));
    assert!(store.remove(false).contains("everyone on this machine"));
}

#[nd::test]
fn user_list_and_machine_flatpak_are_separate_and_the_installed_copy_wins(cx: &mut TestApp) {
    let (mut store, engine) = recorded_window(cx, true);
    *engine.entry.lock().unwrap() = Some(dwerg_store::SpecEntry {
        file: "desktop.star".into(),
        list: dwerg_store::StoreList::User,
        key: "laptop/ana".into(),
    });
    store.click("app-com.spotify.Client");
    store.emit("source", SelectChanged { index: 0 });
    store.ready();
    let page = store.text();
    assert!(page.contains("Installs a Flatpak for everyone on this machine."), "{page}");
    assert!(page.contains("user list laptop/ana in desktop.star"), "{page}");
    store.click("install");
    store.finished();
    assert!(store.node("remove").enabled);
    assert!(store.text().contains("installed on this machine."));
    assert!(nd::test::by_test_id(store.cx, store.window.id(), "install").is_none());
}

#[nd::test]
fn denied_batch_does_not_blame_the_first_app(cx: &mut TestApp) {
    let mut machine = support::packages(2);
    machine[0].name = "Boxes".into();
    machine[0].id.source = dwerg_store::SourceId::Flatpak("flathub".into());
    machine[0].id.reference = "app/org.gnome.Boxes/x86_64/stable".into();
    let single = format!("apply-{}", machine[0].id);
    let (backend, engine) = support::with_spec(Arc::new(Catalog::new(vec![], vec![], &machine)), false);
    *engine.update_error.lock().unwrap() = Some(Error::Denied);
    let (window, news) = open(cx, backend);
    let mut store = StoreWindow { cx, window, news };
    store.wait(|n| matches!(n, News::Loaded(_)));
    store.emit("pages", SelectChanged { index: 2 });
    for (control, title) in
        [("update-all", "Couldn’t update system packages."), (&*single, "Couldn’t install updates.")]
    {
        store.click(control);
        store.finished();
        let text = store.text();
        assert!(text.contains(title) && text.contains("Try again"), "{text}");
        assert!(!text.contains("Couldn’t update Boxes."));
    }
}

#[nd::test]
fn recorded_install_keeps_the_chosen_source_until_applied(cx: &mut TestApp) {
    let (mut store, engine) = recorded_window(cx, true);
    *engine.outcome.lock().unwrap() = dwerg_store::Outcome::Recorded;
    store.click("app-com.spotify.Client");
    store.emit("source", SelectChanged { index: 1 });
    let choice = store.node("source").value.unwrap();
    store.click("install");
    store.wait(|n| matches!(n, News::Transaction(Event::Question(_, _))));
    store.after_delay();
    store.click("approve");
    store.act(&Preferences);
    store.finished();
    store.act(&Back);
    assert_eq!(store.node("source").value.unwrap(), choice);
    assert!(store.text().contains("Added Spotify to the spec."));
    store.click("dismiss");
    store.click("refresh");
    store.wait(|n| matches!(n, News::Loaded(_)));
    assert_eq!(store.node("source").value.unwrap(), choice);
    assert!(store.text().contains("Saved in the spec. Waiting for installation."));
    assert!(nd::test::by_test_id(store.cx, store.window.id(), "install").is_none());
    store.emit("source", SelectChanged { index: 0 });
    store.ready();
    assert!(store.node("install").enabled);
    store.emit("source", SelectChanged { index: 1 });
    assert!(nd::test::by_test_id(store.cx, store.window.id(), "install").is_none());
}

#[nd::test]
fn refresh_finds_the_recorded_flatpak_after_an_administrator_applies_it(cx: &mut TestApp) {
    let catalog = async_io::block_on(fake::store(Behaviour::default()).load());
    let (backend, engine) = support::recorded(catalog);
    let (window, news) = open(cx, backend.clone());
    let mut store = StoreWindow { cx, window, news };
    store.wait(|n| matches!(n, News::Loaded(_)));
    let catalog = backend.catalog();
    let offer = &catalog.get(&dwerg_store::AppId("com.spotify.Client".into())).unwrap().offers[0];
    *engine.outcome.lock().unwrap() = dwerg_store::Outcome::Recorded;
    store.click("app-com.spotify.Client");
    store.emit("source", SelectChanged { index: 0 });
    store.click("install");
    store.finished();
    assert!(store.text().contains("Waiting for installation."));
    assert!(nd::test::by_test_id(store.cx, store.window.id(), "install").is_none());
    *engine.outcome.lock().unwrap() = dwerg_store::Outcome::Applied;
    async_io::block_on(backend.install(offer).finish()).unwrap();
    store.click("refresh");
    store.wait(|n| matches!(n, News::Loaded(_)));
    assert!(store.node("remove").enabled);
    assert!(store.text().contains("installed on this machine."));
    assert!(!store.text().contains("Waiting for installation."));
    assert!(!store.text().contains("An administrator needs to apply the change."));
}

#[nd::test]
fn spec_outcomes_distinguish_waiting_for_apply_and_waiting_for_push(cx: &mut TestApp) {
    let (mut store, engine) = recorded_window(cx, true);
    store.click("app-org.inkscape.Inkscape");
    *engine.outcome.lock().unwrap() = dwerg_store::Outcome::Recorded;
    store.click("install");
    store.finished();
    assert!(store.text().contains("Added Inkscape to the spec."));
    assert!(store.text().contains("An administrator needs to apply the change."));
    assert!(!store.text().contains("Installed Inkscape."));
    store.click("notice");
    store.finished();
    assert!(store.text().contains("Undid the change to Inkscape."));
    *engine.outcome.lock().unwrap() = dwerg_store::Outcome::NotPushed;
    store.click("install");
    store.finished();
    assert!(store.text().contains("Installed Inkscape."));
    assert!(store.text().contains("couldn’t push the commit."));
    assert!(!store.text().contains("administrator"));
    store.node("remove");
}

#[nd::test]
fn timeout_refreshes_the_catalog_without_repeating_the_change(cx: &mut TestApp) {
    let (mut store, engine) = recorded_window(cx, true);
    *engine.install_error.lock().unwrap() = Some(Error::TimedOut("fspec".into()));
    store.click("app-org.inkscape.Inkscape");
    store.click("install");
    store.finished();
    assert!(store.text().contains("Check the change to Inkscape."));
    assert!(store.text().contains("The change may still be running."));
    assert!(store.text().contains("Refresh"));
    *engine.install_error.lock().unwrap() = None;
    store.click("notice");
    store.wait(|n| matches!(n, News::Loaded(_)));
    assert_eq!(engine.calls.lock().unwrap().as_slice(), ["refresh"]);
}

#[nd::test]
fn a_change_that_nobody_confirmed_is_looked_up_and_never_sent_again(cx: &mut TestApp) {
    let (mut store, engine) = recorded_window(cx, true);
    let unknown = Error::Unknown("fspec did not say that it began".into());
    *engine.install_error.lock().unwrap() = Some(unknown.clone());
    store.click("app-org.inkscape.Inkscape");
    store.click("install");
    store.finished();
    let text = store.text();
    assert!(text.contains("Check the change to Inkscape.") && text.contains("may still be running"), "{text}");
    assert!(text.contains("Refresh") && !text.contains("Try again"), "{text}");
    *engine.install_error.lock().unwrap() = None;
    store.click("notice");
    store.wait(|n| matches!(n, News::Loaded(_)));
    assert_eq!(engine.calls.lock().unwrap().as_slice(), ["refresh"]);
    store.ready();

    *engine.install_error.lock().unwrap() = Some(unknown.clone());
    store.click("install");
    let half = Error::Partly { done: vec!["libexample".into()], error: Box::new(unknown) };
    store.hear(News::Transaction(Event::Ended(Err(half))));
    let text = store.text();
    assert!(text.contains("Refresh") && !text.contains("Try again"), "{text}");
}

fn spec_window<'a>(cx: &'a mut TestApp, root: &tempfile::TempDir, script: &str) -> StoreWindow<'a> {
    use std::{fs, os::unix::fs::PermissionsExt};
    let mut env = dwerg_store::Environment::of_process();
    env.root = root.path().into();
    env.home = root.path().into();
    env.path = root.path().as_os_str().into();
    env.runtime = Some(root.path().into());
    env.cache = root.path().join("cache");
    env.data = root.path().join("data");
    env.spec = Some(root.path().join("spec.star"));
    let fspec = root.path().join("fspec");
    fs::write(&fspec, script).unwrap();
    fs::set_permissions(&fspec, fs::Permissions::from_mode(0o700)).unwrap();
    let (window, news) = open(cx, dwerg_store::Store::of(env, Default::default()));
    let mut store = StoreWindow { cx, window, news };
    store.wait(|n| matches!(n, News::Loaded(_)));
    store.hear(News::Loaded(async_io::block_on(fake::store(Behaviour::default()).load())));
    store
}

#[test]
fn offline_install_with_a_local_commit_reports_the_saved_change_once() {
    let mut cx = TestApp::new();
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("spec.star"), "").unwrap();
    let script = r#"#!/bin/sh
if [ "$1" = activity ]; then echo "${0%/*}"; exit; fi
if [ "$5" = --help ]; then echo --approve-built; exit; fi
case "$4" in
    where) echo '{"file":"apps.star","for":"machine","list":"laptop","exists":true}' ;;
    install) echo '{"op":"install"}' ;;
    result) echo '{"v":1,"op":{"state":"failed","error":"Network is unreachable",
        "outcome":{"state":"failed","commit":"abc123","pushed":false}}}' ;;
    *) exit 1 ;;
esac
"#;
    let mut store = spec_window(&mut cx, &root, script);
    store.click("app-org.inkscape.Inkscape");
    store.click("install");
    store.finished();
    let message = store.text();
    assert!(message.contains("Reconnect to install Inkscape."), "{message}");
    assert_eq!(message.matches("saved the change locally").count(), 1, "{message}");
    assert!(message.contains("couldn’t push the commit.") && !message.contains("Your spec stays unchanged."));
}

#[test]
fn broken_spec_explains_why_settings_and_install_are_disabled() {
    let mut cx = TestApp::new();
    let root = tempfile::tempdir().unwrap();
    let mut store = spec_window(&mut cx, &root, "#!/bin/sh\nexit 1\n");
    store.act(&Preferences);
    store.wait(|n| matches!(n, News::File(_, _, Err(_))));
    assert!(store.text().contains("spec.star") && !store.node("save").enabled);
    store.act(&Back);
    store.click("app-org.inkscape.Inkscape");
    store.ready();
    assert!(!store.node("install").enabled);
    assert!(store.text().contains("spec.star") && store.text().contains("Your spec stays unchanged."));
}

#[nd::test]
fn failed_removal_check_can_retry_and_unmanaged_removal_is_refused(cx: &mut TestApp) {
    let (mut store, engine) = recorded_window(cx, true);
    *engine.removal_result.lock().unwrap() = Some(Err(Error::Spec("Couldn’t read apps.star.".into())));
    store.click("feature");
    store.click("remove");
    store.wait(|n| matches!(n, News::Removal(..)));
    assert!(store.text().contains("Couldn’t check Boxes.") && store.text().contains("Try again"));
    *engine.removal_result.lock().unwrap() = Some(Ok(dwerg_store::Removal::Unmanaged));
    store.click("notice");
    store.wait(|n| matches!(n, News::Removal(..)));
    assert!(store.text().contains("It isn’t in your apps list. Your spec stays unchanged."));
    assert!(engine.calls.lock().unwrap().is_empty());
}

#[nd::test]
fn checking_creating_and_resolving_a_spec_file_can_fail(cx: &mut TestApp) {
    let (mut store, engine) = recorded_window(cx, true);
    *engine.place_error.lock().unwrap() = Some(Error::Spec("Couldn’t resolve the list.".into()));
    store.click("app-org.inkscape.Inkscape");
    store.ready();
    assert!(store.text().contains("Couldn’t resolve the list.") && !store.node("install").enabled);
    store.node("refresh");
    store.act(&Preferences);
    store.wait(|n| matches!(n, News::File(_, _, Err(_))));
    assert!(store.text().contains("Couldn’t check apps.star.") && !store.node("save").enabled);
    *engine.place_error.lock().unwrap() = None;
    *engine.init_error.lock().unwrap() = Some(Error::Denied);
    store.emit("file", TextChanged { text: "new.star".into() });
    store.wait(|n| matches!(n, News::File(_, _, Ok(false))));
    store.click("create");
    store.wait(|n| matches!(n, News::Created(_, Err(_))));
    assert!(store.text().contains("Couldn’t create new.star.") && !store.node("save").enabled);
    assert!(store.node("create").enabled);
}

#[nd::test]
fn leaving_or_closing_during_a_removal_check_ignores_the_answer(cx: &mut TestApp) {
    let (mut store, engine) = recorded_window(cx, true);
    *engine.removal_result.lock().unwrap() = Some(Ok(dwerg_store::Removal::Unmanaged));
    store.click("feature");
    store.click("remove");
    store.act(&Back);
    store.wait(|n| matches!(n, News::Removal(..)));
    store.node("feature");
    assert!(!store.text().contains("Can’t remove"));
    store.click("feature");
    store.click("remove");
    assert!(store.cx.request_close(store.window.id()));
    store.wait(|n| matches!(n, News::Removal(..)));
    assert!(store.cx.window_ids().next().is_none());
}

#[test]
fn back_during_save_rechecks_the_app_without_leaving_it() {
    if std::env::var_os("STORE_BACK_DURING_SAVE").is_none() {
        let config = tempfile::tempdir().unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "back_during_save_rechecks_the_app_without_leaving_it", "--nocapture"])
            .env("STORE_BACK_DURING_SAVE", config.path())
            .env("XDG_CONFIG_HOME", config.path())
            .status()
            .unwrap();
        assert!(result.success());
        return;
    }
    assert_eq!(std::env::var_os("STORE_BACK_DURING_SAVE"), std::env::var_os("XDG_CONFIG_HOME"));
    let mut cx = TestApp::new();
    let (mut store, _) = recorded_window(&mut cx, true);
    store.click("app-org.inkscape.Inkscape");
    store.emit("source", SelectChanged { index: 1 });
    store.ready();
    assert!(!store.node("install").enabled);
    store.act(&Preferences);
    store.emit("formal", Toggled { checked: false });
    store.click("save");
    store.act(&Back);
    assert!(!store.node("install").enabled);
    store.wait(|n| matches!(n, News::Saved(_, Ok(()))));
    assert!(store.text().contains("Checking availability…"));
    store.ready();
    assert!(store.text().contains("Installs a Flatpak for this user."));
    assert!(store.node("install").enabled);
}

#[test]
fn failed_save_and_leaving_or_closing_during_save() {
    if std::env::var_os("STORE_UNWRITABLE_CONFIG").is_none() {
        let config = tempfile::NamedTempFile::new().unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "failed_save_and_leaving_or_closing_during_save", "--nocapture"])
            .env("STORE_UNWRITABLE_CONFIG", config.path())
            .env("XDG_CONFIG_HOME", config.path())
            .status()
            .unwrap();
        assert!(result.success());
        return;
    }
    assert_eq!(std::env::var_os("STORE_UNWRITABLE_CONFIG"), std::env::var_os("XDG_CONFIG_HOME"));
    let mut cx = TestApp::new();
    let (mut store, _) = recorded_window(&mut cx, true);
    store.act(&Preferences);
    store.emit("formal", Toggled { checked: false });
    store.click("save");
    store.wait(|n| matches!(n, News::Saved(_, Err(_))));
    assert!(store.text().contains("Couldn’t save settings.") && store.node("save").enabled);
    store.click("save");
    store.act(&Back);
    store.wait(|n| matches!(n, News::Saved(_, Err(_))));
    let message = store.text();
    assert!(message.contains("Couldn’t save settings.") && message.contains("Settings failed:"), "{message}");
    store.click("notice");
    store.act(&Preferences);
    store.emit("formal", Toggled { checked: false });
    store.click("save");
    store.act(&Back);
    store.act(&Preferences);
    store.wait(|n| matches!(n, News::Saved(..)));
    assert!(store.text().contains("Couldn’t save settings.") && store.node("save").enabled);
    store.click("save");
    assert!(store.cx.request_close(store.window.id()));
    store.wait(|n| matches!(n, News::Saved(..)));
    assert!(store.cx.window_ids().next().is_none());
}

#[nd::test]
fn punctuation_in_an_app_name_stays_in_the_notice_title(cx: &mut TestApp) {
    let source = async_io::block_on(fake::store(Behaviour::default()).load());
    let mut app = (**source.get(&dwerg_store::AppId("org.inkscape.Inkscape".into())).unwrap()).clone();
    app.name = "Dr. Robotnik’s Ring Racers".into();
    let catalog = Catalog::new(vec![], vec![dwerg_store::Listing { app, aliases: vec![] }], &[]);
    let (backend, _) = support::recorded(Arc::new(catalog));
    let (window, news) = open(cx, backend);
    let mut store = StoreWindow { cx, window, news };
    store.wait(|n| matches!(n, News::Loaded(_)));
    store.click("feature");
    store.click("install");
    store.finished();
    assert_eq!(store.node("notice-title").name.as_str(), "Installed Dr. Robotnik’s Ring Racers.");
    assert_eq!(store.node("notice").role, Role::Button);
}

fn review_built(store: &mut StoreWindow<'_>, engine: &support::Recorded, reviews: Vec<Vec<dwerg_store::BuiltPackage>>) {
    let mut questions = vec![support::recipe("spotify")];
    questions.extend(reviews.into_iter().map(dwerg_store::Question::Built));
    *engine.questions.lock().unwrap() = questions;
    store.click("app-com.spotify.Client");
    store.emit("source", SelectChanged { index: 1 });
    store.click("install");
    store.wait(|n| matches!(n, News::Transaction(Event::Question(_, dwerg_store::Question::Build(_)))));
    store.after_delay();
    store.click("approve");
    store.wait(|n| matches!(n, News::Transaction(Event::Question(_, dwerg_store::Question::Built(_)))));
    assert!(store.node("decline").focused);
    store.check_names();
}

#[nd::test]
fn one_yes_installs_everything_shown_in_the_built_review(cx: &mut TestApp) {
    let (mut store, engine) = recorded_window(cx, true);
    let first = support::built();
    let mut second = first.clone();
    second.package = "<b>second</b>".into();
    second.file = "second.pkg.tar.zst".into();
    second.hash = "sha256-second".into();
    second.items.truncate(1);
    let link = &mut second.items[0];
    link.path = "/etc/systemd/system/default.target.wants/second.service".into();
    link.link = Some("../second.service".into());
    link.text = Some(format!("[Service]\n\tExecStart=<b>\\u{{202e}}</b>\n\n{}Last line", "a long line ".repeat(120)));
    review_built(&mut store, &engine, vec![vec![first.clone(), second.clone()]]);
    let content = store.text();
    for package in [first, second] {
        for value in [package.package, package.version, package.file, package.hash] {
            assert!(content.contains(&value), "{value}");
        }
        for item in package.items {
            for value in [item.path, item.why, item.mode, item.owner] {
                assert!(content.contains(&value), "{value}");
            }
            if item.text.is_none() && item.link.is_none() {
                assert!(content.contains(&item.size.to_string()));
                assert!(content.contains(&item.sha256));
            }
            for value in item.link.iter().chain(&item.text) {
                assert!(content.contains(value), "{value}");
            }
        }
    }
    let area = store.node("built-files");
    assert_eq!(area.role, Role::ScrollArea);
    assert!(!area.name.is_empty());
    assert!(nd::test::tree(store.cx, store.window.id()).iter().any(|n| n.role == Role::Dialog && !n.name.is_empty()));
    assert!(!engine.calls.lock().unwrap().iter().any(|call| call.starts_with("install ")));
    store.after_delay();
    store.key("decline", "shift-tab");
    assert!(store.node("built-files").focused);
    store.key("built-files", "enter");
    assert!(store.node("built-files").focused);
    store.key("built-files", "tab");
    assert!(store.node("decline").focused);
    store.key("decline", "tab");
    assert!(store.node("approve").focused);
    store.key("approve", "space");
    store.wait(|n| matches!(n, News::Transaction(Event::Ended(Ok(())))));
    assert!(engine.calls.lock().unwrap().contains(&"install spotify".into()));
    store.node("remove");
}

#[nd::test]
fn every_way_to_decline_a_built_review_cancels_the_install(cx: &mut TestApp) {
    let (mut store, engine) = recorded_window(cx, true);
    for action in ["cancel", "escape", "enter", "close"] {
        review_built(&mut store, &engine, vec![vec![support::built()]]);
        match action {
            "cancel" => store.click("decline"),
            "escape" => {
                store.after_delay();
                store.key("approve", "escape");
            }
            "enter" => store.key("decline", "enter"),
            _ => assert!(store.cx.request_close(store.window.id())),
        }
        store.wait(|n| matches!(n, News::Transaction(Event::Ended(Err(Error::Cancelled)))));
        assert!(!engine.calls.lock().unwrap().iter().any(|call| call.starts_with("install ")));
        if action != "close" {
            store.act(&Back);
        }
    }
}

#[nd::test]
fn a_new_build_needs_a_new_answer(cx: &mut TestApp) {
    let (mut store, engine) = recorded_window(cx, true);
    let first = support::built();
    let mut next = first.clone();
    next.hash = "sha256-rebuilt".into();
    next.items.remove(0);
    next.items[0].path = "/usr/bin/rebuilt".into();
    review_built(&mut store, &engine, vec![vec![first.clone()], vec![next.clone()]]);
    assert!(store.text().contains(&first.hash));
    store.after_delay();
    store.click("approve");
    store.wait(|n| matches!(n, News::Transaction(Event::Question(_, dwerg_store::Question::Built(_)))));
    assert!(store.node("decline").focused);
    let content = store.text();
    assert!(content.contains(&next.hash) && content.contains(&next.items[0].path));
    assert!(!content.contains(&first.hash) && !content.contains(&first.items[0].path));
    store.click("decline");
    store.wait(|n| matches!(n, News::Transaction(Event::Ended(Err(Error::Cancelled)))));
    assert!(!engine.calls.lock().unwrap().contains(&"install spotify".into()));
}

#[nd::test]
fn the_directory_count_covers_more_than_the_list_of_names(cx: &mut TestApp) {
    let (mut store, engine) = recorded_window(cx, true);
    let mut package = support::built();
    package.items.truncate(1);
    let directory = &mut package.items[0];
    directory.path = "/usr/share/snapshot/".into();
    directory.files = Some(83);
    directory.text = Some("one\ntwo\nand 81 more".into());
    directory.sha256 = "entire-directory".into();
    directory.size = 27615;
    review_built(&mut store, &engine, vec![vec![package]]);
    let text = store.text();
    for part in ["/usr/share/snapshot/", "83 files", "one\ntwo\nand 81 more", "27615 bytes", "entire-directory"] {
        assert!(text.contains(part), "{text}");
    }
    store.click("decline");
    store.finished();
}

#[nd::test]
fn a_non_text_input_is_identified_before_approval(cx: &mut TestApp) {
    let (mut store, engine) = recorded_window(cx, true);
    *engine.questions.lock().unwrap() = vec![support::with_binary()];
    store.click("app-com.spotify.Client");
    store.emit("source", SelectChanged { index: 1 });
    store.click("install");
    store.wait(|n| matches!(n, News::Transaction(Event::Question(_, _))));
    let text = store.text();
    for part in ["snapshot.png", "can’t show its contents here", "20480 bytes", "SHA-256 de73165c", "243a069e8"] {
        assert!(text.contains(part), "{text}");
    }
    assert!(!store.node("approve").enabled);
    store.after_delay();
    assert!(store.node("approve").enabled);
    store.click("approve");
    store.wait(|n| matches!(n, News::Transaction(Event::Ended(Ok(())))));
    assert!(engine.calls.lock().unwrap().contains(&"install spotify".into()));
}
