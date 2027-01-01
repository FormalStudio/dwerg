//! The app as somebody uses it, with a file of its own and without a display.

#![allow(clippy::unwrap_used, clippy::panic, reason = "a test ends at the first thing that is wrong")]

#[allow(dead_code, reason = "only the private bus is used here")]
mod fprintd;
#[path = "settings/maintenance.rs"]
mod maintenance;
#[path = "settings/plugins.rs"]
mod plugins;
#[path = "settings/printing.rs"]
mod printing;
mod yes;

use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf, rc::Rc, time::Duration};

use async_channel::Receiver;
use dwerg_services::machine::{Told, power::Keys};
use dwerg_settings::{Kind, Level, Monitor, Page, Place, Record, Size, Turn, records};
use dwerg_settings_app::{
    Family, Find, Installed, Leave, Mode, Model, MoveItem, MoveLayout, MoveRule, News, Output, PAGES, Pin, Program,
    Put, Reader, RemoveLayout, RemoveRule, Showing, Theme, UseDefault, View, homes, place, working,
};
use nd::{
    components::services::Chrome,
    prelude::*,
    test::{Role, SemanticAction, SemanticNode, TestApp, by_test_id, click},
};
use rustix::process::{DumpableBehavior, dumpable_behavior};
use toml::{Table, Value};
use yes::Yes;

/// The app, its file, and what its threads say, which here nobody else passes on.
struct Settings<'a> {
    cx: &'a mut TestApp,
    window: WindowHandle<View>,
    model: Entity<Model>,
    news: Receiver<News>,
    file: PathBuf,
    _folder: tempfile::TempDir,
}

impl<'a> Settings<'a> {
    fn open(cx: &'a mut TestApp, text: &str) -> Self {
        Self::open_with(cx, text, None)
    }

    fn open_with(cx: &'a mut TestApp, text: &str, kept: Option<PathBuf>) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("settings.toml");
        fs::write(&file, text).unwrap();
        let (model, news) = Model::open(&file, kept);
        let model = cx.new(|_| model);
        let window = dwerg_settings_app::open(cx, model.clone(), Page::Appearance);
        // Without a reader the page of the fingerprints is not there.
        model.update(cx, |model, cx| model.hear(News::Reader(Some(Reader::default())), cx));
        cx.run_until_idle();
        Self { cx, window, model, news, file, _folder: folder }
    }

    fn offer_maintenance(&mut self) {
        use dwerg_services::{
            power_care::{ChargeLimit, Hibernation},
            updates::Found,
        };
        self.model.update(self.cx, |model, cx| {
            let sleep = Hibernation { hibernate: true, after_suspend: true, hybrid: false };
            model.offer_power(None, ChargeLimit::Any { now: 100 }, sleep, cx);
            let found = Found { software: Some(Vec::new()), ..Default::default() };
            model.offer_updates(None, found, Default::default(), cx);
        });
    }

    fn pair_headphones(&mut self) {
        use dwerg_services::machine::bluetooth::{Bluetooth, Device};

        let buds = Device { path: "/buds".into(), icon: "audio-headset".into(), paired: true, ..Default::default() };
        let adapter = Bluetooth { exists: true, is_on: true, devices: vec![buds], ..Default::default() };
        self.model.update(self.cx, |model, cx| {
            model.hear(News::Told(Told::Bluetooth(adapter)), cx);
            model.hear(News::Told(Told::HeadphoneMonitor(true)), cx);
        });
        self.cx.run_until_idle();
    }

    /// Asks for a page or a setting, as another start of the app does.
    fn go_to(&mut self, wanted: &str) {
        self.window.root().update(self.cx, |view, cx| view.open(wanted, cx));
        self.cx.run_until_idle();
    }

    fn marked(&mut self) -> Option<String> {
        self.window.root().read(self.cx).marked().map(ToOwned::to_owned)
    }

    /// Opens a page, and "Advanced" on it.
    fn page(&mut self, page: Page) {
        let list = self.need("pages");
        self.cx.emit(list.id, SourceSelected { id: place(page).id.into() });
        self.open_advanced();
    }

    /// Opens the page of a setting. The shortcuts have one under that of the keyboard.
    fn page_of(&mut self, record: &Record) {
        self.page(record.about.page);
        if record.key.starts_with("keys.") {
            self.click("shortcuts");
        }
    }

    fn click(&mut self, id: &str) {
        click(self.cx, self.window.id(), id);
        self.cx.run_until_idle();
    }

    fn type_in(&mut self, id: &str, text: &str) {
        let node = self.need(id);
        self.cx.emit(node.id, TextChanged { text: text.into() });
        self.cx.run_until_idle();
    }

    fn open_advanced(&mut self) {
        if self.tree().iter().any(|node| node.test_id.as_deref() == Some("advanced") && node.name.starts_with("Show")) {
            click(self.cx, self.window.id(), "advanced");
        }
    }

    fn tree(&mut self) -> SemanticNode {
        nd::test::tree(self.cx, self.window.id())
    }

    fn node(&mut self, id: &str) -> Option<SemanticNode> {
        by_test_id(self.cx, self.window.id(), id)
    }

    fn need(&mut self, id: &str) -> SemanticNode {
        self.node(id).unwrap_or_else(|| panic!("there is no {id}"))
    }

    fn text(&mut self) -> String {
        nd::test::text(self.cx, self.window.id())
    }

    /// All that the row of a setting says.
    fn said(&mut self, key: &str) -> String {
        self.need(&format!("{key}-row")).subtree_text()
    }

    fn search(&mut self, text: &str) {
        if self.node("search").is_none() {
            click(self.cx, self.window.id(), "find");
            self.cx.run_until_idle();
        }
        let node = self.need("search");
        self.cx.emit(node.id, TextChanged { text: text.into() });
        self.cx.run_until_idle();
    }

    /// Opens the page on which a setting is chosen, with a few things that could be installed.
    fn choose(&mut self, key: &str) {
        click(self.cx, self.window.id(), key);
        let theme = || Theme { id: "Other".into(), name: "Another One".into(), samples: Vec::new() };
        let family = |name: &str, is_monospaced: bool| Family {
            name: name.into(),
            is_monospaced,
            styles: vec![String::new(), "Bold".into()],
        };
        let installed = Installed {
            fonts: vec![family("Adwaita Sans", false), family("Other Mono", true), family("Other Black", false)],
            icons: vec![theme()],
            cursors: vec![theme()],
            gtk: vec![theme()],
        };
        self.window.root().update(self.cx, |view, cx| view.offer(installed, cx));
        self.cx.run_until_idle();
    }

    fn add_layout(&mut self, name: &str) {
        let list = self.need("layouts");
        self.cx.emit(list.id, SourceSelected { id: name.to_owned().into() });
        self.cx.run_until_idle();
        self.click("add-layout");
    }

    fn pick_font(&mut self, family: &str) {
        let list = self.need("families");
        self.cx.emit(list.id, SourceSelected { id: family.to_owned().into() });
        self.cx.run_until_idle();
    }

