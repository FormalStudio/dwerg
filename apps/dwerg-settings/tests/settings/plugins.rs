//! The settings of the weather and the calendar on their pages, with a keyring of the test's own.

use std::{
    hash::{BuildHasher, Hasher, RandomState},
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
    thread,
};

use dwerg_services::{
    calendars::{Login, Password, Sources, Store},
    feeds::PERIOD,
    online::{Link, Way},
};

use super::*;

const ADDRESS: &str = "plugin-setting-links";
const SERVER: &str = "plugin-setting-accounts-server";
const USER: &str = "plugin-setting-accounts-user";
const PASSWORD: &str = "plugin-setting-accounts-password";

type Kept = Arc<Mutex<Vec<(String, Option<String>)>>>;

fn until(app: &mut Settings<'_>, what: &str, check: impl Fn(&mut Settings<'_>) -> bool) {
    app.wait(what, |app| {
        nd::system::run_pending(app.cx);
        app.cx.run_until_idle();
        check(app)
    });
}

/// Both plugins are installed and that of `id` is shown.
fn open<'a>(cx: &'a mut TestApp, id: &str) -> (Settings<'a>, Kept) {
    let mut app = Settings::open(cx, "");
    let root = app._folder.path().join("plugins");
    for name in ["calendar", "weather"] {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../plugins").join(name).canonicalize().unwrap();
        dwerg_plugin_api::install(&root, &path).unwrap();
    }
    let kept = Kept::default();
    let keeps = kept.clone();
    app.window.root().update(app.cx, |view, cx| {
        view.use_plugins(root, cx);
        let keyring: dwerg_settings_app::Keyring = Arc::new(move |login, password| {
            keeps.lock().unwrap().push((login.user.clone(), password.map(|password| password.to_string())));
            true
        });
        view.keep_passwords_with(keyring, cx);
    });
    app.page(Page::Plugins);
    let settings = format!("plugin-settings-{id}");
    until(&mut app, "the plugins are listed", |app| app.node(&settings).is_some());
    app.click(&settings);
    (app, kept)
}

fn chosen(app: &Settings<'_>, id: &str) -> Table {
    let file = app._folder.path().join("plugin-settings").join(format!("{id}.toml"));
    fs::read_to_string(file).unwrap_or_default().parse().unwrap()
}

/// Every control that `ids` names is reached with Tab in this order, and backwards with Shift and Tab.
fn walks(app: &mut Settings<'_>, ids: &[&str]) {
    let wanted: Vec<_> = ids.iter().map(|id| app.need(id).id).collect();
    let id = app.window.id();
    let count = app.cx.focus_order(id).len();
    for (key, wanted) in [("tab", wanted.clone()), ("shift-tab", wanted.iter().rev().copied().collect::<Vec<_>>())] {
        app.cx.blur(id);
        let mut seen = Vec::new();
        for _ in 0..count {
            app.cx.dispatch_keystroke(id, &gpui::Keystroke::parse(key).unwrap());
            seen.extend(app.cx.focused(id));
        }
        let found: Vec<_> = seen.into_iter().filter(|node| wanted.contains(node)).collect();
        assert_eq!(found, wanted, "{key} in {ids:?}");
    }
    app.cx.blur(id);
}

#[nd::test]
fn the_weather_has_its_places_and_units_on_its_page(cx: &mut TestApp) {
    let (mut app, _) = open(cx, "weather");
    let text = app.text();
    for part in ["World clock cities, current location, api.open-meteo.com", "Weather data by Open-Meteo.com"] {
        assert!(text.contains(part), "{part}\n{text}");
    }
    let ids = ["cities", "here", "units", "bar"].map(|id| format!("plugin-setting-{id}"));
    let ids: Vec<_> = ids.iter().map(String::as_str).collect();
    walks(&mut app, &[&["enable-plugin-weather"], &*ids, &["update-plugin-weather", "remove-plugin-weather"]].concat());
    assert_eq!(app.need(ids[0]).checked, Some(true));
    assert_eq!(app.need(ids[1]).checked, Some(false), "nobody is located who has not said so");
    app.click(ids[1]);
    // The page does not wait for the file.
    assert_eq!(app.need(ids[1]).checked, Some(true));
    app.pick(ids[2], 2);
    app.click(ids[3]);
    until(&mut app, "all three are in the file", |app| chosen(app, "weather").len() == 3);
    assert_eq!(chosen(&app, "weather"), "here = true\nunits = 'fahrenheit'\nbar = true".parse().unwrap());
    assert_eq!(app.need(ids[2]).value.as_deref(), Some("Fahrenheit"));
}

