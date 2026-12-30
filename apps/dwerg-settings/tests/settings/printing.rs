//! Printer controls and application associations in a private XDG tree.
#[path = "office.rs"]
mod office;

use super::*;
use dwerg_services::{
    apps::Session,
    default_apps::{DefaultApps, Places, Role as AppRole},
    printers::{Error, Found},
};
use dwerg_settings::Startups;
use dwerg_settings_app::PrintRequest;
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

fn until(app: &mut Settings<'_>, what: &str, check: impl Fn(&mut Settings<'_>) -> bool) {
    app.wait(what, |app| {
        nd::system::run_pending(app.cx);
        app.cx.run_until_idle();
        check(app)
    });
}

#[nd::test]
fn closing_a_printer_page_returns_to_the_button_that_opened_it(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    app.window.root().update(app.cx, |view, cx| {
        view.offer_printing(|_| Ok(office::printers()), office::nearby(), cx);
    });
    app.page(Page::Printers);
    until(&mut app, "printers listed", |a| a.node("printer-Studio").is_some());
    let id = app.window.id();
    for (from, key) in [("printer-Studio", "escape"), ("printer-Photo", "alt-left"), ("add-printer", "escape")] {
        assert!(app.cx.focus_id(id, from));
        app.click(from);
        if from == "add-printer" {
            assert_eq!(app.cx.focused(id), Some(app.need("printer-address").id));
        }
        app.cx.dispatch_keystroke(id, &gpui::Keystroke::parse(key).unwrap());
        app.cx.run_until_idle();
        assert_eq!(app.cx.focused(id), Some(app.need(from).id), "{from}");
    }
}

#[nd::test]
fn printers_show_warnings_and_only_offer_cancel_for_your_own_jobs(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    let requests = Arc::new(Mutex::new(Vec::new()));
    let record = requests.clone();
    let state = Mutex::new(office::printers());
    app.window.root().update(app.cx, |view, cx| {
        view.offer_printing(
            move |request| {
                record.lock().unwrap().push(request.clone());
                let mut state = state.lock().unwrap();
                match request {
                    PrintRequest::Default(name) => {
                        for printer in &mut state.printers {
                            printer.is_default = printer.name == name;
                        }
                    }
                    PrintRequest::Cancel(id) => state.jobs.retain(|job| job.id != id),
                    PrintRequest::Remove(name) => state.printers.retain(|printer| printer.name != name),
                    _ => {}
                }
                Ok(state.clone())
            },
            office::nearby(),
            cx,
        )
    });
    app.page(Page::Printers);
    until(&mut app, "printers listed", |a| a.node("printer-Studio").is_some());
    assert!(app.said("printer-Photo").contains("Default"));
    assert!(app.said("printer-Photo").contains("Out of paper"));
    assert!(app.said("printer-Studio").contains("Ink or toner low"));
    app.click("printer-Studio");
    assert!(app.node("cancel-job-8").is_none());
    app.click("cancel-job-7");
    until(&mut app, "job cancelled", |a| a.node("job-7").is_none());
    app.click("make-default");
    until(&mut app, "default changed", |a| a.node("make-default").is_none());
    app.click("test-page");
    until(&mut app, "test page printed", |a| a.need("test-page").enabled);
    app.cx.set_global(Chrome(Rc::new(Yes)));
    app.click("remove-printer");
    until(&mut app, "queue removed", |a| a.node("printer-Photo").is_some());
    assert!(app.node("printer-Studio").is_none());
    app.click("add-printer");
    app.click("add-found-0");
    until(&mut app, "discovered printer added", |a| a.node("add-printer").is_some());
    app.click("add-printer");
    app.type_in("printer-address", "not a host");
    assert!(!app.need("add-address").enabled);
    app.type_in("printer-address", "room.local");
    app.click("add-address");
    until(&mut app, "printer added by address", |a| a.node("add-printer").is_some());
    assert_eq!(
        *requests.lock().unwrap(),
        [
            PrintRequest::Read,
            PrintRequest::Cancel(7),
            PrintRequest::Default("Studio".into()),
            PrintRequest::Test("Studio".into()),
            PrintRequest::Remove("Studio".into()),
            PrintRequest::Add(office::nearby().remove(0)),
            PrintRequest::Add(Found::at("room.local").unwrap()),
        ]
    );
}