    /// Passes on what the threads say until `is` so.
    fn wait(&mut self, what: &str, is: impl Fn(&mut Self) -> bool) {
        for _ in 0..500 {
            while let Ok(news) = self.news.try_recv() {
                self.model.update(self.cx, |model, cx| model.hear(news, cx));
            }
            self.cx.run_until_idle();
            if is(self) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("never: {what}\n{}", self.file());
    }

    /// Does what an entry of a menu does.
    fn act(&mut self, action: &dyn Action) {
        assert!(self.cx.dispatch_action(self.window.id(), action));
        self.settle();
    }

    fn name_workspace(&mut self, at: usize, name: &str) {
        let field = self.need(&format!("workspace-name-{at}"));
        self.cx.emit(field.id, TextEditingEnded { text: name.into() });
        self.settle();
    }

    /// Pins the only app that is installed.
    fn add_pin(&mut self) {
        let program = Program { id: "a.Files".into(), name: "Files".into(), class: "a.Files".into(), icon: None };
        self.window.root().update(self.cx, |view, cx| view.offer_programs(vec![program], cx));
        self.cx.run_until_idle();
        self.click("add-pin-a.Files");
    }

    fn programs(&self) -> usize {
        self.model.read(self.cx).entries("keys.command").len()
    }

    fn pick(&mut self, id: &str, index: usize) {
        let node = self.need(id);
        self.cx.emit(node.id, SelectChanged { index });
        self.cx.run_until_idle();
    }

    fn settle(&mut self) {
        self.wait("every change is in the file and read", |this| this.model.read(this.cx).is_settled());
    }

    fn file(&self) -> String {
        fs::read_to_string(&self.file).unwrap()
    }

    /// Replaces the file like an editor.
    fn edit(&self, text: &str) {
        let new = self.file.with_extension("new");
        fs::write(&new, text).unwrap();
        fs::rename(new, &self.file).unwrap();
    }

    fn lock(&self) {
        fs::set_permissions(&self.file, fs::Permissions::from_mode(0o444)).unwrap();
    }

    /// Lets it be written again.
    fn unlock(&self) {
        fs::set_permissions(&self.file, fs::Permissions::from_mode(0o644)).unwrap();
    }

    fn write(&mut self, id: &str, value: &str) {
        let node = self.need(id);
        self.cx.perform(node.id, &SemanticAction::SetValue(value.into())).unwrap();
        self.cx.run_until_idle();
    }
}

/// The keys in a table, down to what is no table.
fn keys(table: &Table, before: &str) -> Vec<String> {
    let all = table.iter().flat_map(|(key, value)| match value {
        Value::Table(below) => keys(below, &format!("{before}{key}.")),
        _ => vec![format!("{before}{key}")],
    });
    all.collect()
}

#[nd::test]
fn every_setting_has_a_control_on_its_page(cx: &mut TestApp) {
    let mut app = Settings::open(
        cx,
        "[workspaces]\ncount = 4\ndisplays = \"separate\"\n[keyboard]\nlayouts = [\"us\", \"es\"]\n[tiling]\nplugin = 'example.split'\nlayout = \"scrolling\"\n[apps.\"org.example.Notes\"]\ngame = true\n",
    );
    app.pair_headphones();
    app.offer_maintenance();
    let monitor = Monitor { connector: "eDP-1".into(), ..Monitor::default() };
    let mode = Mode { size: Size { width: 1920, height: 1080 }, rate: 60_000, is_preferred: true };
    let showing = Showing { mode: Some(mode), place: Place(0, 0), turn: Turn::Normal, scale: 1., varies: false };
    for news in [
        News::Outputs(vec![Output { monitor, modes: vec![mode], showing: Some(showing) }]),
        News::Told(Told::Keys(Some(Keys { now: 1, most: 3 }))),
    ] {
        app.model.update(app.cx, |model, cx| model.hear(news, cx));
    }
    app.cx.run_until_idle();
    let mut missing = Vec::new();
    let pages: Vec<Page> = PAGES.iter().flat_map(|(_, pages)| *pages).copied().collect();
    for record in records().iter().filter(|record| record.about.level != Level::File) {
        assert!(pages.contains(&record.about.page), "{} is on a page that nobody can open", record.key);
    }
    for page in pages {
        app.page(page);
        for record in working().filter(|record| record.about.page == page && record.about.level != Level::File) {
            if record.key.starts_with("keys.") != app.node("search-shortcuts").is_some() {
                app.page_of(record);
            }
            let key = if record.key.contains('*') {
                if app.node("app-org.example.Notes").is_some() {
                    click(app.cx, app.window.id(), "app-org.example.Notes");
                    app.open_advanced();
                }
                record.key_of("org.example.Notes")
            } else {
                record.key.clone()
            };
            // Its place is a list and not a control.
            let id = match &*key {
                "display" => "display-profile",
                "keys.command" => "add-command",
                "windows.rule" => "add-rule",
                key => key,
            };
            match app.node(id) {
                None => missing.push(key),
                Some(node) => assert!(node.enabled, "{key}"),
            }
        }
    }
    // An app has all that is its own on its page, also what another page has for every app.
    app.page(Page::Apps);
    click(app.cx, app.window.id(), "app-org.example.Notes");
    app.open_advanced();
    for record in working().filter(|record| record.key.contains('*') && record.about.level != Level::File) {
        let key = record.key_of("org.example.Notes");
        assert!(app.node(&key).is_some(), "{key} is not with the app");
    }
    assert!(missing.is_empty(), "without a control: {missing:#?}");
}

/// Uses the control of a setting in the way of its kind, and says whether that has to change something.
fn use_control(app: &mut Settings<'_>, record: &Record) -> bool {
    let hidden = [("bar.left", "workspaces"), ("bar.center", "clock"), ("bar.right", "status")];
    if let Some((_, item)) = hidden.iter().find(|(key, _)| *key == record.key) {
        app.act(&MoveItem { item: (*item).into(), to: None, before: None });
        return true;
    }
    if record.key == "appearance.wallpaper-folder" {
        app.cx.set_global(Chrome(Rc::new(Yes)));
        app.click(&record.key);
        return true;
    }
    let node = app.need(&record.key);
    match node.role {
        Role::Switch => click(app.cx, app.window.id(), &record.key),
        Role::PopUpButton => {
            let choices = match &record.form.kind {
                Kind::Either(kinds) => kinds.iter().find(|kind| matches!(kind, Kind::Choice(_))).cloned(),
                kind => Some(kind.clone()),
            };
            let at_first = record.default.as_ref().and_then(Value::as_str);
            let index = match &choices {
                Some(Kind::Choice(choices)) => {
                    // After the last of them is what is no choice, such as a number.
                    let other = choices.iter().position(|choice| Some(choice.value) != at_first);
                    let other = other.unwrap_or(choices.len());
                    other + usize::from(record.default.is_none())
                }
                // Automatic, then the first of what there is, or for a colour or a file the colour, which needs no dialog.
                _ => 1,
            };
            app.cx.emit(node.id, SelectChanged { index });
        }
        Role::Slider | Role::Incrementor => {
            let (least, most) = record.about.more.range.unwrap();
            let default = record.default.as_ref();
            let default = default.and_then(|value| value.as_float().or(value.as_integer().map(|value| value as f64)));
            let to = if default == Some(most) { least } else { most };
            let in_percent = if record.key == "fonts.scale" { 100. } else { 1. };
            app.write(&record.key, &(to * in_percent).to_string());
        }
        Role::TextField => {
            let text = match &record.form.kind {
                Kind::List(form) => match form.kind {
                    Kind::Number => "25%, 50%",
                    Kind::Shortcut => "Super+Ctrl+Alt+z",
                    Kind::File => "/usr/bin/one",
                    _ => "one, two",
                },
                _ => "Other",
            };
            app.cx.emit(node.id, TextEditingEnded { text: text.into() });
        }
        Role::ColorWell => app.write(&record.key, "#102030"),
        Role::Group => {
            let Kind::Choice(choices) = (match &record.form.kind {
                Kind::Either(kinds) => &kinds[0],
                kind => kind,
            }) else {
                panic!("{} has pictures of what is no choice", record.key)
            };
            click(app.cx, app.window.id(), &format!("{}={}", record.key, choices[1].value));
        }
        Role::Button
            if ["Edit in File…", "Open Shortcuts", "Open Window Rules"]
                .iter()
                .any(|name| app.said(&record.key).contains(name)) =>
        {
            return false;
        }
        // It opens a page of its own.
        Role::Button => {
            app.choose(&record.key);
            match app.node(&record.key) {
                Some(_) => return use_control(app, record),
                None if record.key.starts_with("keys.") => {
                    app.type_in("typed-shortcut", "Super+Ctrl+Alt+Z");
                    app.click("add-shortcut");
                }
                None if record.key == "quick-settings.tiles" => app.click("tile-dark-style"),
                None if record.key == "dock.pinned" => app.add_pin(),
                None if record.key == "overview.providers" => app.click("provider-files"),
                None if record.key == "clock.world-clocks" => {
                    app.type_in("city-search", "Tokyo");
                    let cities = app.need("cities");
                    app.cx.emit(cities.id, SourceSelected { id: "Asia/Tokyo".into() });
                    app.cx.run_until_idle();
                    app.click("apply-region");
                }
                None if record.key == "workspaces.names" => app.name_workspace(0, "Web"),
                None if record.key == "workspaces.layout" => {
                    let node = app.need("workspace-layout-0");
                    app.cx.emit(node.id, SelectChanged { index: 2 });
                }
                // It takes a display, of which there is none here.
                None if record.key == "workspaces.pin" => return false,
                None if record.key == "keyboard.options" => app.click("option-caps:escape"),
                None if record.key == "keyboard.layouts" => app.add_layout("es"),
                None if record.key.starts_with("fonts.") => {
                    app.pick_font("Other Mono");
                    click(app.cx, app.window.id(), "select-font");
                }
                None => click(app.cx, app.window.id(), &format!("{}=Other", record.key)),
            }
        }
        role => panic!("{} has a {role:?}", record.key),
    }
    true
}

#[nd::test]
fn a_control_writes_its_own_key_and_the_menu_takes_it_back(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    app.pair_headphones();
    app.offer_maintenance();
    let shown = working().filter(|record| record.about.level != Level::File && !record.key.contains('*'));
    let mut only_in_the_file = Vec::new();
    for record in shown {
        app.page_of(record);
        if record.key == "tiling.plugin" {
            // This fixture has no plugins. The desktop test installs Balanced and writes through
            // the chooser. A missing provider must still be discoverable and resettable here.
            assert!(app.node(&record.key).is_none());
            app.edit("tiling.plugin = 'example.split'\n");
            app.wait("the missing layout is listed", |app| app.node("tiling.plugin").is_some());
        } else if app.node(&record.key).is_none() {
            // One that its page has only together with another setting.
            app.search(record.about.label);
        }
        if record.key != "tiling.plugin" && !use_control(&mut app, record) {
            only_in_the_file.push(&*record.key);
            continue;
        }
        app.settle();
        let (key, text) = (&record.key, app.file());
        assert_eq!(keys(&text.parse().unwrap(), ""), [key.as_str()], "{text}");
        let (_, mistakes) = dwerg_settings::read_settings(&app.file, None);
        assert!(mistakes.is_empty(), "{key}: {mistakes:?}");
        if app.node(&format!("{key}-origin")).is_none() {
            app.page_of(record);
        }
        assert!(app.node(&format!("{key}-origin")).is_some(), "{key} does not say that the user set it");
        assert!(app.cx.dispatch_action(app.window.id(), &UseDefault(key.clone().into())));
        app.settle();
        assert!(keys(&app.file().parse().unwrap(), "").is_empty(), "{key} is still in the file: {}", app.file());
        assert!(app.node(&format!("{key}-origin")).is_none(), "{key} is the default again");
    }
    // Lists of tables, which get pages of their own.
    assert_eq!(only_in_the_file, ["display", "windows.rule", "workspaces.pin", "keys.command", "input.device"]);
}

#[nd::test]
fn built_in_clears_a_missing_layout_without_an_installed_replacement(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "tiling.plugin = 'example.missing'\n");
    app.page(Page::Windows);
    assert!(app.need("tiling.plugin").enabled);
    app.pick("tiling.plugin", 0);
    app.settle();
    assert!(keys(&app.file().parse().unwrap(), "").is_empty());
    assert!(app.node("tiling.plugin").is_none());
}

#[nd::test]
fn a_change_in_the_file_moves_the_control(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    app.page(Page::Windows);
    assert_eq!(app.need("tiling.together").checked, Some(true));
    app.edit("[tiling]\ntogether = false\ngap = 12.0\n");
    app.wait("the switch is off", |app| app.need("tiling.together").checked == Some(false));
    assert_eq!(app.need("tiling.gap").value.as_deref(), Some("12"));
    app.edit("[tiling]\ntogether = 3\n");
    app.wait("the mistake is beside it", |app| app.said("tiling.together").contains("Line 2 of the file"));
}

#[nd::test]
fn the_last_of_many_fast_changes_counts(cx: &mut TestApp) {
    let text = "# mine\n[windows]\nfocus = \"sloppy\" # as before\n\n[tiling]\n# wide\ngap = 4.0\n";
    let mut app = Settings::open(cx, text);
    app.page(Page::Windows);
    for gap in 5..=40 {
        app.write("tiling.gap", &gap.to_string());
        assert_eq!(app.need("tiling.gap").value.as_deref(), Some(&*gap.to_string()), "it never goes back");
    }
    app.settle();
    assert_eq!(app.file(), text.replace("4.0", "40.0"));
    assert_eq!(app.need("tiling.gap").value.as_deref(), Some("40"));
}

#[nd::test]
fn an_editor_and_the_app_lose_nothing_of_each_other(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "# mine\n[tiling]\ngap = 4.0 # wide\n");
    app.page(Page::Windows);
    app.write("tiling.gap", "8");
    app.settle();
    // The editor saves what it has read before that, with a line of its own.
    app.edit("# mine\n[tiling]\ngap = 4.0 # wide\nouter-gap = 2.0\n");
    app.write("tiling.gap", "9");
    app.settle();
    app.wait("both are there", |app| app.need("tiling.outer-gap").value.as_deref() == Some("2"));
    assert_eq!(app.file(), "# mine\n[tiling]\ngap = 9.0 # wide\nouter-gap = 2.0\n");
}

#[nd::test]
fn reset_keeps_the_first_refusal_after_a_different_key_succeeds(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "tiling.gap = 4.0\ntiling.outer-gap = 2.0\n");
    app.page(Page::Windows);
    app.cx.set_global(Chrome(Rc::new(Yes)));
    app.click("reset");
    let written = || loop {
        if let News::Written { key, number, .. } = app.news.recv_blocking().unwrap() {
            break (key, number);
        }
    };
    let (key, number) = written();
    let (second, next) = written();
    let first = if key == "tiling.gap" { "tiling.gap = 4.0" } else { "tiling.outer-gap = 2.0" };
    // Replay the two answers with the first write refused and only the second reset in the file.
    let file = app.file.clone();
    let snapshot = |text: &str| {
        let started = std::time::Instant::now();
        fs::write(&file, text).unwrap();
        let (settings, mistakes) = dwerg_settings::read_settings(&file, None);
        News::Read { started, settings: Box::new(settings), mistakes, read_only: false }
    };
    app.model.update(app.cx, |model, cx| {
        let failed = News::Written { key: key.clone(), number, result: Err("refused".into()), read_only: false };
        model.hear(failed, cx);
        model.hear(snapshot(first), cx);
        model.hear(News::Written { key: second, number: next, result: Ok(()), read_only: false }, cx);
    });
    app.cx.run_until_idle();
    assert!(app.said(&key).contains("refused") && app.need(&format!("{key}-retry")).enabled);
    app.model.update(app.cx, |model, cx| model.hear(snapshot(""), cx));
    assert!(!app.model.read(app.cx).can_retry(&key));
}

