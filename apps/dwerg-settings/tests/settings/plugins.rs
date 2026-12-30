//! The settings of the weather and the calendar on their pages, with a keyring of the test's own.

use std::sync::{Arc, Mutex};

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
    app.type_in(PASSWORD, "app-password");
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
    assert!(text.contains("mira") && !text.contains("7f3a") && !text.contains("app-password"), "{text}");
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
    assert_eq!(
        *kept.lock().unwrap(),
        [("mira".to_owned(), Some("app-password".to_owned())), ("mira".to_owned(), None)]
    );
}
