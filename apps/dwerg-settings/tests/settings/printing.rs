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
            PrintRequest::Read,
            PrintRequest::Default("Studio".into()),
            PrintRequest::Read,
            PrintRequest::Test("Studio".into()),
            PrintRequest::Read,
            PrintRequest::Remove("Studio".into()),
            PrintRequest::Read,
            PrintRequest::Add(office::nearby().remove(0)),
            PrintRequest::Read,
            PrintRequest::Add(Found::at("room.local").unwrap()),
            PrintRequest::Read,
        ]
    );
}

type Requests = Arc<Mutex<Vec<PrintRequest>>>;

fn printing(
    cx: &mut TestApp,
    fail: impl Fn(&PrintRequest, Option<&PrintRequest>) -> bool + Send + Sync + 'static,
) -> (Settings<'_>, Requests) {
    let mut app = Settings::open(cx, "");
    let requests = Requests::default();
    let log = requests.clone();
    app.window.root().update(app.cx, |view, cx| {
        view.offer_printing(
            move |request| {
                let mut log = log.lock().unwrap();
                let failed = fail(&request, log.last());
                log.push(request);
                if failed { Err(Error::NoReply) } else { Ok(office::printers()) }
            },
            office::nearby(),
            cx,
        );
    });
    app.page(Page::Printers);
    until(&mut app, "printers listed", |a| a.node("printer-Studio").is_some());
    (app, requests)
}

fn first_attempt(request: &PrintRequest, last: Option<&PrintRequest>) -> bool {
    *request != PrintRequest::Read && last != Some(request)
}

#[nd::test]
fn a_printer_address_with_credentials_is_private(cx: &mut TestApp) {
    let (mut app, _) = printing(cx, first_attempt);
    app.click("add-printer");
    app.type_in("printer-address", "ipp://me:password@office.local");
    assert_eq!(dumpable_behavior().unwrap(), DumpableBehavior::NotDumpable);
    assert!(!app.need("add-address").enabled);
    app.click("back");
    assert_eq!(dumpable_behavior().unwrap(), DumpableBehavior::Dumpable);
    app.click("add-printer");
    assert!(app.need("printer-address").value.unwrap_or_default().is_empty());
}

#[nd::test]
fn retry_repeats_the_original_printer_request(cx: &mut TestApp) {
    let (mut app, requests) = printing(cx, first_attempt);
    let typed = Found::at("room.local").unwrap();
    for (button, found) in [("add-address", typed), ("add-found-0", office::nearby().remove(0))] {
        app.click("add-printer");
        app.type_in("printer-address", "room.local");
        app.click(button);
        until(&mut app, "add failed", |a| a.node("retry-printing").is_some());
        app.type_in("printer-address", "other.local");
        assert!(app.need("print-error").subtree_text().contains(&found.uri));
        let count = requests.lock().unwrap().len();
        app.click("retry-printing");
        until(&mut app, "retry sent", |_| requests.lock().unwrap().len() > count);
        assert_eq!(requests.lock().unwrap()[count], PrintRequest::Add(found));
        until(&mut app, "back to printers", |a| a.node("add-printer").is_some());
    }
}

#[nd::test]
fn reopening_add_shows_the_address_that_try_again_uses(cx: &mut TestApp) {
    let (mut app, requests) = printing(cx, first_attempt);
    app.click("add-printer");
    app.type_in("printer-address", "room.local");
    app.click("add-address");
    until(&mut app, "add failed", |a| a.node("retry-printing").is_some());
    app.click("back");
    app.click("add-printer");
    let shown = app.need("printer-address").value.unwrap_or_default();
    assert_eq!(Found::at(&shown), Found::at("room.local"));
    app.click("retry-printing");
    until(&mut app, "back to printers", |a| a.node("add-printer").is_some());
    assert_eq!(requests.lock().unwrap()[2], PrintRequest::Add(Found::at(&shown).unwrap()));
}