#[nd::test]
fn a_broken_file_is_told_and_left_alone(cx: &mut TestApp) {
    let broken = "[tiling]\ngap = 4.0\ntogether = \n";
    let mut app = Settings::open(cx, broken);
    app.page(Page::Windows);
    assert!(app.text().contains("Line 3 of settings.toml"), "{}", app.text());
    let gap = app.need("tiling.gap");
    assert!(!gap.enabled);
    assert!(app.cx.perform(gap.id, &SemanticAction::SetValue("9".into())).is_err());
    // One that is on its way when it breaks is refused by the file itself.
    let model = app.model.clone();
    model.update(app.cx, |model, cx| model.set("tiling.gap", Some(9.0.into()), cx));
    app.wait("the refusal is told", |app| app.said("tiling.gap").contains("Couldn’t save this change"));
    assert!(!app.need("tiling.gap-retry").enabled, "there is nothing to try while it is broken");
    assert_eq!(app.file(), broken);
    app.edit("[tiling]\ngap = 4.0\ntogether = false\n");
    app.wait("it is right again", |app| app.need("tiling.gap").enabled);
    assert!(!app.text().contains("Line 3"), "{}", app.text());
}

#[nd::test]
fn a_file_of_another_program_is_not_written(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    app.page(Page::Windows);
    app.lock();
    click(app.cx, app.window.id(), "tiling.together");
    app.wait("it is told", |app| app.text().contains("Settings are locked."));
    assert_eq!(app.need("tiling.together").checked, Some(true));
    assert!(!app.need("tiling.together").enabled);
    assert_eq!(app.file(), "");
}

#[nd::test]
fn a_file_that_is_not_there_is_made_to_be_opened(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    app.page(Page::Pointing);
    fs::remove_file(&app.file).unwrap();
    click(app.cx, app.window.id(), "input.device");
    app.wait("it is there", |app| app.file.exists());
    assert_eq!(app.file(), "");
}

#[nd::test]
fn the_picture_follows_the_gesture_that_is_changed(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    app.page(Page::Pointing);
    app.wait("the first one", |app| app.text().contains("Swipe up with three fingers to open the overview."));
    app.edit("gestures.four-horizontal = \"none\"\n");
    app.wait("the changed one", |app| app.text().contains("Swiping left or right with four fingers does nothing."));
    app.edit("gestures.four-horizontal = \"workspaces\"\ntouchpad.natural-scroll = false\n");
    app.wait("the other way", |app| app.text().contains("Swipe right with four fingers to switch workspaces."));
    app.page(Page::Windows);
    app.page(Page::Pointing);
    app.wait("the first one again", |app| app.text().contains("Swipe down with three fingers to open the overview."));
    app.edit("touchpad.three-finger-drag = true\n");
    app.wait("three fingers drag", |app| app.text().contains("Swipe up with four fingers to open the overview."));
    assert!(!app.text().contains("Lift your fingers"));
    app.open_advanced();
    app.edit("touchpad.three-finger-drag = true\ngestures.four-hold = \"lock\"\n");
    app.wait("one that is lifted", |app| app.text().contains("Lift your fingers to run this action."));
    assert!(app.text().contains("Rest four fingers on the touchpad, then lift them."));
    assert!(!app.need("gestures.three-vertical").enabled);
    app.go_to("gestures.three-vertical");
    assert!(app.text().contains("Swipe up with four fingers to open the overview."), "one that is off is not shown");
    assert!(app.need("gestures.four-vertical").enabled);
}

#[nd::test]
fn the_picture_is_of_a_gesture_that_does_something(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "gestures.three-vertical = \"none\"\n");
    app.page(Page::Pointing);
    assert!(app.text().contains("Swipe left with three fingers to scroll through windows."), "{}", app.text());
}

#[nd::test]
fn what_does_nothing_yet_is_nowhere(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "power.saver-on-low-battery = false\n");
    for record in records().iter().filter(|record| record.about.more.waits.is_some()) {
        app.search(record.about.label);
        assert!(app.node(&format!("{}-row", record.key)).is_none(), "{} is found", record.key);
        app.page_of(record);
        assert!(app.node(&format!("{}-row", record.key)).is_none(), "{} is on its page", record.key);
    }
}

#[nd::test]
fn a_search_finds_what_is_only_in_the_file_too(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    for (text, key) in [
        ("button-layout", "windows.buttons"),
        ("minimize button", "windows.buttons"),
        ("tokens", "appearance.colours"),
        ("song", "now-playing.show-title"),
        ("scroll windows", "gestures.three-horizontal"),
    ] {
        app.search(text);
        assert!(app.node(key).is_some(), "{text}: {}", app.text());
    }
    app.search("zzz");
    assert!(app.text().contains("No Results for “zzz”"));
    click(app.cx, app.window.id(), "clear-search");
    assert!(app.node("appearance.style").is_some(), "the page from before is there again");
    app.search("corner");
    assert!(app.cx.dispatch_action(app.window.id(), &Leave));
    assert!(app.node("appearance.style").is_some(), "Escape ends a search");
}

#[nd::test]
fn every_setting_has_one_home_and_is_found(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "tiling.plugin = 'example.split'\n");
    app.pair_headphones();
    app.offer_maintenance();
    for record in working() {
        let homes: Vec<_> = homes(record.about.page)
            .into_iter()
            .filter(|(_, records)| records.iter().any(|other| other.key == record.key))
            .collect();
        // What is of single apps is with them, and what is advanced is under the one row for that.
        let is_grouped = record.about.level == Level::Shown && !record.key.contains('*');
        assert_eq!(homes.len(), usize::from(is_grouped), "{}", record.key);
        assert!(homes.iter().all(|(title, _)| !title.is_empty()), "{} is in no group of its page", record.key);
        app.search(record.about.label);
        assert!(app.node(&record.key).is_some(), "{} is not found by “{}”", record.key, record.about.label);
    }
}

#[nd::test]
fn a_narrow_window_has_the_list_or_a_page(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    let window = app.window.id();
    assert!(app.node("pages").is_some() && app.node("find").is_some() && app.node("search").is_none());
    app.cx.resize_window(window, nd::test::Size { width: 480., height: 760. });
    app.cx.run_until_idle();
    assert!(app.node("pages").is_none() && app.node("appearance.style").is_some());
    click(app.cx, window, "back");
    assert!(app.node("pages").is_some() && app.node("search").is_some() && app.node("appearance.style").is_none());
    app.page(Page::Power);
    assert!(app.node("pages").is_none() && app.node("search").is_none());
    assert!(app.cx.dispatch_action(window, &Find));
    app.search("corner");
    assert!(app.node("windows.round-corners").is_some());
    click(app.cx, window, "back");
    assert!(app.node("power.screen-off").is_some() && app.node("search").is_none(), "{}", app.text());
}

#[nd::test]
fn a_font_is_looked_at_before_it_is_chosen(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "[fonts]\ninterface = \"Cantarell Bold 11 @wght=450\"\n");
    app.choose("fonts.interface");
    app.pick_font("Other Black");
    let style = app.need("fonts.interface-style");
    app.cx.emit(style.id, SelectChanged { index: 1 });
    app.cx.run_until_idle();
    app.cx.dispatch_action(app.window.id(), &Leave);
    app.cx.run_until_idle();
    assert!(app.said("fonts.interface").contains("Cantarell Bold 11 @wght=450"), "nothing was chosen");

    app.choose("fonts.interface");
    app.write("fonts.interface-size", "12");
    click(app.cx, app.window.id(), "select-font");
    app.settle();
    assert_eq!(app.file(), "[fonts]\ninterface = \"Cantarell Bold 12 @wght=450\"\n", "the rest of it stays");

    app.choose("fonts.interface");
    app.pick_font("Other Black");
    click(app.cx, app.window.id(), "select-font");
    app.settle();
    assert_eq!(app.file(), "[fonts]\ninterface = \"Other Black, 12\"\n");

    app.edit("[fonts]\ninterface = \"Other Mono Regular 12\"\n");
    app.wait("it is read", |app| app.said("fonts.interface").contains("Regular"));
    app.choose("fonts.interface");
    let style = app.need("fonts.interface-style");
    app.cx.emit(style.id, SelectChanged { index: 1 });
    click(app.cx, app.window.id(), "select-font");
    app.settle();
    assert_eq!(app.file(), "[fonts]\ninterface = \"Other Mono Bold 12\"\n", "it is regular only once in the list");

    app.choose("fonts.monospace");
    assert!(!app.need("families").subtree_text().contains("Other Black"), "it is not for code");
}

#[nd::test]
fn appearance_offers_installed_gtk_themes_and_material_styles(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    let style = app.need("appearance.matugen-style");
    app.cx.emit(style.id, SelectChanged { index: 2 });
    app.settle();
    assert!(app.file().contains("matugen-style = \"vibrant\""));
    app.choose("appearance.gtk3-theme");
    click(app.cx, app.window.id(), "appearance.gtk3-theme=Other");
    app.settle();
    assert!(app.file().contains("gtk3-theme = \"Other\""));
    assert_eq!(app.need("appearance.gtk3-theme=Other").checked, Some(true));
}

#[nd::test]
fn the_accent_swatches_leave_the_label_a_line_of_its_own(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "[appearance]\naccent = 'blue'\n");
    for width in [744., 480., 1080.] {
        app.cx.resize_window(app.window.id(), nd::test::Size { width, height: 900. });
        app.cx.run_until_idle();
        let row = app.need("appearance.accent-row").bounds.unwrap();
        let blue = app.need("appearance.accent=blue").bounds.unwrap();
        let more = app.need("appearance.accent-more").bounds.unwrap();
        assert!(row.size.height < 100., "{width}: {row:?}");
        assert!(blue.origin.y >= row.origin.y + 20., "{width}: {blue:?}");
        assert!(more.origin.x + more.size.width <= row.origin.x + row.size.width);
    }
}

#[nd::test]
fn a_picture_from_a_folder_can_be_used_for_both_styles(cx: &mut TestApp) {
    let dir = tempfile::tempdir().unwrap();
    let dark = dir.path().join("Dark");
    fs::create_dir(&dark).unwrap();
    let path = dark.join("A Large Body of Water Surrounded By Mountains.PNG");
    image::RgbImage::new(24, 16).save(&path).unwrap();
    fs::write(dir.path().join("note.txt"), "not a picture").unwrap();
    let day = dir.path().join("day.png");
    fs::copy(&path, &day).unwrap();
    let mut app =
        Settings::open(cx, &format!("[appearance]\nwallpaper-folder = {:?}\nwallpaper = {day:?}\n", dir.path()));
    app.choose("appearance.wallpaper-dark");
    let id = format!("wallpaper-false-{}", path.display());
    app.wait("the gallery is ready", |app| app.node(&id).is_some());
    assert_eq!(app.need(&format!("wallpaper-false-{}", day.display())).checked, Some(true));
    app.click(&id);
    app.settle();
    assert_eq!(app.need(&id).checked, Some(true));
    assert_eq!(app.model.read(app.cx).now("appearance.wallpaper").unwrap().as_str(), day.to_str());
    app.click("wallpaper-both");
    app.settle();
    let saved: Table = app.file().parse().unwrap();
    for key in ["wallpaper", "wallpaper-dark"] {
        assert_eq!(saved["appearance"][key].as_str(), path.to_str());
    }
    assert!(!app.need("wallpaper-both").enabled);
}

