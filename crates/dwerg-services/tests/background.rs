//! The apps without a window, against a monitor and apps of the test's own.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod monitor;
mod players;

use std::{
    cell::RefCell,
    collections::HashMap,
    fs,
    path::Path,
    process::{Child, Command},
    sync::{Arc, Mutex},
    time::Duration,
};

use async_io::{Timer, block_on};
use dwerg_services::background::{App, Outcome, end, follow};
use futures_lite::future::or;
use monitor::Monitor;
use players::Bus;
use zbus::{connection::Builder, fdo, interface, zvariant::OwnedValue};

async fn until(what: &str, so: impl Fn() -> bool) {
    for _ in 0..1000 {
        if so() {
            return;
        }
        Timer::after(Duration::from_millis(20)).await;
    }
    panic!("{what}");
}

fn set(name: &str, value: impl AsRef<std::ffi::OsStr>) {
    // SAFETY: nextest gives each test a process, and nothing in this one reads the environment at the same time.
    unsafe { std::env::set_var(name, value) };
}

fn app(id: &str, instances: &[&str], message: Option<&str>) -> App {
    let instances = instances.iter().map(ToString::to_string).collect();
    App { id: id.into(), instances, message: message.map(Into::into) }
}

#[test]
fn an_app_without_a_window_is_told_of_once_and_until_it_ends() {
    let bus = Bus::start();
    set("DBUS_SESSION_BUS_ADDRESS", &bus.address);
    let heard = RefCell::new(Vec::new());
    let follow = async { follow(|apps| heard.borrow_mut().push(apps)).await.unwrap() };
    let test = async {
        let call: &[_] = &[("app_id", "org.example.Call"), ("instance", "7")];
        let frontend = Monitor::start(&bus.address, &[call]).await;
        until("it hears of it", || *heard.borrow() == [[app("org.example.Call", &["7"], None)]]).await;
        let other = [("app_id", "org.example.Call"), ("instance", "9"), ("message", "In a call")];
        frontend.tell(&[call, &other, &[("instance", "11")]]).await;
        let both = app("org.example.Call", &["7", "9"], Some("In a call"));
        until("it hears of the other one", || heard.borrow().last() == Some(&vec![both.clone()])).await;
        frontend.0.close().await.unwrap();
        until("the frontend went", || heard.borrow().last() == Some(&vec![])).await;
        let _frontend = Monitor::start(&bus.address, &[call]).await;
        until("it came back", || heard.borrow().last().is_some_and(|apps| apps.len() == 1)).await;
        assert_eq!(heard.borrow().len(), 4);
    };
    block_on(or(follow, test));
}

/// A process that stands for a sandbox of Flatpak's.
fn sandbox(runtime: &Path, instance: &str) -> Arc<Mutex<Child>> {
    let child = Command::new("sleep").arg("60").spawn().unwrap();
    let folder = runtime.join(".flatpak").join(instance);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("pid"), child.id().to_string()).unwrap();
    Arc::new(Mutex::new(child))
}

fn ends(sandbox: &Mutex<Child>) {
    let mut sandbox = sandbox.lock().unwrap();
    sandbox.kill().unwrap();
    sandbox.wait().unwrap();
}

/// An app that says yes to all it is asked, and ends when it knows what that is.
struct Asked {
    sandbox: Arc<Mutex<Child>>,
    has_quit: bool,
    is_late: bool,
}

#[interface(name = "org.freedesktop.Application")]
impl Asked {
    fn activate_action(
        &self,
        name: &str,
        _parameter: Vec<OwnedValue>,
        _platform: HashMap<String, OwnedValue>,
    ) -> fdo::Result<()> {
        if self.is_late {
            return Err(fdo::Error::NoReply("it is saving something".into()));
        }
        if name == "quit" && self.has_quit {
            ends(&self.sandbox);
        }
        Ok(())
    }
}

struct Actions(bool, Option<Arc<Mutex<Child>>>);

#[interface(name = "org.gtk.Actions")]
impl Actions {
    fn describe(&self, _name: &str) -> fdo::Result<bool> {
        if let Some(original) = &self.1 {
            ends(original);
        }
        if self.0 { Ok(true) } else { Err(fdo::Error::InvalidArgs("it does not exist".into())) }
    }
}