#[nd::test]
fn a_failed_add_leaves_an_empty_list_with_a_way_to_try_again(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    app.window.root().update(app.cx, |view, cx| {
        view.offer_printing(
            |request| match request {
                PrintRequest::Read => {
                    let mut state = office::printers();
                    state.printers.clear();
                    Ok(state)
                }
                _ => Err(Error::Refused),
            },
            office::nearby(),
            cx,
        )
    });
    app.go_to("printers");
    until(&mut app, "no printers", |a| a.node("add-printer").is_some());
    app.click("add-printer");
    app.click("add-found-0");
    until(&mut app, "denied", |a| a.node("print-error").is_some());
    if app.node("add-found-0").is_some() {
        app.click("back");
    }
    app.need("no-printers");
    app.need("add-printer");
}

#[nd::test]
fn missing_cups_has_no_actions_and_a_refusal_keeps_the_queue(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    app.window.root().update(app.cx, |view, cx| view.offer_printing(|_| Err(Error::Missing), Vec::new(), cx));
    app.go_to("printers");
    until(&mut app, "missing CUPS", |a| a.node("cups-missing").is_some());
    assert!(app.node("add-printer").is_none());
    app.window.root().update(app.cx, |view, cx| {
        view.offer_printing(
            |request| match request {
                PrintRequest::Read => Ok(office::printers()),
                _ => Err(Error::Refused),
            },
            Vec::new(),
            cx,
        )
    });
    until(&mut app, "CUPS available", |a| a.node("printer-Studio").is_some());
    app.click("printer-Studio");
    app.click("make-default");
    until(&mut app, "denied", |a| a.node("print-error").is_some());
    assert!(app.need("make-default").enabled);
    assert_eq!(app.need("retry-printing").name, "Try Again");
    app.click("retry-printing");
    until(&mut app, "refreshed", |a| a.node("print-error").is_none() && a.node("job-7").is_some());
}

fn variable(root: &Path, key: &str) -> Option<String> {
    let subdir = match key {
        "XDG_DATA_HOME" => "share",
        "XDG_CONFIG_HOME" => "",
        "XDG_CONFIG_DIRS" => "system",
        "XDG_DATA_DIRS" => "data",
        _ => return None,
    };
    Some(root.join(subdir).display().to_string())
}

fn apps(app: &mut Settings<'_>, page: &str, control: &str) -> PathBuf {
    let root = app._folder.path().to_owned();
    office::applications(&root);
    app.window.root().update(app.cx, |view, cx| view.use_app_files(|key| variable(&root, key), cx));
    app.page(Page::Apps);
    app.need("search-names");
    app.click(page);
    until(app, "lists read", |a| a.node(control).is_some());
    root
}

#[nd::test]
fn terminal_from_the_users_list_can_lack_a_category(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    let root = app._folder.path();
    std::fs::create_dir_all(root.join("share/applications")).unwrap();
    std::fs::write(
        root.join("share/applications/Custom.desktop"),
        "[Desktop Entry]\nType=Application\nName=Custom\nExec=true\n",
    )
    .unwrap();
    std::fs::write(root.join("xdg-terminals.list"), "Custom.desktop\n").unwrap();
    apps(&mut app, "default-apps", "default-web");
    assert_eq!(app.need("default-terminal").value.as_deref(), Some("Custom"));
    app.pick("default-terminal", 0);
    until(&mut app, "terminal changed", |a| a.need("default-terminal").value.as_deref() == Some("Console"));
}