#[nd::test]
fn an_accent_can_be_any_colour(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    let accent = "appearance.accent";
    assert_eq!(app.need("appearance.accent=blue").checked, Some(true));
    app.cx.dispatch_action(app.window.id(), &Put(accent.into(), "#3584e4".into()));
    app.cx.run_until_idle();
    assert_eq!(app.need("appearance.accent=blue").checked, Some(false));
    app.write("appearance.accent-own", "#102030");
    app.settle();
    assert_eq!(app.file(), "[appearance]\naccent = \"#102030\"\n");
    app.cx.dispatch_action(app.window.id(), &Put(accent.into(), "wallpaper".into()));
    app.settle();
    assert_eq!(app.need("appearance.accent-more").name, "From Wallpaper");
}

#[nd::test]
fn what_was_searched_for_is_there_again_after_a_choice(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    let id = app.window.id();
    app.page(Page::Keyboard);
    app.search("cursor theme");
    assert!(app.cx.focus_id(id, "appearance.cursor"));
    app.choose("appearance.cursor");
    assert_eq!(app.need("appearance.cursor=").checked, Some(true), "the system's own is chosen");
    click(app.cx, app.window.id(), "appearance.cursor=Other");
    app.settle();
    click(app.cx, app.window.id(), "back");
    assert!(app.node("appearance.style").is_none(), "it is no page, but what was found");
    assert!(app.said("appearance.cursor").contains("Other"));
    assert_eq!(app.cx.focused(id), Some(app.need("appearance.cursor").id));
    app.type_in("search", "");
    assert!(app.node("search").is_some(), "clearing the restored query keeps the field open");
}

#[nd::test]
fn opening_a_shortcut_keeps_its_row_in_view(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    app.go_to("keys.lock");
    let row = app.need("keys.lock-row").id;
    let search = app.need("search-shortcuts").id;
    assert_eq!(app.marked().as_deref(), Some("keys.lock"));
    let actions = app.cx.backend().performed();
    assert!(actions.contains(&(row, SemanticAction::ScrollIntoView)));
    assert!(!actions.contains(&(search, SemanticAction::ScrollIntoView)));
    assert_ne!(app.cx.focused(app.window.id()), Some(search));
}

#[nd::test]
fn opening_a_picker_focuses_its_own_field(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    let id = app.window.id();
    app.go_to("workspace-names");
    assert_eq!(app.cx.focused(id), Some(app.need("workspace-name-0").id));
    app.go_to("keys.lock");
    app.click("keys.lock");
    assert_eq!(app.cx.focused(id), Some(app.need("typed-shortcut").id));
    app.page(Page::Keyboard);
    app.click("keyboard.layouts");
    assert_eq!(app.cx.focused(id), Some(app.need("search-names").id));
}

#[nd::test]
fn only_the_selected_font_is_a_tab_stop(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "[fonts]\ninterface = 'Other Mono 12'\n");
    app.choose("fonts.interface");
    let id = app.window.id();
    assert_eq!(app.cx.focused(id), Some(app.need("search-fonts").id));
    let order = app.cx.focus_order(id);
    let selected = app.need("families-choice-Other Mono").id;
    assert!(order.contains(&selected));
    assert!(!order.contains(&app.need("families-choice-Adwaita Sans").id));
    assert!(!order.contains(&app.need("families-choice-Other Black").id));
}

#[nd::test]
fn editors_focus_the_first_field_once(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    let id = app.window.id();
    for (page, add, first, second) in [
        ("keys.command", "add-command", "command-name", "command-program"),
        ("windows.rule", "add-rule", "rule-app", "rule-title"),
    ] {
        app.go_to(page);
        assert!(app.cx.focus_id(id, add));
        app.click(add);
        assert_eq!(app.cx.focused(id), Some(app.need(first).id), "{page}");
        assert!(app.cx.focus_id(id, second));
        app.type_in(second, "Example");
        assert_eq!(app.cx.focused(id), Some(app.need(second).id), "{page}");
    }
}

fn overflowing_page_is_a_stop(app: &mut Settings<'_>, child: &str) -> bool {
    let control = app.need(child).id;
    let tree = app.tree();
    let area = tree.iter().find(|n| n.role == Role::ScrollArea && n.find(control).is_some()).unwrap();
    let content = app.need(&format!("{}-contents", area.test_id.as_ref().unwrap()));
    for (node, height) in [(area.id, 400.), (content.id, 900.)] {
        let bounds = Some(nd_ui::Rect::new(0., 0., 600., height));
        app.cx.backend_mut().set_probe(node, nd_ui::semantics::Probe { bounds, ..Default::default() });
    }
    app.cx.emit(area.id, nd_ui::Resized { width: 600., height: 400. });
    app.cx.run_until_idle();
    app.cx.focus_order(app.window.id()).contains(&area.id)
}

#[nd::test]
fn an_overflowing_page_with_controls_skips_the_scroll_area(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    app.offer_maintenance();
    app.page(Page::Power);
    assert!(!overflowing_page_is_a_stop(&mut app, "power.charge-limit"));
}

#[nd::test]
fn one_tab_from_the_sidebar_reaches_power_controls(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    app.offer_maintenance();
    app.page(Page::Power);
    let id = app.window.id();
    app.cx.blur(id);
    let mut press = |key: &'static str, expected: &str| {
        app.cx.dispatch_keystroke(id, &gpui::Keystroke::parse(key).unwrap());
        app.cx.run_until_idle();
        assert_eq!(app.cx.focused(id), Some(app.need(expected).id), "{key} to {expected}");
    };
    press("tab", "find");
    press("tab", "toggle-sidebar");
    press("tab", "pages-choice-power");
    press("down", &format!("pages-choice-{}", Page::Pointing.id()));
    press("tab", "power.charge-limit");
    press("shift-tab", "pages-choice-power");
    press("up", "pages-choice-printers");
    press("enter", "pages-choice-printers");
    press("down", "pages-choice-power");
    press("space", "pages-choice-power");
    press("tab", "power.charge-limit");
}

#[nd::test]
fn sidebar_activates_with_space_and_return_and_escape_closes_a_subpage(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    let id = app.window.id();
    assert!(app.cx.focus_id(id, "toggle-sidebar"));
    app.cx.dispatch_keystroke(id, &gpui::Keystroke::parse("tab").unwrap());
    app.cx.run_until_idle();
    app.need("keyboard-focus-ring");
    let focused = app.cx.focused(id).unwrap();
    let tree = app.tree();
    assert!(!tree.find(focused).unwrap().name.is_empty());
    app.cx.pointer_down(id);
    app.cx.run_until_idle();
    assert!(app.node("keyboard-focus-ring").is_none());
    for (key, page) in [("space", Page::Keyboard), ("enter", Page::Appearance)] {
        assert!(app.cx.focus_id(id, &format!("pages-choice-{}", page.id())));
        app.cx.dispatch_keystroke(id, &gpui::Keystroke::parse(key).unwrap());
        app.cx.run_until_idle();
        assert!(
            app.need("pages").iter().any(
                |row| row.selected == Some(true) && row.name == dwerg_settings_app::short_title(page, page.title())
            )
        );
    }
    app.page(Page::Keyboard);
    assert!(app.cx.focus_id(id, "shortcuts"));
    app.click("shortcuts");
    assert_eq!(app.cx.focused(id), Some(app.need("search-shortcuts").id));
    app.cx.dispatch_keystroke(id, &gpui::Keystroke::parse("escape").unwrap());
    app.cx.run_until_idle();
    assert_eq!(app.cx.focused(id), Some(app.need("shortcuts").id));
}

#[nd::test]
fn tab_and_shift_tab_walk_every_settings_page_in_reading_order(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "tiling.plugin = 'example.split'");
    app.pair_headphones();
    app.offer_maintenance();
    use dwerg_services::machine::bluetooth;
    use dwerg_services::machine::network::{ConnectionState, Device, DeviceKind, Snapshot};
    app.model.update(app.cx, |model, cx| {
        let mut adapter = model.machine().known().bluetooth.clone();
        adapter.looks = true;
        adapter.near.push(bluetooth::Device { path: "/speaker".into(), alias: "Speaker".into(), ..Default::default() });
        model.hear(News::Told(Told::Bluetooth(adapter)), cx);
        let wifi = Device {
            path: Default::default(),
            interface: "wlan0".into(),
            hw_address: String::new(),
            kind: DeviceKind::Wifi,
            state: ConnectionState::Disconnected,
            nm_state: 30,
            connection: None,
        };
        let snapshot = Snapshot { wifi_enabled: true, devices: vec![wifi], networks: Vec::new() };
        model.hear(News::Told(Told::Network(Some(snapshot))), cx);
    });
    app.cx.run_until_idle();
    for &page in PAGES.iter().flat_map(|(_, pages)| *pages) {
        app.page(page);
        walk_tabs(&mut app, page);
    }
}

fn walk_tabs(app: &mut Settings<'_>, page: Page) {
    let id = app.window.id();
    let mut skipped = Vec::new();
    let root = app.tree();
    let order = app.cx.focus_order(id);
    let mut last = None;
    let sidebar = app.need("pages-results");
    let choices = sidebar.iter().filter(|n| order.contains(&n.id)).map(|n| n.id).collect::<Vec<_>>();
    assert_eq!(choices, [app.need(&format!("pages-choice-{}", page.id())).id], "{page:?}");
    for node in root.iter().filter(|n| {
        n.enabled
            && sidebar.find(n.id).is_none()
            && nd_ui::semantics::part_owner(n.id).is_none()
            && matches!(
                n.role,
                Role::Button
                    | Role::TextField
                    | Role::Checkbox
                    | Role::Switch
                    | Role::Slider
                    | Role::RadioButton
                    | Role::PopUpButton
                    | Role::ComboBox
                    | Role::SegmentedControl
                    | Role::Incrementor
                    | Role::DatePicker
                    | Role::ColorWell
                    | Role::SearchBox
                    | Role::ListItem
            )
    }) {
        let Some(at) = order.iter().position(|&n| n == node.id) else {
            skipped.push(format!("{page:?} skips {} {:?} {}", node.kind, node.test_id, node.name));
            continue;
        };
        assert!(last.is_none_or(|before| before < at), "{page:?} out of order at {node:?}");
        last = Some(at);
    }
    app.cx.blur(id);
    let key = |name| gpui::Keystroke::parse(name).unwrap();
    for &expected in &order {
        app.cx.dispatch_keystroke(id, &key("tab"));
        assert_eq!(app.cx.focused(id), Some(expected), "{page:?}");
    }
    app.cx.blur(id);
    for &expected in order.iter().rev() {
        app.cx.dispatch_keystroke(id, &key("shift-tab"));
        assert_eq!(app.cx.focused(id), Some(expected), "{page:?}");
    }
    app.cx.run_until_idle();
    assert!(skipped.is_empty(), "{}", skipped.join("\n"));
}