/// `flatpak` is one that writes down what it is for, and ends the process of the instance 2.
#[test]
fn only_an_explicit_force_quit_can_kill_an_instance() {
    let bus = Bus::start();
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    let program = folder.join("flatpak");
    let script = "#!/bin/sh\necho \"$@\" >> \"${0%/*}/asked\"\nkill -9 $(cat \"${0%/*}/.flatpak/2/pid\")\n";
    fs::write(&program, script).unwrap();
    fs::set_permissions(&program, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    set("DBUS_SESSION_BUS_ADDRESS", &bus.address);
    set("XDG_RUNTIME_DIR", folder);
    let path = std::env::var("PATH").unwrap();
    set("PATH", format!("{}:{path}", folder.display()));
    let asked = || fs::read_to_string(folder.join("asked")).unwrap_or_default();
    // A child that has ended is there until somebody asks how.
    let reaps = |sandbox: Arc<Mutex<Child>>| {
        std::thread::spawn(move || {
            while sandbox.lock().unwrap().try_wait().unwrap().is_none() {
                std::thread::sleep(Duration::from_millis(10));
            }
        })
    };
    block_on(async {
        let serve = async |sandbox: &Arc<Mutex<Child>>, has_quit, is_late, original| {
            let own = Asked { sandbox: sandbox.clone(), has_quit, is_late };
            let builder = Builder::address(&*bus.address).unwrap().name("org.example.Two_Notes").unwrap();
            let builder = builder.serve_at("/org/example/Two_Notes", own).unwrap();
            builder.serve_at("/org/example/Two_Notes", Actions(has_quit, original)).unwrap().build().await.unwrap()
        };
        let one = sandbox(folder, "1");
        let served = serve(&one, true, false, None).await;
        assert_eq!(end(&app("org.example.Two_Notes", &["1"], None), false).await, Outcome::Gone);
        assert_eq!(asked(), "", "it was asked and did so");
        served.close().await.unwrap();

        let next = sandbox(folder, "5");
        let served = serve(&next, true, false, None).await;
        assert_eq!(end(&app("org.example.Two_Notes", &["1"], None), false).await, Outcome::Gone);
        assert!(next.lock().unwrap().try_wait().unwrap().is_none(), "it is another one");
        served.close().await.unwrap();
        ends(&next);

        let original = sandbox(folder, "6");
        let replacement = sandbox(folder, "7");
        let served = serve(&replacement, true, false, Some(original)).await;
        assert_eq!(end(&app("org.example.Two_Notes", &["6"], None), false).await, Outcome::Gone);
        assert!(replacement.lock().unwrap().try_wait().unwrap().is_none(), "it took the name during lookup");
        served.close().await.unwrap();
        ends(&replacement);

        let late = sandbox(folder, "4");
        let served = serve(&late, true, true, None).await;
        assert_eq!(end(&app("org.example.Two_Notes", &["4"], None), false).await, Outcome::Waiting);
        assert_eq!(asked(), "", "it was asked and can be at it still");
        served.close().await.unwrap();
        ends(&late);

        let two = sandbox(folder, "2");
        reaps(two.clone());
        let served = serve(&two, false, false, None).await;
        let target = app("org.example.Two_Notes", &["1", "2"], None);
        let before = asked();
        assert_eq!(end(&target, false).await, Outcome::Unavailable);
        assert_eq!(asked(), before, "no automatic kill after the request fails");
        assert_eq!(end(&target, true).await, Outcome::Gone);
        assert_eq!(asked(), "kill 2\n", "it has nothing to be asked for, and the other one is gone");
        served.close().await.unwrap();

        let two = sandbox(folder, "2");
        reaps(two);
        let target = app("org.example.Call", &["2"], None);
        let before = asked();
        assert_eq!(end(&target, false).await, Outcome::Unavailable);
        assert_eq!(asked(), before, "no automatic kill after the request fails");
        assert_eq!(end(&target, true).await, Outcome::Gone);
        assert!(asked().ends_with("kill 2\nkill 2\n"), "nobody has its name");

        let three = sandbox(folder, "3");
        assert_eq!(end(&app("org.example.Call", &["3"], None), true).await, Outcome::Waiting);
        ends(&three);
    });
}
