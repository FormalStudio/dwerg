//! The apps that may record the screen, with a store that knows what the test has it know.

#![allow(clippy::unwrap_used, clippy::panic, reason = "a test ends at the first thing that is wrong")]

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use async_io::block_on;
use dwerg_settings::Page;
use dwerg_settings_app::{Model, News};
use nd::test::{TestApp, by_test_id, click, text};
use zbus::{connection::Builder, fdo, interface, zvariant::Value};

const PATH: &str = "/org/freedesktop/impl/portal/PermissionStore";
const NAME: &str = "org.freedesktop.impl.portal.PermissionStore";

/// The apps that may record a display, by the ids of their shares, and whether one can be taken back.
#[derive(Default)]
struct State {
    apps: BTreeMap<String, String>,
    refuses: bool,
}

struct Store(Arc<Mutex<State>>);

#[interface(name = "org.freedesktop.impl.portal.PermissionStore")]
impl Store {
    fn list(&self, table: &str) -> Vec<String> {
        assert_eq!(table, "screencast");
        self.0.lock().unwrap().apps.keys().cloned().collect()
    }

    fn lookup(&self, _table: &str, id: &str) -> fdo::Result<(HashMap<String, Vec<String>>, Value<'static>)> {
        let state = self.0.lock().unwrap();
        let app = state.apps.get(id).ok_or(fdo::Error::Failed("no entry".into()))?.clone();
        let display = ["display", "Dell", "U2720Q", "", "DP-1"].map(str::to_owned);
        let what = Value::from((app.clone(), 2_u32, vec![<(String, String, String, String, String)>::from(display)]));
        Ok((HashMap::from([(app, vec!["yes".into()])]), Value::from(("dwerg".to_owned(), 3_u32, what))))
    }

    fn delete(&self, _table: &str, id: &str) -> fdo::Result<()> {
        let mut state = self.0.lock().unwrap();
        if state.refuses {
            return Err(fdo::Error::Failed("the disk is full".into()));
        }
        state.apps.remove(id);
        Ok(())
    }
}

struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

#[nd::test]
fn an_app_that_shares_the_screen_without_asking_is_made_to_ask_again(cx: &mut TestApp) {
    let mut command = Command::new("dbus-daemon");
    command.args(["--session", "--nofork", "--print-address"]);
    #[allow(clippy::disallowed_methods, reason = "this process has nothing to protect what it starts from")]
    let mut daemon = Daemon(command.stdout(Stdio::piped()).spawn().unwrap());
    let mut address = String::new();
    BufReader::new(daemon.0.stdout.take().unwrap()).read_line(&mut address).unwrap();
    // SAFETY: nextest gives each test a process, and nothing in this one reads the environment yet.
    unsafe { std::env::set_var("DBUS_SESSION_BUS_ADDRESS", address.trim()) };
    let state = Arc::new(Mutex::new(State::default()));
    state.lock().unwrap().apps.insert("a".into(), "org.obs".into());
    let bus = Builder::address(address.trim()).unwrap().name(NAME).unwrap();
    let bus = block_on(bus.serve_at(PATH, Store(state.clone())).unwrap().build()).unwrap();

    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("settings.toml");
    fs::write(&file, "").unwrap();
    let (mut model, news) = Model::open(&file, None);
    model.follow_shares();
    let model = cx.new(|_| model);
    let window = dwerg_settings_app::open(cx, model.clone(), Page::Privacy).id();
    let hear = |cx: &mut TestApp| {
        let begin = Instant::now();
        loop {
            assert!(begin.elapsed() < Duration::from_secs(20), "nobody says it");
            let Ok(news) = news.try_recv() else {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            };
            let is_it = matches!(news, News::Shares(_) | News::StillShares(_));
            model.update(cx, |model, cx| model.hear(news, cx));
            if is_it {
                return cx.run_until_idle();
            }
        }
    };
    hear(cx);
    let said = by_test_id(cx, window, "share-a-row").unwrap().subtree_text();
    assert!(said.contains("org.obs") && said.contains("Display: Dell U2720Q"), "{said}");

    state.lock().unwrap().apps.insert("b".into(), "org.zoom".into());
    let body = ("screencast", "b", false, Value::from(0_u8), HashMap::<String, Vec<String>>::new());
    block_on(bus.emit_signal(None::<&str>, PATH, NAME, "Changed", &body)).unwrap();
    hear(cx);
    assert!(by_test_id(cx, window, "share-b-row").is_some());

    state.lock().unwrap().refuses = true;
    click(cx, window, "share-a");
    hear(cx);
    assert!(by_test_id(cx, window, "share-a-row").unwrap().subtree_text().contains("couldn’t be removed"));
    state.lock().unwrap().refuses = false;
    for id in ["share-a", "share-b"] {
        click(cx, window, id);
        hear(cx);
    }
    assert!(by_test_id(cx, window, "share-a-row").is_none());
    assert!(!text(cx, window).contains("Screen Sharing"));
}