#[nd::test]
fn every_setting_can_be_asked_for_by_its_key(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "tiling.plugin = 'example.split'\n[apps.\"org.example.Notes\"]\ngame = true\n");
    app.pair_headphones();
    app.offer_maintenance();
    for page in PAGES.iter().flat_map(|(_, pages)| *pages) {
        app.go_to(page.id());
        // This machine has no Wi-Fi to name it after.
        let title = if *page == Page::Network { "Network" } else { page.title() };
        assert!(
            app.text().contains(dwerg_settings_app::short_title(*page, title)) && app.marked().is_none(),
            "{page:?}"
        );
    }
    for record in working().filter(|record| record.about.level != Level::File) {
        app.go_to(&record.key);
        let selected = app.need("pages").iter().any(|node| {
            node.selected == Some(true)
                && node.name == dwerg_settings_app::short_title(record.about.page, record.about.page.title())
        });
        assert!(selected, "{} is on another page", record.key);
        if record.key.contains('*') {
            assert_eq!(app.marked(), None, "{} has no row without an app", record.key);
        } else {
            assert_eq!(app.marked().as_deref(), Some(&*record.key));
            app.need(&format!("{}-row", record.key));
        }
    }
    let key = "apps.\"org.example.Notes\".game";
    app.go_to(key);
    app.need(&format!("{key}-row"));
    app.go_to("no.such.setting");
    assert_eq!(app.marked().as_deref(), Some(key), "it stays where it is");
}

#[nd::test]
fn a_font_that_is_gone_stays_in_the_list_and_none_is_taken_while_the_file_is_broken(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "[fonts]\ninterface = \"Gone Sans 12\"\n");
    app.choose("fonts.interface");
    let gone = app.need("families").iter().find(|node| node.name == "Gone Sans").cloned();
    assert_eq!(gone.and_then(|node| node.selected), Some(true));
    app.pick_font("Other Black");
    assert!(app.need("select-font").enabled);
    let broken = "[fonts]\ninterface = \n";
    app.edit(broken);
    app.wait("it is broken", |app| app.node("broken").is_some());
    assert!(!app.need("select-font").enabled, "what is looked at stays, and waits");
    app.edit("[fonts]\n");
    app.wait("it is right again", |app| app.need("select-font").enabled);
}

#[nd::test]
fn what_has_no_common_row_says_what_is_wrong_too(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "[appearance]\nstyle = \"purple\"\n");
    assert!(app.text().contains("Line 2 of the file"), "{}", app.text());
    app.lock();
    let model = app.model.clone();
    for key in ["appearance.style", "appearance.accent", "appearance.icons"] {
        model.update(app.cx, |model, cx| model.set(key, Some("dark".into()), cx));
        app.wait("there is a way to try again", |app| app.node(&format!("{key}-retry")).is_some());
    }
    app.choose("appearance.icons");
    app.need("appearance.icons-retry");
    assert!(app.text().contains("Settings are locked."));
    app.unlock();
    model.update(app.cx, Model::look);
    app.cx.run_until_idle();
    assert!(!app.text().contains("Settings are locked."), "it can be written again");
}

#[nd::test]
fn pinned_apps_are_added_ordered_and_removed(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "dock.pinned = ['a.Files.desktop', 'gone']\n");
    app.page(Page::Bar);
    assert!(app.said("dock.pinned").contains("2 Apps"), "{}", app.said("dock.pinned"));
    app.click("dock.pinned");
    assert!(app.said("pin-1").contains("gone") && !app.text().contains("Not Installed"), "nothing is read yet");
    let program = |id: &str, name: &str| Program { id: id.into(), name: name.into(), class: id.into(), icon: None };
    let programs = vec![program("a.Files", "Files"), program("a.Mail", "Mail"), program("a.Web", "Web")];
    app.window.root().update(app.cx, |view, cx| view.offer_programs(programs, cx));
    app.cx.run_until_idle();
    assert_eq!(app.cx.focused(app.window.id()), Some(app.need("search-names").id));
    assert!(app.said("pin-0").contains("Files"), "{}", app.text());
    assert!(app.said("pin-1").contains("Not Installed"), "{}", app.text());
    assert!(app.node("add-pin-a.Files").is_none(), "it is pinned");
    app.type_in("search-names", "mail");
    assert!(app.node("add-pin-a.Web").is_none());
    app.click("add-pin-a.Mail");
    app.settle();
    assert_eq!(app.file(), "dock.pinned = ['a.Files.desktop', 'gone', \"a.Mail\"]\n");
    assert!(app.text().contains("No Results for “mail”"), "{}", app.text());
    let take = |id: &str| Pin::Take(id.into());
    app.act(&Pin::Up("a.Mail".into()));
    app.act(&take("gone"));
    app.act(&Pin::Down("a.Files".into()));
    app.act(&Pin::Up("a.Mail".into()));
    assert_eq!(app.file(), "dock.pinned = [\"a.Mail\", 'a.Files.desktop']\n");
    app.act(&take("a.Mail"));
    app.act(&take("a.Files"));
    assert_eq!(app.file(), "dock.pinned = []\n", "none is not the default");
}

#[nd::test]
fn the_bar_can_open_the_names_editor_and_name_a_later_workspace_first(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    app.go_to("workspace-names");
    app.name_workspace(2, "  Code  ");
    let names = |text: String| text.parse::<Table>().unwrap().get("workspaces")?.get("names").cloned();
    assert_eq!(names(app.file()), Some(Value::Array(vec!["".into(), "".into(), "Code".into()])));
    app.name_workspace(2, "");
    assert_eq!(names(app.file()), None);
}

#[nd::test]
fn each_workspace_has_a_field_for_its_name(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "[workspaces]\nnames = ['Web', 'Code', '', 'Mail']\n");
    app.page(Page::Workspaces);
    assert!(app.said("workspaces.names").contains("Web, Code, 3, Mail"), "{}", app.said("workspaces.names"));
    app.click("workspaces.names");
    assert!(app.node("workspace-name-8").is_some() && app.node("workspace-name-9").is_none());
    app.name_workspace(4, "Music");
    assert_eq!(app.file(), "[workspaces]\nnames = ['Web', 'Code', '', 'Mail', \"Music\"]\n");
    app.name_workspace(4, "");
    app.name_workspace(3, "");
    assert_eq!(app.file(), "[workspaces]\nnames = ['Web', 'Code']\n");
}

#[nd::test]
fn a_workspace_has_a_layout_while_there_is_a_fixed_number(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "[workspaces]\nnames = ['Web']\n");
    app.page(Page::Workspaces);
    assert!(app.node("workspaces.layout").is_none() && app.node("workspaces.pin").is_none(), "{}", app.text());
    app.edit(
        "[workspaces]\ncount = 3\nnames = ['Web']\n[[workspaces.layout]]\nworkspace = 3\nlayout = 'dwindle'\n\
         [[workspaces.layout]]\nworkspace = 3\nlayout = 'free'\n",
    );
    app.wait("the layouts count", |app| app.node("workspaces.layout").is_some());
    app.click("workspaces.layout");
    assert!(app.need("workspace-0-row").subtree_text().contains("Web") && app.node("workspace-3-row").is_none());
    assert_eq!(app.need("workspace-layout-2").value.as_deref(), Some("Split"), "the first one counts");
    for (at, index) in [(1, 3), (2, 1), (1, 2), (2, 0)] {
        let node = app.need(&format!("workspace-layout-{at}"));
        app.cx.emit(node.id, SelectChanged { index });
        app.settle();
    }
    let file = app.file();
    assert_eq!(file.matches("[[workspaces.layout]]").count(), 1, "{file}");
    assert!(file.contains("workspace = 2") && file.contains("layout = \"dwindle\""), "{file}");
    app.click("back");
    assert!(app.said("workspaces.layout").contains("1 Workspace"), "{}", app.said("workspaces.layout"));
}

#[nd::test]
fn tiles_are_hidden_and_ordered(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "quick-settings.tiles = ['wi-fi', 'window-layout', 'of-a-plugin']\n");
    app.page(Page::Bar);
    assert!(app.said("quick-settings.tiles").contains("2 Tiles"), "{}", app.said("quick-settings.tiles"));
    app.click("quick-settings.tiles");
    assert!(app.said("tile-of-a-plugin").contains("of-a-plugin"), "{}", app.text());
    assert!(!app.need("tile-wi-fi-up").enabled && !app.need("tile-of-a-plugin-down").enabled);
    assert!(!app.need("tile-wired-up").enabled, "it is hidden");
    app.click("tile-of-a-plugin-up");
    app.settle();
    assert_eq!(app.file(), "quick-settings.tiles = ['of-a-plugin', 'window-layout', 'wi-fi']\n");
    app.click("tile-dark-style");
    app.settle();
    assert_eq!(app.file(), "quick-settings.tiles = ['of-a-plugin', 'window-layout', 'wi-fi', \"dark-style\"]\n");
}

#[nd::test]
fn what_finds_results_is_ordered_and_turned_off(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "overview.providers = ['-a.Gone', '-a.Mail']\n");
    app.page(Page::Workspaces);
    assert!(app.said("overview.providers").contains("2 Off"), "{}", app.said("overview.providers"));
    app.click("overview.providers");
    app.cx.run_until_idle();
    let program = |id: &str, name: &str| Program { id: id.into(), name: name.into(), class: id.into(), icon: None };
    let programs = vec![program("a.Mail", "Mail"), program("a.Web", "Web")];
    let found = [("a.Mail", true), ("a.Lost", true), ("a.Web", false)].map(|(id, is_on)| (id.to_owned(), is_on));
    app.window.root().update(app.cx, |view, cx| {
        view.offer_programs(programs, cx);
        view.offer_providers(found.into(), cx);
    });
    app.cx.run_until_idle();
    assert!(app.said("provider-a.Mail").contains("Mail"), "{}", app.text());
    for gone in ["provider-a.Gone", "provider-a.Lost"] {
        assert!(app.node(gone).is_none(), "{gone} is not installed");
    }
    assert!(!app.need("provider-a.Mail-up").enabled && !app.need("provider-a.Web-down").enabled);
    app.click("provider-a.Web-up");
    app.settle();
    let list = |app: &Settings| {
        let file: Table = app.file().parse().unwrap();
        let list = file["overview"]["providers"].as_array().unwrap();
        list.iter().map(|id| id.as_str().unwrap()).collect::<Vec<_>>().join(" ")
    };
    // The one that lost its app is off and on as before, wherever it stands.
    assert_eq!(list(&app), "-a.Gone -a.Mail -a.Web a.Lost files");
    app.click("provider-a.Mail");
    app.settle();
    assert_eq!(list(&app), "-a.Gone a.Mail -a.Web a.Lost files");
}