#[nd::test]
fn defaults_survive_a_reread_and_can_be_reset_one_type_at_a_time(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "[apps.Web]\ngame=true");
    let root = apps(&mut app, "default-apps", "default-web");
    let read = || DefaultApps::read(Places::new(|key| variable(&root, key)), &Session::default());
    for (role, name) in [
        (AppRole::Mail, "mail"),
        (AppRole::Calendar, "calendar"),
        (AppRole::Music, "music"),
        (AppRole::Video, "video"),
        (AppRole::Photos, "photos"),
        (AppRole::Text, "text"),
        (AppRole::Files, "files"),
        (AppRole::Terminal, "terminal"),
    ] {
        let id = format!("default-{name}");
        app.pick(&id, 1);
        until(&mut app, name, |a| a.need(&id).enabled && a.need(&id).value.as_deref() == Some("Zeta"));
        assert_eq!(read().app(role).unwrap().id, "Zeta");
    }
    app.pick("default-web", 1);
    until(&mut app, "web changed", |a| {
        a.need("default-web").enabled && a.need("default-web").value.as_deref() == Some("Web")
    });
    assert_eq!(read().app(AppRole::Web).unwrap().id, "Web");
    app.click("other-types");
    app.type_in("filter-types", "https");
    app.need("type-x-scheme-handler/https");
    assert!(app.node("type-text/html").is_none());
    app.type_in("filter-types", "text/html");
    app.pick("type-text/html", 0);
    until(&mut app, "HTML changed", |a| a.need("type-text/html").enabled);
    assert_eq!(read().app_of_type("text/html").unwrap().id, "Browser");
    app.click("back");
    app.need("default-web");
    app.click("back");
    app.click("app-Web");
    app.click("reset-x-scheme-handler/https");
    until(&mut app, "reset one scheme", |a| a.node("reset-x-scheme-handler/https").is_none());
    assert_eq!(read().app(AppRole::Web).unwrap().id, "Browser");
    assert_eq!(read().app_of_type("x-scheme-handler/http").unwrap().id, "Web");
}

#[nd::test]
fn startup_switch_add_and_remove_change_the_session_files(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    let root = apps(&mut app, "startup-apps", "startup-Calendar");
    let entries = Startups::new(|key| variable(&root, key).map(Into::into)).unwrap();
    for on in [true, false] {
        app.click("startup-Calendar");
        until(&mut app, "session switch", |a| {
            a.need("startup-Calendar").enabled && a.need("startup-Calendar").checked == Some(on)
        });
        assert_eq!(entries.all().iter().find(|it| it.id == "Calendar").unwrap().on, on);
    }
    app.click("add-startup");
    assert!(app.node("start-Mail").is_none());
    app.type_in("filter-startup", "music");
    assert!(app.node("start-Web").is_none());
    app.click("start-Music");
    until(&mut app, "added to session", |a| a.node("startup-Music").is_some());
    assert_eq!(entries.all().len(), 3);
    app.click("remove-startup-Music");
    until(&mut app, "removed", |a| a.node("startup-Music").is_none());
    assert_eq!(entries.all().len(), 2);
}

#[nd::test]
fn installed_plugins_have_switches_and_settings_on_their_own_page(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    let root = app._folder.path().join("plugins");
    for id in ["balanced", "greeting"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins").join(id).canonicalize().unwrap();
        dwerg_plugin_api::install(&root, &path).unwrap();
    }
    app.window.root().update(app.cx, |view, cx| view.use_plugins(root.clone(), cx));
    let id = app.window.id();
    app.page(Page::Apps);
    for control in ["plugins", "plugin-settings-balanced"] {
        until(&mut app, control, |a| a.node(control).is_some());
        assert!(app.cx.focus_id(id, control));
        app.click(control);
    }
    for control in ["plugin-settings-balanced", "plugins"] {
        app.click("back");
        assert_eq!(app.cx.focused(id), Some(app.need(control).id));
    }
    app.page(Page::Plugins);
    until(&mut app, "local plugins", |a| a.node("enable-plugin-balanced").is_some());
    app.click("enable-plugin-balanced");
    until(&mut app, "enabled", |a| a.need("enable-plugin-balanced").checked == Some(true));
    assert!(dwerg_plugin_api::read(&root, "balanced").unwrap().enabled);
    app.click("plugin-settings-balanced");
    app.pick("tiling.plugin", 1);
    app.settle();
    assert!(app.file().contains("balanced"));
    app.click("back");
    until(&mut app, "list ready", |a| a.need("enable-plugin-greeting").enabled);
    app.click("plugin-settings-greeting");
    assert!(app.node("tiling.plugin").is_none());
    app.click("enable-plugin-greeting");
    until(&mut app, "panel plugin enabled", |a| a.need("enable-plugin-greeting").checked == Some(true));
    assert!(dwerg_plugin_api::read(&root, "greeting").unwrap().enabled);
    app.search("greeting");
    app.need("plugins-row");
}

