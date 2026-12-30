use std::{
    cell::Cell,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use zbus::zvariant::{OwnedObjectPath, OwnedValue};

use super::*;
use crate::restore::tests::with_a_bus;

const NOTES: &str = r"app-dwerg-org.example.Note\x2dPad@00af.service";
const FILM: &str = "app-flatpak-org.example.Film-70.scope";
const SHELL: &str = "dwerg.service";

fn who(name: &str) -> Who {
    name.to_owned().try_into().unwrap()
}

/// What the apps are told, each time with the next number.
#[derive(Default)]
struct Told {
    apps: Apps,
    serial: u32,
}

impl Told {
    fn hear(&mut self, heard: Heard, now: Instant) -> Vec<(String, Cores)> {
        self.apps.hear(heard, now)
    }

    fn windows(&mut self, all: &[(&str, bool, bool)], now: Instant) -> Vec<(String, Cores)> {
        self.serial += 1;
        let all = all.iter().map(|(unit, every_core, game)| ((*unit).to_owned(), *every_core, *game)).collect();
        self.hear(Heard::Windows(who(":1.1"), self.serial, all), now)
    }

    fn sounds(&mut self, units: &[&str], is_all: bool, now: Instant) -> Vec<(String, Cores)> {
        self.serial += 1;
        let units = units.iter().map(ToString::to_string).collect();
        self.hear(Heard::Sounds(who(":1.2"), self.serial, units, is_all), now)
    }

    /// Allowed, with one hidden app that has gone to the efficient cores.
    fn at_rest(now: Instant) -> Self {
        let mut told = Self::default();
        told.hear(Heard::Allowed(true), now);
        told.hear(Heard::Held(Some([].into())), now);
        told.sounds(&[], true, now);
        told.windows(&[(NOTES, false, false)], now);
        assert_eq!(told.apps.next(), Some((now + QUIET, NOTES.into())));
        told.apps.rests(NOTES, String::new());
        assert_eq!(told.apps.next(), None);
        told
    }
}

fn wakes(unit: &str) -> Vec<(String, Cores)> {
    vec![(unit.to_owned(), Cores::Every)]
}

#[test]
fn an_app_goes_when_nothing_of_it_is_seen_or_heard_and_comes_back_at_once() {
    let now = Instant::now();
    let mut told = Told::at_rest(now);
    assert_eq!(told.windows(&[(NOTES, true, false)], now), wakes(NOTES));
    assert_eq!(told.windows(&[(NOTES, false, false)], now), []);
    told.apps.rests(NOTES, String::new());
    assert_eq!(told.sounds(&[NOTES], true, now), wakes(NOTES));
    assert_eq!(told.apps.next(), None);
    // Its window is closed, and it goes on without one.
    told.sounds(&[], true, now);
    assert_eq!(told.windows(&[], now), []);
    assert_eq!(told.apps.next(), Some((now + QUIET, NOTES.into())));
}

#[test]
fn a_game_and_whatever_holds_the_machine_never_go() {
    let now = Instant::now();
    let mut told = Told::at_rest(now);
    told.windows(&[(FILM, false, true), (NOTES, false, false)], now);
    told.windows(&[(FILM, false, false), (NOTES, false, false)], now);
    assert_eq!(told.apps.next(), None, "it is one until it ends");
    assert_eq!(told.hear(Heard::Held(Some([NOTES.to_owned()].into())), now), wakes(NOTES));
    assert_eq!(told.apps.next(), None);
    told.hear(Heard::Held(Some([].into())), now);
    assert_eq!(told.apps.next().unwrap().1, NOTES);
}

#[test]
fn nobody_goes_while_it_is_not_known_what_is_seen_and_heard() {
    let now = Instant::now();
    let mut told = Told::at_rest(now);
    assert_eq!(told.sounds(&[], false, now), wakes(NOTES), "somebody plays who does not say who it is");
    assert_eq!(told.apps.next(), None);
    let mut told = Told::at_rest(now);
    assert_eq!(told.hear(Heard::Gone(who(":1.2")), now), wakes(NOTES));
    let mut told = Told::at_rest(now);
    assert_eq!(told.hear(Heard::Gone(who(":1.1")), now), wakes(NOTES));
    let mut told = Told::at_rest(now);
    assert_eq!(told.hear(Heard::Gone(who(":1.3")), now), []);
    assert_eq!(told.hear(Heard::Held(None), now), wakes(NOTES), "logind does not say what holds the machine");
    assert_eq!(told.apps.next(), None);
}

#[test]
fn the_desktops_own_units_stay_and_the_user_can_turn_it_off() {
    let now = Instant::now();
    let mut told = Told::at_rest(now);
    told.windows(&[(SHELL, false, false), (NOTES, false, false)], now);
    assert_eq!(told.apps.next(), None);
    assert_eq!(told.hear(Heard::Allowed(false), now), [(NOTES.to_owned(), Cores::Usual)]);
    assert_eq!(told.hear(Heard::Allowed(false), now), []);
    told.hear(Heard::Allowed(true), now);
    assert_eq!(told.apps.next().unwrap().1, NOTES);
}

#[test]
fn an_older_word_that_comes_later_counts_for_nothing() {
    let now = Instant::now();
    let mut told = Told::at_rest(now);
    told.windows(&[(NOTES, true, false)], now);
    told.serial -= 2;
    told.windows(&[(NOTES, false, false)], now);
    assert_eq!(told.apps.next(), None);
}

type Given = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

/// What systemd does with a unit's cores.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Does {
    What,
    /// It refuses.
    Refuses,
    /// It never says anything of it, as when it starts anew.
    Drops,
}