#[nd::test]
fn items_of_the_bar_move_between_its_lists(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "[bar]\nleft = ['workspaces', 'mine']\n");
    app.page(Page::Bar);
    for (key, items) in [("bar.left", "Workspaces, mine"), ("bar.center", "Clock"), ("bar.hidden", "")] {
        assert!(app.need(key).name.contains(items), "{key} is {}", app.need(key).name);
    }
    assert!(app.node("bar.left-origin").is_some() && app.node("bar.center-origin").is_none());
    let to = |item: &str, to, before: Option<&str>| MoveItem {
        item: item.to_owned().into(),
        to,
        before: before.map(|before| before.to_owned().into()),
    };
    app.act(&to("clock", Some("bar.left"), Some("mine")));
    assert_eq!(app.file(), "[bar]\nleft = ['workspaces', \"clock\", 'mine']\ncenter = []\n");
    app.act(&to("workspaces", None, None));
    assert_eq!(app.file(), "[bar]\nleft = [\"clock\", 'mine']\ncenter = []\n");
    assert!(app.need("bar.hidden").subtree_text().contains("Workspaces"), "{}", app.text());
    app.act(&to("drives", Some("bar.center"), None));
    assert_eq!(app.file(), "[bar]\nleft = [\"clock\", 'mine']\ncenter = [\"drives\"]\n");
    app.search("top panel items left");
    app.click("bar.left");
    assert!(app.node("item-clock").is_some(), "its button opens the page");
}

#[nd::test]
fn the_edge_of_the_bar_is_a_picture(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    app.page(Page::Bar);
    app.click("bar.edge=bottom");
    app.settle();
    assert_eq!(app.file(), "[bar]\nedge = \"bottom\"\n");
}

#[nd::test]
fn accessibility_links_and_input_methods(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    for key in ["fonts.scale", "keyboard.repeat", "mouse.double-click"] {
        app.page(Page::Accessibility);
        app.click(&format!("access-{key}"));
        assert!(app.node(key).is_some(), "{key}");
    }
    app.page(Page::Keyboard);
    app.click("keyboard.layouts");
    let engines = dwerg_services::engines::Engines {
        framework: Some("IBus"),
        choices: vec![("ibus:anthy".into(), "Anthy".into())],
    };
    app.window.root().update(app.cx, |view, cx| view.offer_engines(engines, cx));
    app.cx.run_until_idle();
    assert!(app.text().contains("IBus is running"));
    app.click("engine-ibus:anthy");
    app.settle();
    assert!(app.file().contains("ibus:anthy"));
    app.click("engine-ibus:anthy");
    app.settle();
    assert!(!app.file().contains("ibus:anthy"));
}

#[nd::test]
fn layouts_are_added_ordered_and_removed(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "keyboard.layouts = ['es']\n");
    app.page(Page::Keyboard);
    assert!(app.said("keyboard.layouts").contains("Spanish"), "{}", app.said("keyboard.layouts"));
    assert!(app.node("keyboard.layout-per-window").is_none(), "there is one layout");
    app.click("keyboard.layouts");
    assert!(!app.need("add-layout").enabled);
    app.type_in("search-names", "us dvorak intl");
    app.add_layout("us(dvorak-intl)");
    app.settle();
    assert_eq!(app.file(), "keyboard.layouts = ['es', \"us(dvorak-intl)\"]\n");
    app.act(&MoveLayout(1, 0));
    assert_eq!(app.file(), "keyboard.layouts = [\"us(dvorak-intl)\", 'es']\n");
    for name in ["fr", "de"] {
        app.add_layout(name);
    }
    app.settle();
    assert!(app.node("layouts").is_none(), "XKB takes four");
    for _ in 0..3 {
        app.act(&RemoveLayout(0));
    }
    assert!(app.said("layout-0").contains("German"), "{}", app.text());
    app.act(&RemoveLayout(0));
    assert!(!app.file().contains("layouts"), "{}", app.file());
    // What the system has counts then, and stays when another one comes to it.
    assert!(app.said("layout-0").contains("English (US)"), "{}", app.text());
    app.add_layout("es");
    app.settle();
    assert!(app.file().contains("[\"us\", \"es\"]"), "{}", app.file());
}

#[nd::test]
fn options_are_found_and_one_of_a_kind_takes_the_place_of_another(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "[keyboard]\noptions = ['caps:escape', 'mine:own', 'compose:ralt']\n");
    app.page(Page::Keyboard);
    app.click("keyboard.options");
    assert_eq!(app.need("option-caps:escape").checked, Some(true));
    assert_eq!(app.need("option-mine:own").checked, Some(true));
    app.type_in("search-names", "caps backspace");
    assert!(app.node("option-caps:escape").is_none());
    app.click("option-caps:backspace");
    app.type_in("search-names", "compose");
    app.click("option-compose:rwin");
    app.settle();
    let wanted = ["mine:own", "compose:ralt", "caps:backspace", "compose:rwin"].map(Value::from);
    assert_eq!(app.file().parse::<Table>().unwrap()["keyboard"]["options"], Value::Array(wanted.into()));
    app.type_in("search-names", "no such thing");
    assert!(app.text().contains("No Results for “no such thing”"));
}

#[nd::test]
fn all_shortcuts_are_a_list_to_search(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    app.page(Page::Keyboard);
    assert!(app.node("keys.lock").is_none(), "they are not on the page of the keyboard");
    app.click("shortcuts");
    assert!(app.said("keys.lock").contains("Super+L"));
    for (text, key) in [("super+l", "keys.lock"), ("LOCK scr", "keys.lock"), ("page down", "keys.workspace-next")] {
        app.type_in("search-shortcuts", text);
        assert!(app.node(key).is_some(), "{text}: {}", app.text());
        assert!(app.node("keys.close").is_none() && app.node("add-command").is_none(), "{text}");
    }
    app.type_in("search-shortcuts", "zzz");
    assert!(app.text().contains("No Results for “zzz”"), "{}", app.text());
    app.type_in("search-shortcuts", "close");
    app.click("keys.close");
    app.click("back");
    assert!(app.node("keys.close").is_some() && app.node("keys.lock").is_none(), "it is the same list as before");
    app.click("back");
    assert!(app.node("keyboard.repeat").is_some());
    app.go_to("keys.lock");
    assert_eq!(app.marked().as_deref(), Some("keys.lock"));
    assert!(app.node("keys.lock").is_some() && app.node("keys.close").is_some());
}

#[nd::test]
fn a_shortcut_goes_from_one_to_another(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "# mine\n");
    app.go_to("keys.close");
    app.click("keys.close");
    app.type_in("typed-shortcut", "super+l");
    assert!(app.text().contains("“Lock Screen” has it, and loses it."), "{}", app.text());
    app.click("add-shortcut");
    app.settle();
    let table: Table = app.file().parse().unwrap();
    assert_eq!(table["keys"].to_string(), "{ close = [\"Alt+F4\", \"Super+l\"], lock = [] }");
    assert!(app.file().starts_with("# mine\n"));
    assert_eq!(app.need("shortcut-1").name, "Super+L");
    app.click("take-0");
    app.settle();
    assert!(app.node("shortcut-1").is_none());
    app.click("take-0");
    app.settle();
    assert!(app.node("no-shortcut").is_some());
    app.click("back");
    assert!(app.said("keys.lock").contains("None") && app.said("keys.close").contains("None"));
}

#[nd::test]
fn what_is_no_shortcut_is_not_added(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    app.go_to("keys.close");
    app.click("keys.close");
    for (text, wanted) in [("Super+Foo", "There is no key “Foo”."), ("q", "“Q” needs Super, Ctrl or Alt.")] {
        app.type_in("typed-shortcut", text);
        assert!(app.text().contains(wanted), "{}", app.text());
        assert!(!app.need("add-shortcut").enabled);
    }
    app.type_in("typed-shortcut", "");
    assert!(!app.need("add-shortcut").enabled);
}

/// The desktop gives it to the one that the user has set, as long as the other is as nobody touched it.
#[nd::test]
fn one_of_two_with_the_same_shortcut_says_who_has_it(cx: &mut TestApp) {
    let mut app = Settings::open(
        cx,
        "[keys]\nclose = [\"Super+L\"]\n[[keys.command]]\ncommand = \"foot\"\nshortcut = \"Super+a\"\n",
    );
    app.go_to("keys.lock");
    assert!(app.said("keys.lock").contains("“Close Window” has Super+L."), "{}", app.said("keys.lock"));
    assert!(app.said("keys.apps").contains("“foot” has Super+A."), "{}", app.said("keys.apps"));
    assert!(!app.said("keys.close").contains("has"));
    // Among tiles it is another one, and no conflict.
    assert!(!app.said("keys.tile-left").contains("has") && !app.said("keys.focus-left").contains("has"));
}

#[nd::test]
fn one_that_lost_its_shortcut_takes_it_from_nobody(cx: &mut TestApp) {
    let text = "[keys]\ntile-left = ['Super+Left']\n[[keys.command]]\nname = 'Foot'\ncommand = 'foot'\nshortcut = 'Super+Left'\n";
    let mut app = Settings::open(cx, text);
    app.go_to("keys.command");
    assert!(app.said("command-0").contains("has Super+Left."), "{}", app.said("command-0"));
    assert!(!app.said("keys.focus-left").contains("has"), "{}", app.said("keys.focus-left"));
    // Another name is no reason to take the shortcut from the one that has it.
    app.click("command-0");
    app.type_in("command-name", "Terminal");
    assert!(!app.text().contains("loses it"), "{}", app.text());
    app.click("keep-command");
    app.settle();
    assert_eq!(app.file(), text.replace("'Foot'", "\"Terminal\""));
}

#[nd::test]
fn an_open_program_stays_the_same_one_when_the_file_changes(cx: &mut TestApp) {
    let [one, two] = ["one", "two"].map(|name| format!("[[keys.command]]\ncommand = '{name}'\n"));
    let mut app = Settings::open(cx, &format!("{one}{two}"));
    app.go_to("keys.command");
    app.click("command-1");
    app.edit(&two);
    app.wait("the first one is gone", |this| this.programs() == 1);
    app.type_in("command-name", "Second");
    app.click("keep-command");
    app.settle();
    assert!(app.file().contains("'two'") && app.file().contains("Second"), "{}", app.file());
    assert_eq!(app.file().matches("[[keys.command]]").count(), 1, "{}", app.file());

    app.click("add-command");
    app.type_in("command-program", "three");
    app.edit(&format!("{one}{two}"));
    app.wait("there are two", |this| this.programs() == 2);
    app.click("keep-command");
    app.settle();
    assert_eq!(app.file().matches("[[keys.command]]").count(), 3, "{}", app.file());

    app.click("command-0");
    app.edit(&two);
    app.wait("it is gone", |this| this.programs() == 1);
    app.cx.run_until_idle();
    assert!(app.node("remove-command").is_none() && app.node("add-command").is_some());
}

#[nd::test]
fn a_program_gets_a_shortcut_and_loses_it(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    app.go_to("keys.command");
    app.click("add-command");
    assert!(!app.need("keep-command").enabled, "it has no program yet");
    app.type_in("command-name", "Terminal");
    app.type_in("command-program", "foot 'one");
    assert!(!app.need("keep-command").enabled, "a quote is open");
    app.type_in("command-program", "foot --maximized");
    app.type_in("typed-shortcut", "Super+Enter");
    app.click("find");
    app.need("search");
    app.click("keep-command");
    assert!(app.node("keep-command").is_none());
    app.settle();
    let commands = |app: &Settings<'_>| app.file().parse::<Table>().unwrap()["keys"]["command"].clone();
    let wanted = "name = 'Terminal'\nshortcut = 'Super+Return'\ncommand = 'foot --maximized'";
    assert_eq!(commands(&app), Value::Array(vec![Value::Table(wanted.parse().unwrap())]));
    assert!(app.said("command-0").contains("Super+Enter"), "{}", app.text());

    app.click("command-0");
    app.type_in("command-name", "");
    app.type_in("typed-shortcut", "Super+L");
    assert!(app.text().contains("“Lock Screen” has it, and loses it."), "{}", app.text());
    app.click("keep-command");
    app.settle();
    let wanted = "shortcut = 'Super+l'\ncommand = 'foot --maximized'";
    assert_eq!(commands(&app)[0], Value::Table(wanted.parse().unwrap()));
    assert!(app.said("keys.lock").contains("None"));

    app.click("command-0");
    app.click("remove-command");
    app.settle();
    assert!(!app.file().contains("command"), "{}", app.file());
    assert!(app.node("command-0").is_none() && app.node("add-command").is_some());
}