#[nd::test]
fn opening_the_calendar_does_not_focus_add_a_calendar(cx: &mut TestApp) {
    let (mut app, _) = open(cx, "calendar");
    let address = app.need("plugin-setting-links").id;
    assert_eq!(app.cx.focused(app.window.id()), None);
    assert!(!app.cx.backend().performed().contains(&(address, SemanticAction::ScrollIntoView)));
}

#[nd::test]
fn failed_plugin_choosers_report_the_error_at_the_button(cx: &mut TestApp) {
    let (mut app, _) = open(cx, "calendar");
    app.cx.set_global(dwerg_setup_ui::chooser::Helper(Box::new(|| std::process::Command::new("false"))));
    for (button, row) in [
        ("plugin-setting-files", "plugin-setting-files-row"),
        ("update-plugin-calendar", "plugin-files"),
        ("install-plugin", "install-plugin-row"),
    ] {
        if button == "install-plugin" {
            app.type_in(PASSWORD, "draft");
            app.page(Page::Plugins);
            until(&mut app, "plugins loaded", |a| a.need(button).enabled);
        }
        app.click(button);
        until(&mut app, row, |a| a.need(row).subtree_text().contains("Couldn’t open the file chooser"));
    }
}

#[nd::test]
fn the_calendar_clears_its_password_and_uses_the_helper_for_files_and_folders(cx: &mut TestApp) {
    let (mut app, _) = open(cx, "calendar");
    let opened = Rc::new(std::cell::Cell::new(0));
    let calls = opened.clone();
    app.cx.set_global(dwerg_setup_ui::chooser::Helper(Box::new(move || {
        calls.set(calls.get() + 1);
        std::process::Command::new("true")
    })));
    assert_eq!(dumpable_behavior().unwrap(), DumpableBehavior::NotDumpable);
    app.type_in(SERVER, "https://dav.example.org");
    app.type_in(USER, "mira");
    app.type_in(PASSWORD, "draft");
    assert!(app.need("add-plugin-setting-accounts").enabled);
    app.click("plugin-setting-files");
    until(&mut app, "calendar file", |_| opened.get() == 1);
    app.click("update-plugin-calendar");
    until(&mut app, "replacement folder", |_| opened.get() == 2);
    app.page(Page::Plugins);
    assert_eq!(dumpable_behavior().unwrap(), DumpableBehavior::NotDumpable);
    until(&mut app, "the plugin list has refreshed", |app| app.need("install-plugin").enabled);
    app.click("install-plugin");
    until(&mut app, "plugin folder", |_| opened.get() == 3);
    app.click("plugin-settings-calendar");
    assert!(!app.need("add-plugin-setting-accounts").enabled);
}

#[nd::test]
fn the_calendar_takes_addresses_and_accounts_and_no_file_has_the_password(cx: &mut TestApp) {
    let (mut app, kept) = open(cx, "calendar");
    let (link, account) = ("add-plugin-setting-links", "add-plugin-setting-accounts");
    let all =
        ["plugin-setting-reminders", "plugin-setting-lead", "plugin-setting-files", ADDRESS, SERVER, USER, PASSWORD];
    walks(&mut app, &all);
    assert!(!app.need(link).enabled && !app.need(account).enabled);
    app.type_in(ADDRESS, "ftp://example.org/a.ics");
    assert!(!app.need(link).enabled);
    app.type_in(ADDRESS, "example.org/private-7f3a/a.ics");
    assert!(app.need(link).enabled);
    app.type_in(SERVER, "https://dav.example.org");
    app.type_in(USER, "mira");
    assert!(!app.need(account).enabled, "there is no password");
    // One that no file has.
    let secret = format!("{:016x}", RandomState::new().build_hasher().finish());
    app.type_in(PASSWORD, &secret);
    walks(&mut app, &[&all[..4], &[link], &all[4..], &[account]].concat());

    app.click(link);
    until(&mut app, "the address is kept", |app| chosen(app, "calendar").contains_key("links"));
    until(&mut app, "the account can be added", |app| app.need(account).enabled);
    app.click(account);
    until(&mut app, "the account is kept", |app| chosen(app, "calendar").contains_key("accounts"));
    until(&mut app, "both are listed", |app| app.node("remove-plugin-setting-accounts-0").is_some());
    let wanted = "links = ['https://example.org/private-7f3a/a.ics']\naccounts = [{ url = 'https://dav.example.org', user = 'mira' }]";
    assert_eq!(chosen(&app, "calendar"), wanted.parse().unwrap());
    let text = app.text();
    assert!(text.contains("mira") && !text.contains("7f3a") && !text.contains(&secret), "{text}");
    for id in [ADDRESS, SERVER, USER, PASSWORD] {
        assert_eq!(app.need(id).value.unwrap_or_default(), "", "{id}");
    }

    let (link, account) = ("remove-plugin-setting-links-0", "remove-plugin-setting-accounts-0");
    until(&mut app, "the list can be changed", |app| app.need(account).enabled);
    walks(&mut app, &[all[2], link, ADDRESS, account, SERVER, USER, PASSWORD]);
    app.click(account);
    until(&mut app, "the account is gone", |app| app.node(account).is_none());
    until(&mut app, "the list can be changed again", |app| app.need(link).enabled);
    app.click(link);
    until(&mut app, "the address is gone", |app| app.node(link).is_none());
    until(&mut app, "both are out of the file", |app| {
        let of = chosen(app, "calendar");
        ["links", "accounts"].iter().all(|key| of[*key].as_array().is_some_and(Vec::is_empty))
    });
    assert_eq!(*kept.lock().unwrap(), [("mira".to_owned(), Some(secret)), ("mira".to_owned(), None)]);
}