/// It writes down what it did, and what it does not do for the next calls that ask for all cores.
struct Systemd(Given, Arc<Mutex<Vec<Does>>>);

fn object(unit: &str) -> OwnedObjectPath {
    let name: String = unit.bytes().map(|byte| format!("{byte:02x}")).collect();
    format!("/org/freedesktop/systemd1/unit/{name}").try_into().unwrap()
}

#[zbus::interface(name = "org.freedesktop.systemd1.Manager")]
impl Systemd {
    fn list_units_by_names(&self, names: Vec<String>) -> Vec<ListedUnit> {
        let listed = |name: String| {
            let (path, none) = (object(&name), String::new);
            (name, none(), "loaded".into(), "active".into(), none(), none(), path.clone(), 0, none(), path)
        };
        names.into_iter().map(listed).collect()
    }

    async fn set_unit_properties(
        &self,
        name: String,
        runtime: bool,
        properties: Vec<(String, OwnedValue)>,
    ) -> fdo::Result<()> {
        assert!(runtime);
        for (property, value) in properties {
            assert_eq!(property, PROPERTY);
            let cores: Vec<u8> = value.try_into().unwrap();
            let does = if cores == mask(&hybrid().efficient) { None } else { self.1.lock().unwrap().pop() };
            match does.unwrap_or(Does::What) {
                Does::What => self.0.lock().unwrap().push((name.clone(), cores)),
                Does::Refuses => return Err(fdo::Error::Failed("it reads its files".into())),
                Does::Drops => future::pending().await,
            }
        }
        Ok(())
    }
}

struct Unit {
    group: String,
    cores: Vec<u8>,
}

#[zbus::interface(name = "org.freedesktop.systemd1.Service")]
impl Unit {
    #[zbus(property)]
    fn control_group(&self) -> String {
        self.group.clone()
    }

    #[zbus(property, name = "AllowedCPUs")]
    fn allowed_cpus(&self) -> Vec<u8> {
        self.cores.clone()
    }
}

/// logind with one process that holds the machine and one that only wants to hear of its sleep. It can stop to answer.
#[derive(Clone, Default)]
struct Login(Arc<AtomicBool>);

const HOLDS: u32 = 72;
const LISTENS: u32 = 73;

#[zbus::interface(name = "org.freedesktop.login1.Manager")]
impl Login {
    async fn list_inhibitors(&self) -> Vec<(String, String, String, String, u32, u32)> {
        if self.0.load(Ordering::Relaxed) {
            future::pending::<()>().await;
        }
        let lock = |how: &str, process| ("sleep".into(), "".into(), "".into(), how.into(), 1000, process);
        vec![lock("block", HOLDS), lock("delay", LISTENS)]
    }

    #[zbus(property)]
    fn block_inhibited(&self) -> String {
        "sleep".into()
    }
}

fn hybrid() -> Topology {
    Topology { all: (0..12).collect(), efficient: (8..12).collect() }
}