#[nd::test]
fn review_back_from_start_at_login_after_adding_returns_to_apps(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    apps(&mut app, "startup-apps", "startup-Calendar");
    app.click("add-startup");
    app.click("start-Music");
    until(&mut app, "added to session", |a| a.node("startup-Music").is_some());
    app.click("back");
    app.need("startup-apps");
    app.need("search-names");
    let id = app.window.id();
    assert!(app.cx.focus_id(id, "default-apps"));
    app.click("default-apps");
    app.need("default-web");
    app.click("back");
    assert_eq!(app.cx.focused(id), Some(app.need("default-apps").id));
}

#[nd::test]
fn review_search_for_start_at_login_opens_the_list(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    apps(&mut app, "startup-apps", "startup-Calendar");
    app.page(Page::Appearance);
    app.search("start at login");
    app.click("open-apps");
    app.need("add-startup");
}

#[nd::test]
fn review_search_for_default_apps_opens_the_list(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    apps(&mut app, "default-apps", "default-web");
    app.page(Page::Appearance);
    app.search("default applications");
    app.click("open-apps");
    app.need("default-web");
}

#[nd::test]
fn review_file_types_of_an_app_do_not_push_its_own_settings_down(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "[apps.Browser]\nprivate=true");
    let root = app._folder.path().to_owned();
    office::applications(&root);
    let types: String = (0..42).map(|i| format!("image/x-review-{i};")).collect();
    fs::write(
        root.join("share/applications/Browser.desktop"),
        format!("[Desktop Entry]\nType=Application\nName=Browser\nExec=true\nMimeType={types}\n"),
    )
    .unwrap();
    app.window.root().update(app.cx, |view, cx| view.use_app_files(|key| variable(&root, key), cx));
    app.page(Page::Apps);
    app.need("app-Browser");
    app.click("app-Browser");
    until(&mut app, "types read", |a| a.node("default-image/x-review-0-row").is_some());
    let ids: Vec<_> = app.tree().iter().filter_map(|n| n.test_id.clone()).collect();
    let own = ids.iter().position(|id| id == "apps.Browser.private-row").unwrap();
    let above = ids[..own].iter().filter(|id| id.starts_with("default-") && id.ends_with("-row")).count();
    assert_eq!(above, 0, "file type rows above the app's own settings");
    let types = |app: &mut Settings<'_>| {
        app.tree()
            .iter()
            .filter(|n| n.test_id.as_ref().is_some_and(|id| id.starts_with("default-") && id.ends_with("-row")))
            .count()
    };
    assert_eq!(types(&mut app), 4);
    app.click("all-app-types");
    assert_eq!(types(&mut app), 42);
    app.click("all-app-types");
    assert_eq!(types(&mut app), 4);
}

#[nd::test]
fn the_app_lists_open_directly_and_follow_the_tab_order(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    apps(&mut app, "default-apps", "default-web");
    for (page, control) in [("default-apps", "default-web"), ("startup-apps", "add-startup")] {
        app.go_to(page);
        app.need(control);
        walk_tabs(&mut app, Page::Apps);
    }
    for (query, control) in [("other file types", "filter-types"), ("add a startup app", "filter-startup")] {
        app.search(query);
        app.click("open-apps");
        app.need(control);
    }
}
