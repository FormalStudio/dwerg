//! The portal answers the freshly executed chooser before OpenFile returns, on a handle of its own.

#![allow(clippy::unwrap_used, reason = "a missing bus or chooser ends the test")]

#[allow(dead_code, reason = "the chooser opens its own connection")]
#[path = "../../../../crates/dwerg-setup/tests/daemon/mod.rs"]
mod daemon;

use std::{
    collections::{HashMap, VecDeque},
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

use async_io::block_on;
use dwerg_setup_ui::{
    chooser::Helper,
    user_form::{Input, UserForm},
    wifi_join::Form,
};
use nd::{
    prelude::*,
    test::{TestApp, by_test_id, click},
};
use rustix::process::{DumpableBehavior, dumpable_behavior, set_dumpable_behavior};
use zbus::{
    Connection,
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const DESKTOP: &str = "/org/freedesktop/portal/desktop";
const REQUEST: &str = "org.freedesktop.portal.Request";

struct Portal {
    waiting: mpsc::Sender<String>,
    answers: VecDeque<String>,
}

#[zbus::interface(name = "org.freedesktop.portal.FileChooser")]
impl Portal {
    async fn open_file(
        &mut self,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(connection)] bus: &Connection,
        parent: &str,
        title: &str,
        options: HashMap<String, OwnedValue>,
    ) -> OwnedObjectPath {
        let answer = self.answers.pop_front();
        let parent = answer.as_deref().unwrap_or(parent);
        let directory = options["directory"].downcast_ref::<bool>().unwrap();
        assert_eq!(directory, title == "Choose Wallpaper Folder");
        assert_eq!(options.contains_key("filters"), title == "Choose Picture");
        assert!(matches!(title, "Choose Picture" | "CA Certificate File" | "Choose Wallpaper Folder"));
        let handle = "/org/freedesktop/portal/desktop/request/other";
        if parent == "waiting" {
            self.waiting.send(header.sender().unwrap().to_string()).unwrap();
        } else if parent == "gone" {
            bus.release_name(PORTAL).await.unwrap();
        } else {
            let code = match parent {
                "cancel" => 1u32,
                "refused" => 2,
                _ => 0,
            };
            let uris: Vec<_> = parent.split(',').collect();
            let body = (code, HashMap::from([("uris", Value::from(uris))]));
            bus.emit_signal(None::<&str>, handle, REQUEST, "Response", &body).await.unwrap();
        }
        handle.try_into().unwrap()
    }
}

#[test]
fn the_private_editor_gets_one_local_file_or_a_silent_cancel_or_an_error() {
    let daemon = daemon::Bus::start();
    let (send, received) = mpsc::channel();
    set_dumpable_behavior(DumpableBehavior::NotDumpable).unwrap();
    let start = |parent: &str| {
        Command::new(env!("CARGO_BIN_EXE_dwerg-settings"))
            .args(["--choose-file", parent, "file", "Choose Picture", "Choose", "png"])
            .env("DBUS_SESSION_BUS_ADDRESS", daemon.address())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let choose = |parent: &str| {
        let mut child = start(parent);
        let _keep_open = child.stdin.take().unwrap();
        let result = child.wait_with_output().unwrap();
        assert_eq!(dumpable_behavior().unwrap(), DumpableBehavior::NotDumpable);
        result
    };
    assert!(!choose("missing").status.success());
    let portal = Portal { waiting: send, answers: VecDeque::new() };
    let builder = daemon.builder().name(PORTAL).unwrap().serve_at(DESKTOP, portal).unwrap();
    let _portal = block_on(builder.build()).unwrap();
    let file = choose("file:///a%20b.png");
    assert!(file.status.success());
    assert_eq!(file.stdout, b"/a b.png");
    let cancel = choose("cancel");
    assert!(cancel.status.success() && cancel.stdout.is_empty() && cancel.stderr.is_empty());
    let invalid = choose("file:///private-name?private-token");
    assert!(!invalid.status.success());
    assert_eq!(invalid.stderr, b"file chooser: expected a local file\n");
    let mut child = start("waiting");
    received.recv_timeout(Duration::from_secs(10)).unwrap();
    drop(child.stdin.take());
    assert!(!child.wait().unwrap().success());
    for wrong in ["refused", "file://host/a", "file:///a,file:///b", "file:a", "https://a/b", "gone"] {
        let failed = choose(wrong);
        assert!(!failed.status.success(), "{wrong}");
        let reason = String::from_utf8(failed.stderr).unwrap();
        assert!(reason.starts_with("file chooser: "), "{reason}");
        if wrong.starts_with("file:") || wrong.starts_with("https:") {
            assert!(!reason.contains(wrong), "{reason}");
        }
    }
}

fn pump(cx: &mut TestApp, mut ready: impl FnMut(&mut TestApp) -> bool) {
    let end = Instant::now() + Duration::from_secs(15);
    while !ready(cx) {
        assert!(Instant::now() < end, "the chooser never answered");
        assert_eq!(dumpable_behavior().unwrap(), DumpableBehavior::NotDumpable);
        nd::system::run_pending(cx);
        cx.run_until_idle();
        std::thread::yield_now();
    }
}

fn helper(cx: &mut TestApp, daemon: &daemon::Bus) {
    let address = daemon.address().to_owned();
    cx.set_global(Helper(Box::new(move || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_dwerg-settings"));
        command.env("DBUS_SESSION_BUS_ADDRESS", &address);
        command
    })));
}

struct Editor(Entity<UserForm>);

impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.0.update(cx, |form, cx| form.view(false, cx))
    }
}