/// The compositor and the shell are connections of their own, and systemd writes down what it is asked.
#[test]
fn systemd_is_asked_for_the_efficient_cores_and_for_all_of_them_again() {
    let (terminal, chosen) = ("app-dwerg-org.example.Terminal@1.service", "app-dwerg-org.example.Chosen@1.service");
    let (game, holder) = ("app-dwerg-org.example.Game@1.service", "app-dwerg-org.example.Copies@1.service");
    let dir = tempfile::tempdir().unwrap();
    let write = |file: String, text: &str| {
        let path = dir.path().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    write(format!("sys/fs/cgroup/{terminal}/cgroup.procs"), "70\n71\n");
    write("proc/70/stat".into(), "70 (term) S 1 70 70 0 -1 4194560");
    write("proc/71/stat".into(), "71 (make) S 1 71 71 34817 71 4194304");
    write(format!("proc/{HOLDS}/cgroup"), &format!("0::/app.slice/{holder}\n"));
    write(format!("proc/{LISTENS}/cgroup"), &format!("0::/app.slice/{NOTES}\n"));
    with_a_bus(async |connect| {
        let (manager, compositor, shell, own) = (connect().await, connect().await, connect().await, connect().await);
        let given = Given::default();
        let server = manager.object_server();
        server.at("/org/freedesktop/systemd1", Systemd(given.clone(), Arc::default())).await.unwrap();
        for (unit, cores) in [(NOTES, vec![]), (terminal, vec![]), (chosen, vec![1]), (game, vec![]), (holder, vec![])]
        {
            server.at(object(unit), Unit { group: format!("/{unit}"), cores }).await.unwrap();
        }
        manager.request_name("org.freedesktop.systemd1").await.unwrap();
        server.at("/org/freedesktop/login1", Login::default()).await.unwrap();
        manager.request_name("org.freedesktop.login1").await.unwrap();
        let machine = Machine { root: dir.path(), topology: hybrid() };
        let (tell, hear) = async_channel::unbounded();
        tell.try_send(Heard::Allowed(true)).unwrap();
        let keeps = async { keep(&own, Some(&own), &machine, (tell, hear)).await.unwrap() };
        let acts = async {
            while !DBusProxy::new(&shell).await.unwrap().name_has_owner(NAME.try_into().unwrap()).await.unwrap() {
                Timer::after(Duration::from_millis(5)).await;
            }
            let windows = async |shown: bool| {
                let hidden = [terminal, chosen, holder].map(|unit| (unit, false, false));
                let all = [vec![(NOTES, shown, false), (game, false, true)], hidden.to_vec()].concat();
                compositor.call_method(Some(NAME), PATH, Some(NAME), "Windows", &(all,)).await.unwrap();
            };
            let until = async |count: usize| {
                while given.lock().unwrap().len() < count {
                    Timer::after(Duration::from_millis(1)).await;
                }
                given.lock().unwrap().clone()
            };
            let units = Vec::<&str>::new();
            shell.call_method(Some(NAME), PATH, Some(NAME), "Sounds", &(units, true)).await.unwrap();
            windows(false).await;
            let (efficient, all) = ((NOTES.to_owned(), vec![0, 0x0f]), (NOTES.to_owned(), vec![0xff, 0x0f]));
            assert_eq!(until(1).await, std::slice::from_ref(&efficient));
            windows(true).await;
            assert_eq!(until(2).await, [efficient.clone(), all.clone()]);
            windows(false).await;
            assert_eq!(until(3).await.len(), 3);
            // The compositor has gone, and nobody knows what is seen.
            compositor.clone().close().await.unwrap();
            assert_eq!(until(4).await, [efficient.clone(), all.clone(), efficient.clone(), all.clone()]);
            // Another one comes, and something begins in a terminal while the app is hidden. Nobody says anything of that.
            let units = Vec::<&str>::new();
            shell.call_method(Some(NAME), PATH, Some(NAME), "Sounds", &(units, true)).await.unwrap();
            let hidden = vec![(NOTES, false, false)];
            shell.call_method(Some(NAME), PATH, Some(NAME), "Windows", &(hidden,)).await.unwrap();
            assert_eq!(until(5).await[4], efficient);
            write(format!("sys/fs/cgroup/{NOTES}/job.scope/cgroup.procs"), "71\n");
            assert_eq!(until(6).await[5], all);
            Timer::after(QUIET + RECHECK * 4).await;
            assert_eq!(given.lock().unwrap().len(), 6, "it stays there");
        };
        let late = async {
            Timer::after(Duration::from_secs(60)).await;
            panic!("it takes too long");
        };
        future::or(future::or(acts, late), keeps).await;
    });
}

/// Its bus is there, and logind is not.
#[test]
fn nobody_goes_without_logind() {
    let dir = tempfile::tempdir().unwrap();
    with_a_bus(async |connect| {
        let (manager, desktop, own) = (connect().await, connect().await, connect().await);
        let given = Given::default();
        let server = manager.object_server();
        server.at("/org/freedesktop/systemd1", Systemd(given.clone(), Arc::default())).await.unwrap();
        server.at(object(NOTES), Unit { group: format!("/{NOTES}"), cores: vec![] }).await.unwrap();
        manager.request_name("org.freedesktop.systemd1").await.unwrap();
        for system in [Some(&own), None] {
            let machine = Machine { root: dir.path(), topology: hybrid() };
            let (tell, hear) = async_channel::unbounded();
            let who = who(":1.1");
            tell.try_send(Heard::Allowed(true)).unwrap();
            tell.try_send(Heard::Sounds(who.clone(), 1, [].into(), true)).unwrap();
            tell.try_send(Heard::Windows(who, 2, vec![(NOTES.into(), false, false)])).unwrap();
            let keeps = async { keep(&desktop, system, &machine, (tell, hear)).await.unwrap() };
            let ends = async {
                Timer::after(QUIET * 2).await;
            };
            future::or(keeps, ends).await;
            assert_eq!(*given.lock().unwrap(), []);
        }
    });
}

/// The desktop around one hidden app.
struct Around {
    given: Given,
    does: Arc<Mutex<Vec<Does>>>,
    login: Login,
    tell: Sender<Heard>,
    serial: Cell<u32>,
}

impl Around {
    /// The compositor's word.
    fn shows(&self, shown: bool) {
        self.serial.set(self.serial.get() + 1);
        let windows = Heard::Windows(who(":1.1"), self.serial.get(), vec![(NOTES.into(), shown, false)]);
        self.tell.try_send(windows).unwrap();
    }

    /// The cores that the app was given, once it was that many times.
    async fn until(&self, count: usize) -> Vec<Vec<u8>> {
        while self.given.lock().unwrap().len() < count {
            Timer::after(Duration::from_millis(1)).await;
        }
        self.given.lock().unwrap().iter().map(|(_, cores)| cores.clone()).collect()
    }
}

/// The app has gone to the efficient cores before `acts` begins.
fn with_one_at_rest(acts: impl AsyncFnOnce(&Around)) {
    let dir = tempfile::tempdir().unwrap();
    with_a_bus(async |connect| {
        let (manager, own) = (connect().await, connect().await);
        let (tell, hear) = async_channel::unbounded();
        let around = Around {
            given: Given::default(),
            does: Arc::default(),
            login: Login::default(),
            tell: tell.clone(),
            serial: Cell::new(1),
        };
        let server = manager.object_server();
        let systemd = Systemd(around.given.clone(), around.does.clone());
        server.at("/org/freedesktop/systemd1", systemd).await.unwrap();
        server.at(object(NOTES), Unit { group: format!("/{NOTES}"), cores: vec![] }).await.unwrap();
        server.at("/org/freedesktop/login1", around.login.clone()).await.unwrap();
        manager.request_name("org.freedesktop.systemd1").await.unwrap();
        manager.request_name("org.freedesktop.login1").await.unwrap();
        let machine = Machine { root: dir.path(), topology: hybrid() };
        tell.try_send(Heard::Allowed(true)).unwrap();
        tell.try_send(Heard::Sounds(who(":1.1"), 1, [].into(), true)).unwrap();
        around.shows(false);
        let keeps = async { keep(&own, Some(&own), &machine, (tell, hear)).await.unwrap() };
        let acts = async {
            assert_eq!(around.until(1).await, [mask(&hybrid().efficient)]);
            acts(&around).await;
        };
        let late = async {
            Timer::after(Duration::from_secs(60)).await;
            panic!("it takes too long");
        };
        future::or(future::or(acts, late), keeps).await;
    });
}

/// Nobody says anything more of the app, which can be seen the whole time.
#[test]
fn an_app_gets_its_cores_back_when_systemd_does_not_do_it_at_first() {
    for fails in [vec![Does::Refuses], vec![Does::Drops], vec![Does::Refuses, Does::Drops, Does::Refuses]] {
        with_one_at_rest(async |around| {
            around.does.lock().unwrap().extend(&fails);
            around.shows(true);
            let (efficient, all) = (mask(&hybrid().efficient), mask(&hybrid().all));
            assert_eq!(around.until(2).await, [efficient, all]);
            assert!(around.does.lock().unwrap().is_empty());
            Timer::after(ANSWER * 2).await;
            assert_eq!(around.until(2).await.len(), 2, "it is not asked again once it has done it");
        });
    }
}

/// An app that is hidden again meanwhile is not given all cores by an answer that never came.
#[test]
fn the_last_word_about_a_unit_counts() {
    with_one_at_rest(async |around| {
        *around.does.lock().unwrap() = vec![Does::Refuses; 7];
        around.shows(true);
        around.shows(false);
        let efficient = mask(&hybrid().efficient);
        assert_eq!(around.until(2).await, [efficient.clone(), efficient.clone()]);
        around.does.lock().unwrap().clear();
        Timer::after(AT_MOST / 2).await;
        assert_eq!(around.until(2).await.len(), 2);
    });
}

#[test]
fn an_app_comes_back_when_logind_stops_to_answer_and_goes_when_it_does_again() {
    with_one_at_rest(async |around| {
        let (efficient, all) = (mask(&hybrid().efficient), mask(&hybrid().all));
        around.login.0.store(true, Ordering::Relaxed);
        assert_eq!(around.until(2).await, [efficient.clone(), all.clone()]);
        around.login.0.store(false, Ordering::Relaxed);
        assert_eq!(around.until(3).await, [efficient.clone(), all, efficient]);
    });
}

#[test]
fn what_is_left_is_taken_back_when_systemd_refuses_at_first() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("systemd/transient").join(format!("{NOTES}.d"));
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("50-AllowedCPUs.conf"), "[Service]\nAllowedCPUs=8-11\n").unwrap();
    with_a_bus(async |connect| {
        let (manager, own) = (connect().await, connect().await);
        let given = Given::default();
        let does = Arc::new(Mutex::new(vec![Does::Drops, Does::Refuses]));
        manager.object_server().at("/org/freedesktop/systemd1", Systemd(given.clone(), does)).await.unwrap();
        manager.request_name("org.freedesktop.systemd1").await.unwrap();
        take_back(&own, dir.path(), &hybrid()).await.unwrap();
        assert_eq!(*given.lock().unwrap(), [(NOTES.to_owned(), vec![])]);
    });
}