#[nd::test]
fn a_failed_refresh_after_add_closes_the_form_and_retries_only_the_read(cx: &mut TestApp) {
    let (mut app, requests) =
        printing(cx, |request, last| *request == PrintRequest::Read && matches!(last, Some(PrintRequest::Add(_))));
    app.click("add-printer");
    app.type_in("printer-address", "room.local");
    app.click("add-address");
    until(&mut app, "refresh failed", |a| a.node("retry-printing").is_some());
    assert!(app.node("add-address").is_none());
    app.click("retry-printing");
    until(&mut app, "refreshed", |a| a.node("print-error").is_none() && a.node("add-printer").is_some());
    let add = PrintRequest::Add(Found::at("room.local").unwrap());
    assert_eq!(*requests.lock().unwrap(), [PrintRequest::Read, add, PrintRequest::Read, PrintRequest::Read]);
}

#[nd::test]
fn retry_warns_about_a_lost_test_reply_before_printing_again(cx: &mut TestApp) {
    let (mut app, requests) = printing(cx, first_attempt);
    app.click("printer-Studio");
    app.click("test-page");
    until(&mut app, "test failed", |a| a.node("retry-printing").is_some());
    assert!(app.need("print-error").subtree_text().contains("may already have been sent"));
    let test = PrintRequest::Test("Studio".into());
    assert_eq!(*requests.lock().unwrap(), [PrintRequest::Read, test.clone()]);
    app.click("retry-printing");
    until(&mut app, "test sent", |a| a.need("test-page").enabled && a.node("print-error").is_none());
    assert_eq!(*requests.lock().unwrap(), [PrintRequest::Read, test.clone(), test, PrintRequest::Read]);
}

#[nd::test]
fn retry_after_printing_only_refreshes_a_failed_read(cx: &mut TestApp) {
    let (mut app, requests) =
        printing(cx, |request, last| *request == PrintRequest::Read && matches!(last, Some(PrintRequest::Test(_))));
    app.click("printer-Studio");
    app.click("test-page");
    until(&mut app, "refresh failed", |a| a.node("retry-printing").is_some());
    app.click("retry-printing");
    until(&mut app, "refreshed", |a| a.need("test-page").enabled && a.node("print-error").is_none());
    let test = PrintRequest::Test("Studio".into());
    assert_eq!(*requests.lock().unwrap(), [PrintRequest::Read, test, PrintRequest::Read, PrintRequest::Read]);
}

#[nd::test]
fn retry_repeats_removal_on_the_same_queue(cx: &mut TestApp) {
    let (mut app, requests) = printing(cx, first_attempt);
    app.cx.set_global(Chrome(Rc::new(Yes)));
    app.click("printer-Studio");
    app.click("remove-printer");
    until(&mut app, "remove failed", |a| a.node("retry-printing").is_some());
    app.click("retry-printing");
    until(&mut app, "back to printers", |a| a.node("add-printer").is_some());
    let remove = PrintRequest::Remove("Studio".into());
    assert_eq!(*requests.lock().unwrap(), [PrintRequest::Read, remove.clone(), remove, PrintRequest::Read]);
}

fn failing_action(cx: &mut TestApp, error: Error) -> Settings<'_> {
    let mut app = Settings::open(cx, "");
    app.window.root().update(app.cx, |view, cx| {
        view.offer_printing(
            move |request| match request {
                PrintRequest::Read => Ok(office::printers()),
                _ => Err(error.clone()),
            },
            Vec::new(),
            cx,
        )
    });
    app.page(Page::Printers);
    until(&mut app, "printers listed", |a| a.node("printer-Studio").is_some());
    app
}

#[nd::test]
fn back_keeps_the_missing_cups_message_after_queue_actions(cx: &mut TestApp) {
    for action in ["make-default", "test-page", "remove-printer", "cancel-job-7"] {
        let mut app = failing_action(cx, Error::Missing);
        app.cx.set_global(Chrome(Rc::new(Yes)));
        app.click("printer-Studio");
        app.click(action);
        until(&mut app, "CUPS missing", |a| a.node("cups-missing").is_some());
        app.click("back");
        app.need("cups-missing");
        assert!(app.node("printer-Studio").is_none());
    }
}