#[nd::test]
fn the_buttons_of_a_title_bar_are_put_in_order(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "# mine\n[windows]\nbuttons = 'minimise-close'\nbuttons-side = 'left'\n");
    app.page(Page::Windows);
    assert!(app.node("title-button-close").is_none(), "it is one of the sets");
    // An own list begins as what is there.
    app.pick("windows.buttons", 3);
    app.settle();
    let buttons = |app: &Settings<'_>| {
        let table: Table = app.file().parse().unwrap();
        table["windows"]["buttons"].to_string().replace(['[', ']', '"', '\''], "")
    };
    assert_eq!(buttons(&app), "close, minimise");
    assert!(!app.need("close-left").enabled && !app.need("minimise-right").enabled);
    assert!(!app.need("maximise-left").enabled, "it is not there");
    for (press, wanted) in [
        ("title-button-maximise", "close, minimise, maximise"),
        ("maximise-left", "close, maximise, minimise"),
        ("close-right", "maximise, close, minimise"),
        ("title-button-close", "maximise, minimise"),
    ] {
        app.click(press);
        app.settle();
        assert_eq!(buttons(&app), wanted, "{press}");
    }
    app.pick("windows.buttons", 0);
    app.settle();
    assert!(buttons(&app) == "close" && app.file().starts_with("# mine"), "{}", app.file());
}

#[nd::test]
fn a_rule_is_made_changed_moved_and_removed(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "# mine\n[[windows.rule]]\napp = 'foot' # small\nwidth = 700\n");
    app.go_to("windows.rule");
    assert!(app.said("rule-0").contains("Width 700 px"), "{}", app.said("rule-0"));
    assert!(!app.text().contains("Later rules take priority."));
    app.click("add-rule");
    app.type_in("rule-app", "org.example.*");
    assert!(!app.need("keep-rule").enabled, "it does nothing yet");
    app.pick("windows.rule.state", 1);
    app.pick("windows.rule.floating", 1);
    app.pick("windows.rule.workspace", 1);
    app.write("windows.rule.workspace-own", "3");
    app.click("find");
    app.need("search");
    app.click("keep-rule");
    assert!(app.node("keep-rule").is_none());
    app.settle();
    let new = "[[windows.rule]]\napp = \"org.example.*\"\n";
    assert!(app.file().starts_with("# mine\n[[windows.rule]]\napp = 'foot' # small\nwidth = 700\n"), "{}", app.file());
    assert!(app.file().contains(new), "{}", app.file());
    for said in ["Workspace 3", "Maximized", "Floating"] {
        assert!(app.said("rule-1").contains(said), "{said}: {}", app.said("rule-1"));
    }
    assert!(app.text().contains("Later rules take priority."));

    app.act(&MoveRule(1, 0));
    assert!(app.said("rule-1").contains("foot"), "{}", app.file());
    assert!(app.file().contains("app = 'foot' # small\nwidth = 700\n"), "{}", app.file());
    app.click("rule-1");
    app.pick("windows.rule.width", 1);
    assert_eq!(app.need("windows.rule.width-own").value.as_deref(), Some("700"), "it was picked before");
    app.type_in("rule-app", "");
    app.type_in("rule-title", "Mail");
    app.pick("windows.rule.width", 0);
    assert!(!app.need("keep-rule").enabled, "nothing is left of it");
    app.pick("windows.rule.on-top", 1);
    app.click("keep-rule");
    app.settle();
    assert!(app.said("rule-1").contains("Any App, “Mail”"), "{}", app.said("rule-1"));
    let table: Table = app.file().parse().unwrap();
    assert_eq!(table["windows"]["rule"][1], Value::Table("app = '*'\ntitle = 'Mail'\non-top = true".parse().unwrap()));

    app.act(&RemoveRule(0));
    app.click("rule-0");
    app.click("remove-rule");
    app.settle();
    assert!(!app.file().contains("rule") && app.node("rule-0").is_none(), "{}", app.file());
}

#[nd::test]
fn a_key_for_cider_is_typed_where_cider_is_installed(cx: &mut TestApp) {
    // Nobody answers there, so that no key gets into the keyring of whoever runs this.
    // SAFETY: nextest gives each test a process, and nothing in this one reads the environment yet.
    unsafe { std::env::set_var("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nowhere/bus") };
    let is_private = || dumpable_behavior().unwrap() == DumpableBehavior::NotDumpable;
    let mut app = Settings::open(cx, "");
    app.page(Page::Bar);
    assert!(app.node("cider-token").is_none() && !is_private());
    app.go_to("cider");
    assert!(app.node("cider-token").is_some(), "the shell has asked for it");
    assert!(!app.need("save-cider-token").enabled, "nothing is typed");
    assert!(is_private(), "before anything is typed");
    app.page(Page::Power);
    assert!(!is_private());
    let cider = Program { id: "sh.cider.Cider".into(), name: "Cider".into(), class: "cider".into(), icon: None };
    app.window.root().update(app.cx, |view, cx| view.offer_programs(vec![cider], cx));
    app.page(Page::Bar);
    app.type_in("cider-token", "made by hand");
    assert!(app.need("save-cider-token").enabled);
    assert!(!format!("{:?}", app.need("cider-token")).contains("made by hand"), "no other program is told");
    app.page(Page::Power);
    app.page(Page::Bar);
    assert!(!app.need("save-cider-token").enabled, "it went with its page");
    app.type_in("cider-token", "made by hand");
    app.click("save-cider-token");
    assert!(!app.need("save-cider-token").enabled && is_private(), "it is on its way");
    assert_eq!(app.file(), "", "no file has it");
    let window = app.window.id();
    assert!(!app.cx.request_close(window), "the key gets there first");
    assert!(app.cx.request_close(window), "the user does not want to wait");
}

#[nd::test]
fn a_rule_is_for_an_app_that_is_found_by_its_name(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "[[windows.rule]]\napp = 'jetbrains-idea'\nwidth = 700\n");
    let program = |id: &str, name: &str, class: &str| Program {
        id: id.into(),
        name: name.into(),
        class: class.into(),
        icon: None,
    };
    let programs = vec![program("idea", "IntelliJ IDEA", "jetbrains-idea"), program("foot", "Terminal", "foot")];
    app.go_to("windows.rule");
    app.window.root().update(app.cx, |view, cx| view.offer_programs(programs, cx));
    app.cx.run_until_idle();
    assert!(app.said("rule-0").contains("IntelliJ IDEA"), "{}", app.said("rule-0"));
    app.click("add-rule");
    assert!(app.node("choose-foot").is_none(), "nothing is typed");
    app.type_in("rule-app", "jetbrains-i");
    assert!(app.node("choose-idea").is_some(), "its windows are called that");
    app.type_in("rule-app", "intell");
    assert!(app.node("choose-idea").is_some() && app.node("choose-foot").is_none());
    app.click("choose-idea");
    assert_eq!(app.need("rule-app").value.as_deref(), Some("jetbrains-idea"));
    assert!(app.node("choose-idea").is_none(), "it is chosen");
    app.pick("windows.rule.state", 1);
    app.click("keep-rule");
    app.settle();
    assert_eq!(app.file().matches("jetbrains-idea").count(), 2, "{}", app.file());
}

#[nd::test]
fn an_open_rule_stays_the_same_one_when_the_file_changes(cx: &mut TestApp) {
    let [one, two] = ["one", "two"].map(|name| format!("[[windows.rule]]\napp = '{name}'\nwidth = 700\n"));
    let mut app = Settings::open(cx, &format!("{one}{two}"));
    app.go_to("windows.rule");
    app.click("rule-1");
    app.edit(&two);
    app.wait("the first one is gone", |this| this.model.read(this.cx).entries("windows.rule").len() == 1);
    app.pick("windows.rule.on-top", 1);
    app.click("keep-rule");
    app.settle();
    assert!(app.file().contains("'two'") && app.file().contains("on-top"), "{}", app.file());
    assert_eq!(app.file().matches("[[windows.rule]]").count(), 1, "{}", app.file());
    app.click("rule-0");
    app.edit("");
    app.wait("it is gone", |this| this.model.read(this.cx).entries("windows.rule").is_empty());
    app.cx.run_until_idle();
    assert!(app.node("remove-rule").is_none() && app.node("add-rule").is_some());
}

#[nd::test]
fn a_rule_that_is_read_before_it_is_told_to_be_written_is_settled(cx: &mut TestApp) {
    const KEY: &str = "windows.rule";
    let rule = |name: &str, more: &str| format!("[[windows.rule]]\napp = '{name}'\n{more}\n");
    let app = Settings::open(cx, &rule("one", "width = 700"));
    // Somebody else changes the same rule and adds one, of which the app has not heard when it writes.
    app.edit(&format!("{}{}", rule("one", "width = 800\nheight = 500"), rule("two", "")));
    app.model.update(app.cx, |model, cx| {
        let mut rules = model.entries(KEY);
        rules[0]["width"] = 900.into();
        model.set_entries(KEY, rules, cx);
    });
    let (mut read, mut written) = (None, None);
    let is_last = |news: &News| match news {
        News::Read { settings, .. } => settings.table()["windows"]["rule"][0]["width"].as_integer() == Some(900),
        _ => false,
    };
    for _ in 0..500 {
        while let Ok(news) = app.news.try_recv() {
            match news {
                News::Written { .. } => written = Some(news),
                News::Read { .. } if is_last(&news) => read = Some(news),
                _ => {}
            }
        }
        if read.is_some() && written.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let news = [read.expect("the file is read"), written.expect("the change is written")];
    app.model.update(app.cx, |model, cx| news.into_iter().for_each(|news| model.hear(news, cx)));
    let model = app.model.read(app.cx);
    assert!(model.is_settled(), "{}", app.file());
    let names: Vec<_> = model.entries(KEY).iter().map(|rule| rule["app"].as_str().unwrap().to_owned()).collect();
    assert_eq!(names, ["one", "two"], "{}", app.file());
    assert_eq!(model.entries(KEY)[0]["height"].as_integer(), Some(500));
}

#[nd::test]
fn sizes_are_read_in_percent(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    app.page(Page::Windows);
    assert_eq!(app.need("tiling.widths").value.as_deref(), Some("33.33%, 50%, 66.67%, 100%"));
}

#[nd::test]
fn plugins_open_from_apps_search_and_a_direct_request(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    app.page(Page::Apps);
    app.click("plugins");
    assert!(app.node("install-plugin").is_some());
    app.click("back");
    assert!(app.node("search-names").is_some());
    for term in ["plugins", "extensions", "install plugin"] {
        app.search(term);
        assert!(app.node("plugins-row").is_some());
        app.click("plugins");
        assert!(app.node("install-plugin").is_some());
        if term == "install plugin" {
            assert_eq!(app.marked().as_deref(), Some("install-plugin"));
        }
        app.click("back");
        assert!(app.node("plugins-row").is_some());
    }
    app.go_to("plugins");
    assert!(app.node("install-plugin").is_some());
}

#[nd::test]
fn live_activities_are_on_until_the_app_is_switched_off(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "[apps.\"org.example.Files\"]\ngame = true\n");
    app.page(Page::Apps);
    app.click("app-org.example.Files");
    let key = "apps.\"org.example.Files\".live";
    assert_eq!(app.need(key).role, Role::Switch);
    app.click(key);
    app.settle();
    assert!(app.file().contains("live = false"), "{}", app.file());
    app.click(key);
    app.settle();
    assert!(!app.file().contains("live = false"), "{}", app.file());
}