#[test]
fn only_what_is_ours_is_taken_back() {
    let dir = tempfile::tempdir().unwrap();
    let left_in = |folder: &str, unit: &str, cores: &str| {
        let folder = dir.path().join("systemd").join(folder).join(format!("{unit}.d"));
        fs::create_dir_all(&folder).unwrap();
        fs::write(
            folder.join("50-AllowedCPUs.conf"),
            format!("# made\n[Service]\nAllowedCPUs=\nAllowedCPUs={cores}\n"),
        )
        .unwrap();
    };
    left_in("transient", NOTES, "8-11");
    left_in("user.control", "app-a@autostart.service", "0-11");
    left_in("user.control", "app-b@autostart.service", "2 4");
    left_in("user.control", "app-c@autostart.service", "");
    left_in("user.control", "sync.service", "8-11");
    assert_eq!(left(dir.path(), &hybrid()), [NOTES.to_owned(), "app-a@autostart.service".into()].into());
}

#[test]
fn the_users_systemd_has_cores_to_give_only_with_a_cpuset() {
    let dir = tempfile::tempdir().unwrap();
    let manager = "user.slice/user-1000.slice/user@1000.service";
    let group = dir.path().join("sys/fs/cgroup").join(manager);
    fs::create_dir_all(&group).unwrap();
    fs::create_dir_all(dir.path().join("proc/self")).unwrap();
    fs::write(dir.path().join("proc/self/cgroup"), format!("0::/{manager}/session.slice/a.service\n")).unwrap();
    let machine = Machine { root: dir.path(), topology: hybrid() };
    let has = |controllers: &str| {
        fs::write(group.join("cgroup.controllers"), controllers).unwrap();
        machine.has_cores_to_give()
    };
    assert_eq!([has("cpu memory pids\n"), has("cpuset cpu memory pids\n")], [false, true]);
}