#[nd::test]
fn the_form_receives_a_picture_keeps_it_on_cancel_and_closes_a_waiting_helper(cx: &mut TestApp) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("chosen picture.png");
    image::RgbaImage::new(4, 4).save(&file).unwrap();
    let daemon = daemon::Bus::start();
    let (waiting, received) = mpsc::channel();
    let uri = url::Url::from_file_path(&file).unwrap().to_string();
    let portal = Portal { waiting, answers: [uri, "cancel".into(), "waiting".into(), "waiting".into()].into() };
    let builder = daemon.builder().name(PORTAL).unwrap().serve_at(DESKTOP, portal).unwrap();
    let service = block_on(builder.build()).unwrap();
    set_dumpable_behavior(DumpableBehavior::NotDumpable).unwrap();
    helper(cx, &daemon);
    let form = UserForm::add(&[], cx);
    let window = cx.open_window_with(WindowOptions::main("editor"), |_, cx| {
        cx.new(|cx| {
            cx.observe(&form, |_, _, cx| cx.notify()).detach();
            Editor(form.clone())
        })
    });
    let id = window.id();
    for (field, value) in [("user-full-name", "Jo"), ("user-password", "draft"), ("user-confirm", "draft")] {
        let node = cx.node_with_id(id, field).unwrap().0;
        cx.emit(node, TextChanged { text: value.into() });
    }
    assert!(form.read(cx).valid(cx));
    for _ in 0..2 {
        click(cx, id, "user-picture");
        cx.run_until_idle();
        assert!(!by_test_id(cx, id, "user-picture").unwrap().enabled);
        pump(cx, |cx| by_test_id(cx, id, "user-picture").unwrap().enabled);
        assert!(cx.node_with_id(id, "user-chooser-error").is_none());
        let Some(Input::Add(_, Some(picture))) = form.read(cx).input(cx) else { unreachable!() };
        assert_eq!(picture.png(), dwerg_setup::Avatar::from_file(&file).unwrap().png());
    }
    let bus = block_on(zbus::fdo::DBusProxy::new(&service)).unwrap();
    for close in [false, true] {
        click(cx, id, "user-picture");
        let mut sender = None;
        pump(cx, |_| {
            sender = received.try_recv().ok();
            sender.is_some()
        });
        let sender = sender.unwrap();
        let running = || block_on(bus.name_has_owner(sender.as_str().try_into().unwrap())).unwrap();
        assert!(running());
        if close {
            form.update(cx, UserForm::close);
        } else {
            click(cx, id, "cancel-picture");
            cx.run_until_idle();
            let Some(Input::Add(_, Some(picture))) = form.read(cx).input(cx) else { unreachable!() };
            assert_eq!(picture.png(), dwerg_setup::Avatar::from_file(&file).unwrap().png());
        }
        pump(cx, |_| !running());
    }
}