/// A server that answers every request with this head, and its address.
fn server(head: &'static str) -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut reader = BufReader::new(stream.unwrap());
            let (mut line, mut length) = (String::new(), 0);
            while reader.read_line(&mut line).unwrap() > 2 {
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                line.clear();
            }
            // What is left unread would cut the answer off.
            reader.read_exact(&mut vec![0; length]).unwrap();
            let answer = format!("HTTP/1.1 {head}\r\nconnection: close\r\ncontent-length: 0\r\n\r\n");
            reader.get_mut().write_all(answer.as_bytes()).unwrap();
        }
    });
    address
}

#[nd::test]
fn an_account_whose_calendars_are_on_another_server_says_which(cx: &mut TestApp) {
    let (mut app, _) = open(cx, "calendar");
    let address = server("302 So\r\nlocation: https://p12.example.org/1234/principal/?key=5");
    let secret = format!("{:016x}", RandomState::new().build_hasher().finish());
    app.type_in(SERVER, &address);
    app.type_in(USER, "mira");
    app.type_in(PASSWORD, &secret);
    app.click("add-plugin-setting-accounts");
    let (row, line) = ("plugin-setting-accounts-0", "plugin-setting-accounts-0-elsewhere");
    until(&mut app, "the account is listed", |app| app.node(row).is_some());
    assert!(app.node(line).is_none());

    // What the shell does, while the page is open.
    let free = Way::from(Link { online: true, metered: false });
    let login = Login { url: address, user: "mira".into() };
    let mut sources = Sources { accounts: vec![login], ..Sources::default() };
    let cache = app._folder.path().join("plugin-cache");
    let mut store = Store::open(cache.join("calendar.json"));
    store.refresh(&sources, 0, &free, |_| Some(Password::new(secret.clone())));
    // Another plugin has the same account and was told so as well.
    fs::copy(cache.join("calendar.json"), cache.join("other.json")).unwrap();
    let is_ready = |app: &mut Settings<'_>| app.need("enable-plugin-calendar").enabled;
    until(&mut app, "the plugin can be turned on", is_ready);
    assert!(app.node(line).is_none(), "nobody asks for a plugin that is off");
    app.click("enable-plugin-calendar");
    until(&mut app, "the page says where", |app| app.node(line).is_some());
    let said = app.need(line);
    let wanted = "The calendars are on another server, so add this account again with p12.example.org as the server.";
    assert_eq!((said.role, &*said.name), (Role::Status, wanted));
    let text = app.text();
    assert!(text.contains(wanted), "it is there to read as well\n{text}");
    assert!(!text.contains("1234") && !text.contains("key=5") && !text.contains(&secret), "{text}");

    until(&mut app, "the plugin can be turned off", is_ready);
    app.click("enable-plugin-calendar");
    until(&mut app, "the line goes with the plugin", |app| app.node(line).is_none());
    until(&mut app, "the plugin can be turned on again", is_ready);
    app.click("enable-plugin-calendar");
    until(&mut app, "the page says it again", |app| app.node(line).is_some());

    // It is of that account and that plugin only, and goes with what the shell keeps of it.
    sources.accounts[0].user = "somebody".into();
    store.refresh(&sources, PERIOD, &free, |_| Some(Password::new(secret.clone())));
    until(&mut app, "the line is gone", |app| app.node(line).is_none());
    app.need(row);
}