#[nd::test]
fn a_refused_job_does_not_warn_about_printing_twice(cx: &mut TestApp) {
    let mut app = failing_action(cx, Error::Failed("Jobs are disabled.".into()));
    app.click("printer-Studio");
    app.click("test-page");
    until(&mut app, "refused", |a| a.node("print-error").is_some());
    let error = app.need("print-error").subtree_text();
    assert!(error.contains("Jobs are disabled."));
    assert!(!error.contains("may already have been sent"));
}

#[nd::test]
fn an_existing_printer_stays_on_the_add_page_without_a_retry(cx: &mut TestApp) {
    let mut app = failing_action(cx, Error::AlreadyAdded);
    app.click("add-printer");
    app.type_in("printer-address", "studio.local");
    app.click("add-address");
    until(&mut app, "duplicate", |a| a.node("print-error").is_some());
    assert!(app.need("print-error").subtree_text().contains("This printer is already added."));
    assert!(app.node("retry-printing").is_none());
    app.need("printer-address");
    app.click("back");
    app.need("printer-Studio");
    assert!(app.node("print-error").is_none());
}

#[nd::test]
fn a_failed_queue_action_cannot_be_retried_on_another_printer(cx: &mut TestApp) {
    let mut app = failing_action(cx, Error::Refused);
    app.click("printer-Studio");
    app.click("cancel-job-7");
    until(&mut app, "cancel failed", |a| a.node("retry-printing").is_some());
    app.click("back");
    app.click("printer-Photo");
    assert!(app.node("retry-printing").is_none());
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
    let attempts = Arc::new(Mutex::new(Vec::new()));
    let log = attempts.clone();
    app.window.root().update(app.cx, |view, cx| {
        view.offer_printing(
            move |request| match request {
                PrintRequest::Read => Ok(office::printers()),
                request => {
                    let mut log = log.lock().unwrap();
                    log.push(request);
                    if log.len() == 1 { Err(Error::Refused) } else { Ok(office::printers()) }
                }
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
    until(&mut app, "refreshed", |a| {
        a.node("print-error").is_none() && a.need("make-default").enabled && a.node("job-7").is_some()
    });
    assert_eq!(*attempts.lock().unwrap(), vec![PrintRequest::Default("Studio".into()); 2]);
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

fn app_files(app: &mut Settings<'_>) -> PathBuf {
    let root = app._folder.path().to_owned();
    office::applications(&root);
    app.window.root().update(app.cx, |view, cx| view.use_app_files(|key| variable(&root, key), cx));
    root
}

fn apps(app: &mut Settings<'_>, page: &str, control: &str) -> PathBuf {
    let root = app_files(app);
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

fn cold_open(cx: &mut TestApp, page: &str, field: &str, query: Option<&str>) {
    let mut app = Settings::open(cx, "");
    app_files(&mut app);
    if let Some(query) = query {
        app.search(query);
        app.click("open-apps");
    } else {
        app.go_to(page);
    }
    until(&mut app, "apps loaded", |a| a.node(field).is_some());
    assert_eq!(app.cx.focused(app.window.id()), Some(app.need(field).id));
}

#[nd::test]
fn cold_file_types_from_search(cx: &mut TestApp) {
    cold_open(cx, "other-file-types", "filter-types", Some("other file types"));
}

#[nd::test]
fn cold_startup_from_search(cx: &mut TestApp) {
    cold_open(cx, "add-startup", "filter-startup", Some("add a startup app"));
}

#[nd::test]
fn cold_file_types_from_link(cx: &mut TestApp) {
    cold_open(cx, "other-file-types", "filter-types", None);
}

#[nd::test]
fn cold_startup_from_link(cx: &mut TestApp) {
    cold_open(cx, "add-startup", "filter-startup", None);
}

#[nd::test]
fn loading_apps_does_not_take_focus_back_from_the_user(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "");
    app_files(&mut app);
    app.go_to("add-startup");
    let id = app.window.id();
    assert!(app.cx.focus_id(id, "back"));
    until(&mut app, "apps loaded", |a| a.node("filter-startup").is_some());
    assert_eq!(app.cx.focused(id), Some(app.need("back").id));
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
        assert_eq!(app.cx.focused(app.window.id()), Some(app.need(control).id));
    }
}