#[nd::test]
fn every_app_that_is_installed_can_be_set(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "[apps.\"org.example.Gone\"]\ngame = true\n");
    let program = |id: &str, name: &str| Program { id: id.into(), name: name.into(), class: id.into(), icon: None };
    let programs = vec![program("org.example.Files", "Files"), program("org.example.Paint", "Paint")];
    app.page(Page::Notifications);
    app.window.root().update(app.cx, |view, cx| view.offer_programs(programs, cx));
    app.cx.run_until_idle();
    let key = "apps.\"org.example.Paint\".notifications";
    assert!(app.said(key).contains("Paint") && app.node("apps.\"org.example.Gone\".notifications").is_some());
    app.type_in("search-names", "pai");
    assert!(app.node(key).is_some() && app.node("apps.\"org.example.Files\".notifications").is_none());
    let node = app.need(key);
    app.cx.emit(node.id, SelectChanged { index: 1 });
    app.settle();
    assert!(app.file().contains("[apps.\"org.example.Paint\"]"), "{}", app.file());

    app.page(Page::Apps);
    assert!(app.node("app-org.example.Files").is_some(), "what was looked for is gone with its page");
    let said = app.need("app-org.example.Paint-row").subtree_text();
    assert!(said.contains("Paint") && said.contains("Changed"), "{said}");
    app.type_in("search-names", "files");
    app.click("app-org.example.Files");
    app.click("back");
    assert!(app.node("app-org.example.Paint").is_none(), "the list is as it was");
    app.click("app-org.example.Files");
    app.page(Page::Notifications);
    assert!(app.node(key).is_some(), "what was looked for is of the other list");
    app.page(Page::Apps);

    app.cx.set_global(Chrome(Rc::new(Yes)));
    app.click("reset");
    app.settle();
    let file = app.file();
    assert!(!file.contains("notifications") && !file.contains("game"), "what it says is changed is reset: {file}");
    assert!(!app.text().contains("Changed") && app.node("app-org.example.Gone").is_none(), "{}", app.text());
    assert!(app.node("app-org.example.Paint").is_some());
}

#[nd::test]
fn the_battery_page_uses_only_readings_for_the_selected_period(cx: &mut TestApp) {
    use dwerg_settings_app::battery_data::{self, State};
    let mut app = Settings::open(cx, "");
    app.go_to("power");
    assert!(app.node("battery-period").is_none());
    let mut battery = battery_data::example();
    battery.charge_history.retain(|sample| sample.at < battery.now - 86_400);
    battery.rate_history.clear();
    app.model.update(app.cx, |model, cx| model.hear(News::Battery(Some(battery.clone())), cx));
    app.cx.run_until_idle();
    let text = app.text();
    for reading in ["9 hr 30 min remaining", "92% maximum capacity", "163"] {
        assert!(text.contains(reading), "{text}");
    }
    assert_eq!(text.matches("No readings for this period").count(), 2);
    app.pick("battery-period", 1);
    assert_eq!(app.text().matches("No readings for this period").count(), 1);
    battery.health = None;
    battery.cycles = None;
    battery.state = State::Charging;
    battery.seconds = Some(1200);
    app.model.update(app.cx, |model, cx| model.hear(News::Battery(Some(battery)), cx));
    app.cx.run_until_idle();
    let text = app.text();
    assert!(text.contains("20 min until full"), "{text}");
    assert!(!text.contains("Cycle Count") && !text.contains("maximum capacity"));
    app.model.update(app.cx, |model, cx| model.hear(News::Battery(None), cx));
    app.cx.run_until_idle();
    assert!(app.node("battery-period").is_none());
}

#[nd::test]
fn pointer_speed_scroll_distance_and_direction_are_independent(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    app.go_to("touchpad.speed");
    for device in ["mouse", "touchpad"] {
        assert!(app.said(&format!("{device}.speed")).contains("50%"));
        assert!(app.said(&format!("{device}.scroll-speed")).contains("100%"));
        app.need(&format!("{device}.acceleration"));
    }
    assert_eq!(app.need("touchpad.natural-scroll").checked, Some(true));
    assert_eq!(app.need("mouse.natural-scroll").checked, Some(false));
    app.click("mouse.natural-scroll");
    app.settle();
    assert_eq!(app.need("touchpad.natural-scroll").checked, Some(true));
    app.click("touchpad.natural-scroll");
    app.settle();
    assert_eq!(app.need("touchpad.natural-scroll").checked, Some(false));
    assert_eq!(app.need("mouse.natural-scroll").checked, Some(true));
    app.write("mouse.speed", "-0.52");
    app.settle();
    app.write("touchpad.scroll-speed", "1.35");
    app.settle();
    assert!(app.said("mouse.speed").contains("24%"));
    assert!(app.said("touchpad.speed").contains("50%"));
    assert!(app.said("mouse.scroll-speed").contains("100%"));
    assert!(app.said("touchpad.scroll-speed").contains("135%"));
}

#[nd::test]
fn an_exact_app_correction_can_be_set_and_removed(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "[apps.browser]\nscroll-speed = 1.1\n");
    let key = "apps.browser.touchpad-scroll-speed";
    app.go_to(key);
    app.pick(key, 1);
    app.settle();
    app.write(&format!("{key}-own"), "21");
    app.settle();
    let file: Table = app.file().parse().unwrap();
    assert_eq!(file["apps"]["browser"]["touchpad-scroll-speed"].as_float(), Some(0.21));
    app.pick(key, 0);
    app.settle();
    let file: Table = app.file().parse().unwrap();
    assert!(file["apps"]["browser"].get("touchpad-scroll-speed").is_none());
    assert_eq!(file["apps"]["browser"]["scroll-speed"].as_float(), Some(1.1));
}

#[nd::test]
fn the_swipe_help_tracks_the_layout_and_keeps_custom_bindings(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "tiling.layout = \"scrolling\"");
    app.page(Page::Pointing);
    assert!(app.text().contains("Swipe up with three fingers to switch workspaces."));
    let hint = "Swipe up or down to switch workspaces.";
    assert!(app.text().contains(hint));
    app.edit("tiling.layout = 'scrolling'\ngestures.three-vertical = 'none'\ngestures.four-vertical = 'overview'");
    app.wait("no vertical switch", |app| !app.text().contains(hint));
    app.edit("tiling.layout = 'scrolling'");
    app.wait("vertical switch restored", |app| app.text().contains(hint));
    let action = |app: &Settings<'_>, key: &str| app.model.read(app.cx).now(key).cloned();
    assert_eq!(action(&app, "gestures.three-horizontal"), Some("sideways".into()));
    assert_eq!(action(&app, "gestures.four-horizontal"), Some("overview".into()));
    app.edit("tiling.layout = \"scrolling\"\nworkspaces.scrolling-direction = \"horizontal\"");
    app.wait("horizontal defaults", |app| action(app, "gestures.three-vertical") == Some("overview".into()));
    app.edit("workspaces.free-direction = \"vertical\"\ngestures.three-vertical = \"none\"");
    app.wait("custom swipe", |app| action(app, "gestures.three-vertical") == Some("none".into()));
    assert_eq!(action(&app, "gestures.four-vertical"), Some("workspaces".into()));
}

#[nd::test]
fn about_loads_the_system_without_editing_settings(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "# untouched\n");
    app.go_to("about");
    app.wait("system details", |app| {
        nd::system::run_pending(app.cx);
        app.node("Windowing System").is_some()
    });
    assert!(app.need("Windowing System").name.contains("Wayland"));
    let text = app.text();
    for label in ["Dwerg", "Version", "Hardware", "Software"] {
        assert!(text.contains(label), "{label}");
    }
    assert_eq!(fs::read_to_string(&app.file).unwrap(), "# untouched\n");
}

#[nd::test]
fn the_screensaver_keeps_its_words_when_the_style_changes(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    app.page(Page::Screensaver);
    app.need("lock.on-screensaver");
    let field = app.need("power.screensaver-text");
    app.cx.emit(field.id, TextEditingEnded { text: "Hello, world!".into() });
    app.wait("banner text written", |app| app.file().contains("Hello, world!"));
    app.need("preview-saver");
    app.click("power.screensaver-style=clock");
    app.wait("clock hides text", |app| app.node("power.screensaver-text").is_none());
    assert!(app.file().contains("Hello, world!"));
    app.page(Page::Privacy);
    app.need("lock.on-screensaver");
}

#[nd::test]
fn the_screensaver_is_found_with_or_without_a_space(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    for text in ["screen saver", "screensaver"] {
        app.search(text);
        app.need("power.screensaver-style");
    }
}

#[nd::test]
fn resetting_the_screensaver_includes_its_lock_switch_only(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "lock.on-screensaver = true\npower.screen-off = 600\n");
    app.page(Page::Screensaver);
    app.cx.set_global(Chrome(Rc::new(Yes)));
    app.click("reset");
    app.wait("lock reset", |app| !app.file().contains("on-screensaver"));
    assert!(app.file().contains("screen-off = 600"));
}

#[nd::test]
fn a_saved_session_can_be_forgotten(cx: &mut TestApp) {
    let folder = tempfile::tempdir().unwrap();
    let kept = folder.path().join("last-settings.toml");
    let session = dwerg_settings::session_beside(&kept);
    fs::write(&session, "{}").unwrap();
    let mut app = Settings::open_with(cx, "", Some(kept));
    app.cx.set_global(Chrome(Rc::new(Yes)));
    app.page(Page::Privacy);
    app.need("session.restore");
    let is_said = |app: &mut Settings| app.need("forget-session-row").subtree_text().contains("Forgotten");
    // One that is not there is as good as forgotten.
    for _ in 0..2 {
        app.click("forget-session");
        app.wait("it is forgotten", is_said);
        assert!(!session.exists());
    }
    app.search("saved session");
    app.need("forget-session");
}

#[nd::test]
fn hot_corners_inherit_the_old_choice_and_override_it_individually(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "overview.hot-corner = 'bottom-right'\n");
    app.page(Page::Workspaces);
    assert_eq!(app.need("overview.top-left").value.as_deref(), Some("Off"));
    assert_eq!(app.need("overview.bottom-right").value.as_deref(), Some("Overview"));
    let node = app.need("overview.top-left");
    app.cx.emit(node.id, SelectChanged { index: 3 });
    app.wait("app grid assigned", |app| app.file().contains("apps"));
    assert_eq!(app.need("overview.top-left").value.as_deref(), Some("App Grid"));
    assert_eq!(app.need("overview.bottom-right").value.as_deref(), Some("Overview"));
}