struct Enterprise(Entity<Form>);

impl Render for Enterprise {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.0.update(cx, |form, cx| form.view(None, std::rc::Rc::new(|_, _, _| {}), cx))
    }
}

#[nd::test]
fn a_private_certificate_uses_the_helper(cx: &mut TestApp) {
    let daemon = daemon::Bus::start();
    let (waiting, _) = mpsc::channel();
    let portal = Portal { waiting, answers: ["file:///ca.pem".into()].into() };
    let builder = daemon.builder().name(PORTAL).unwrap().serve_at(DESKTOP, portal).unwrap();
    let _service = block_on(builder.build()).unwrap();
    set_dumpable_behavior(DumpableBehavior::NotDumpable).unwrap();
    helper(cx, &daemon);
    let password = cx.new(|_| TextFieldState::default());
    let form = Form::new(None, None, password, cx);
    let window = cx.open_window_with(WindowOptions::main("wifi"), |_, cx| {
        cx.new(|cx| {
            cx.observe(&form, |_, _, cx| cx.notify()).detach();
            Enterprise(form.clone())
        })
    });
    for (field, index) in [("wifi-security", 2), ("wifi-trust", 1)] {
        let node = cx.node_with_id(window.id(), field).unwrap().0;
        cx.emit(node, SelectChanged { index });
    }
    cx.set_global(Helper(Box::new(|| Command::new("/missing/dwerg-settings"))));
    click(cx, window.id(), "wifi-ca");
    pump(cx, |cx| nd::test::text(cx, window.id()).contains("Couldn’t open the file chooser"));
    helper(cx, &daemon);
    click(cx, window.id(), "wifi-ca");
    pump(cx, |cx| form.read(cx).profile(cx).unwrap().ca == std::path::Path::new("/ca.pem"));
    assert!(!nd::test::text(cx, window.id()).contains("Couldn’t open the file chooser"));
}

#[nd::test]
fn a_private_wallpaper_folder_uses_the_helper(cx: &mut TestApp) {
    let daemon = daemon::Bus::start();
    let (waiting, _) = mpsc::channel();
    let portal = Portal { waiting, answers: ["file:///pictures".into()].into() };
    let builder = daemon.builder().name(PORTAL).unwrap().serve_at(DESKTOP, portal).unwrap();
    let _service = block_on(builder.build()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (model, _news) = dwerg_settings_app::Model::open(&dir.path().join("settings.toml"), None);
    let model = cx.new(|_| model);
    let page = dwerg_settings_app::open(cx, model.clone(), dwerg_settings::Page::Appearance);
    helper(cx, &daemon);
    cx.run_until_idle();
    page.root().update(cx, |view, cx| view.open("cider", cx));
    cx.run_until_idle();
    let field = cx.node_with_id(page.id(), "cider-token").unwrap().0;
    cx.emit(field, TextChanged { text: "draft".into() });
    let key = "appearance.wallpaper-folder";
    page.root().update(cx, |view, cx| view.open(key, cx));
    cx.run_until_idle();
    cx.set_global(Helper(Box::new(|| Command::new("/missing/dwerg-settings"))));
    click(cx, page.id(), key);
    let row = "appearance.wallpaper-folder-row";
    pump(cx, |cx| by_test_id(cx, page.id(), row).unwrap().subtree_text().contains("Couldn’t open the file chooser"));
    helper(cx, &daemon);
    click(cx, page.id(), key);
    pump(cx, |cx| model.read(cx).now(key).and_then(toml::Value::as_str) == Some("/pictures"));
    assert_eq!(dumpable_behavior().unwrap(), DumpableBehavior::NotDumpable);
}
