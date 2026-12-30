//! What one program can make the notification server keep. It counts the memory of the process, so it is alone in it.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    alloc::{GlobalAlloc, Layout, System},
    collections::HashMap,
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant, SystemTime},
};

use async_io::{Timer, block_on};
use dwerg_services::{
    live::{Change, Source, Store},
    notices::Notices,
};
use futures_lite::future;
use zbus::{Connection, connection::Builder, fdo::DBusProxy, zvariant::Value};

struct Counting;

static HELD: AtomicUsize = AtomicUsize::new(0);

// SAFETY: hands everything on to the system's allocator.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        HELD.fetch_add(layout.size(), Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        HELD.fetch_sub(layout.size(), Ordering::Relaxed);
        unsafe { System.dealloc(at, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

struct Bus(Child, String);

impl Bus {
    fn start() -> Self {
        #[allow(clippy::disallowed_methods, reason = "this process has nothing to protect what it starts from")]
        let mut daemon = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut address = String::new();
        BufReader::new(daemon.stdout.take().unwrap()).read_line(&mut address).unwrap();
        Self(daemon, address.trim().to_owned())
    }

    async fn connect(&self) -> Connection {
        Builder::address(&*self.1).unwrap().build().await.unwrap()
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn within<T>(what: &str, does: impl Future<Output = T>) -> T {
    let late = async {
        Timer::after(Duration::from_secs(60)).await;
        panic!("{what} does not end");
    };
    future::or(does, late).await
}

async fn update(from: &Connection, app: &str, more: &str) {
    let fields =
        HashMap::from([("progress", Value::from(0.5)), ("progress-visible", true.into()), ("more", more.into())]);
    let said = (format!("application://{app}.desktop"), fields);
    let interface = "com.canonical.Unity.LauncherEntry";
    from.emit_signal(None::<()>, "/launcher", interface, "Update", &said).await.unwrap();
}

async fn rows(from: &Connection) {
    let name = Some("org.freedesktop.Notifications");
    from.call_method(name, "/org/dwerg/Live", Some("org.dwerg.Live"), "Rows", &()).await.unwrap();
}

/// What the flood may leave behind, of the 64 MiB that it is.
const BOUND: usize = 8 << 20;
const UPDATES: usize = 4096;

struct Sent {
    noisy: Connection,
    stays: Connection,
    left: String,
    grown: usize,
}

/// One program names thousands of apps with long updates, and more programs leave than there is room for.
async fn flood(bus: &Bus) -> Sent {
    let (noisy, stays, leaves, asks) =
        (bus.connect().await, bus.connect().await, bus.connect().await, bus.connect().await);
    rows(&asks).await;
    let before = HELD.load(Ordering::Relaxed);
    let more = "x".repeat(16 * 1024);
    for n in 0..UPDATES {
        update(&noisy, &format!("app{n}"), &more).await;
        if n % 512 == 0 {
            rows(&asks).await;
        }
    }
    update(&stays, "stays", "").await;
    update(&leaves, "leaves", "").await;
    let left = leaves.unique_name().unwrap().to_string();
    // The bus has passed on what each of them said once it answers.
    for app in [&noisy, &stays, &leaves] {
        DBusProxy::new(app).await.unwrap().get_id().await.unwrap();
    }
    leaves.close().await.unwrap();
    for _ in 0..600 {
        bus.connect().await.close().await.unwrap();
    }
    drop(more);
    // The server has read all of it when it answers, and this comes after it.
    let names = DBusProxy::new(&asks).await.unwrap();
    while names.list_names().await.unwrap().iter().filter(|name| name.starts_with(':')).count() > 5 {
        Timer::after(Duration::from_millis(5)).await;
    }
    rows(&asks).await;
    let grown = HELD.load(Ordering::Relaxed).saturating_sub(before);
    Sent { noisy, stays, left, grown }
}

#[test]
fn a_flood_keeps_little_and_leaves_what_is_true() {
    let bus = Bus::start();
    block_on(async {
        let (tells, told) = async_channel::unbounded();
        let (gives, given) = async_channel::bounded(1);
        let live = |change, _| tells.try_send(change).unwrap();
        let serves = async {
            let there = |server| gives.try_send(server).unwrap();
            Notices::serve_live(Some(&bus.1), |_| {}, live, there).await.unwrap();
            panic!("the bus is gone");
        };
        let test = async {
            let _server = given.recv().await.unwrap();
            // Whoever follows the signals runs on this thread, so it reads none of them until the flood is over.
            let sends = || block_on(within("the flood", flood(&bus)));
            let sent = std::thread::scope(|scope| scope.spawn(sends).join().unwrap());
            assert!(sent.grown < BOUND, "{} bytes are kept", sent.grown);
            let (noisy, stays) = (sent.noisy.unique_name().unwrap(), sent.stays.unique_name().unwrap());
            let mut store = Store::default();
            let (mut of_noisy, mut has_left) = (0, false);
            let settles = async {
                while !has_left {
                    match told.recv().await.unwrap() {
                        Change::Set(activity) => {
                            of_noisy += usize::from(activity.owner == noisy.as_str());
                            store.set(*activity, Instant::now(), SystemTime::now());
                        }
                        Change::Close(source) => store.remove(&source),
                        Change::Left(owner) => {
                            has_left |= owner == sent.left;
                            store.left(&owner, Instant::now());
                        }
                    }
                }
            };
            within("the backlog", settles).await;
            assert_eq!(of_noisy, 8, "one program has the places of all");
            let is_there = |owner: &str| {
                store.entries().iter().any(|entry| matches!(&entry.live.source, Source::Launcher(of, _) if of == owner))
            };
            assert!(is_there(stays), "it still runs");
            assert!(!is_there(&sent.left), "it has left");
            // It goes on as before after that.
            let after = async {
                let late = bus.connect().await;
                let name = late.unique_name().unwrap().to_string();
                update(&late, "late", "").await;
                while !matches!(told.recv().await.unwrap(), Change::Set(activity) if activity.owner == name) {}
                late.close().await.unwrap();
                while !matches!(told.recv().await.unwrap(), Change::Left(owner) if owner == name) {}
            };
            within("the next one", after).await;
        };
        future::or(test, serves).await;
    });
}
