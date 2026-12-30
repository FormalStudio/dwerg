use std::{
    cell::{Cell, RefCell},
    os::unix::fs::{PermissionsExt, symlink},
    sync::{Arc, Mutex},
};

use zbus::{interface, object_server::SignalEmitter};

use super::*;
use crate::restore::tests::with_a_bus;

const GB: u64 = 1_000_000_000;
const MB: u64 = 1_000_000;

const MOUNTS: &str = "\
22 1 0:21 / /proc rw,nosuid - proc proc rw
30 1 259:2 /root / rw,relatime shared:1 - btrfs /dev/nvme0n1p2 rw,compress=zstd
31 30 259:2 /home /home rw,relatime shared:2 - btrfs /dev/nvme0n1p2 rw,compress=zstd
32 30 259:2 /log /var/log rw,relatime shared:3 - btrfs /dev/nvme0n1p2 rw,compress=zstd
33 30 259:1 / /boot rw,relatime - vfat /dev/nvme0n1p1 rw
34 30 8:1 / /run/media/a/My\\040Disk rw,nosuid shared:4 - ext4 /dev/sda1 rw
35 30 8:2 / /run/media/a/Read rw,nosuid - ext4 /dev/sda2 ro
36 30 7:1 / /snap/core/1 ro,nodev - squashfs /dev/loop1 ro
37 30 0:50 / /mnt/net rw - nfs4 server:/share rw
";

#[test]
fn a_volume_is_what_the_user_can_write_to_whatever_places_it_has() {
    let volume = |source: &str, places: &[&str]| Volume {
        source: source.into(),
        places: places.iter().map(PathBuf::from).collect(),
    };
    let own = volume("/dev/nvme0n1p2", &["/", "/home"]);
    let disk = volume("/dev/sda1", &["/run/media/a/My Disk"]);
    assert_eq!((own.name(), disk.name()), (None, Some("My Disk")));
    assert_eq!(volumes(MOUNTS), [own, disk]);
    assert_eq!(volumes("a line that is\n1 2 3 - \n"), []);
    assert_eq!(plain(r"/a\134b\04"), Path::new(r"/a\b\04"));
}

#[test]
fn a_volume_is_told_of_once_for_each_step_and_again_after_there_was_room() {
    let mut watcher = Watcher::default();
    let begin = Instant::now();
    let mut look = |free, minutes: u64| {
        watcher.look("disk", Space { total: 20 * GB, free }, begin + Duration::from_secs(60 * minutes))
    };
    assert_eq!(look(2 * GB, 0), Say::Nothing);
    assert_eq!(look(900 * MB, 1), Say::Full(None));
    assert_eq!(look(890 * MB, 2), Say::Nothing);
    assert_eq!(look(690 * MB, 3), Say::Nothing, "a step further, and too soon");
    assert_eq!(look(690 * MB, 11), Say::Full(None));
    assert_eq!(look(690 * MB, 40), Say::Nothing);
    assert_eq!(look(1100 * MB, 41), Say::Nothing, "a file that comes and goes");
    assert_eq!(look(1300 * MB, 42), Say::Room(None));
    assert_eq!(look(900 * MB, 43), Say::Full(None));
}

#[test]
fn a_large_volume_and_a_tiny_one_are_quiet() {
    let mut watcher = Watcher::default();
    let mut look = |total, free| watcher.look("disk", Space { total, free }, Instant::now());
    assert_eq!(look(4000 * GB, 100 * GB), Say::Nothing, "a small share of it is still a lot");
    assert_eq!(look(10 * GB, GB), Say::Nothing, "less than a gigabyte is a good part of this one");
    assert_eq!(look(500 * MB, 0), Say::Nothing);
}

#[test]
fn a_trash_is_emptied_and_what_a_link_in_it_leads_to_stays() {
    let dir = tempfile::tempdir().unwrap();
    let top = dir.path().canonicalize().unwrap();
    let user = rustix::process::getuid().as_raw();
    let (place, data, others) = (top.join("disk"), top.join("data"), top.join("others"));
    let (own, shared) = (place.join(format!(".Trash-{user}")), place.join(".Trash"));
    let at_home = data.join("Trash");
    for folder in [own.join("files/folder/deep"), own.join("info"), shared.join(user.to_string()), at_home.clone()] {
        fs::create_dir_all(folder).unwrap();
    }
    fs::create_dir(&others).unwrap();
    fs::write(others.join("letter"), "text").unwrap();
    fs::write(own.join("files/folder/deep/a"), "text").unwrap();
    fs::write(own.join("info/folder.trashinfo"), "[Trash Info]").unwrap();
    symlink(&others, own.join("files/link")).unwrap();
    symlink(&others, own.join("files/folder/link")).unwrap();
    let all = [
        Volume { source: "/dev/a".into(), places: vec!["/".into()] },
        Volume { source: "/dev/b".into(), places: vec![place.clone()] },
    ];
    let trash = |volume: &Volume| {
        let all = volume.trash(&all, Some(&data), user);
        all.iter().map(|folder| fs::read_link(folder.path()).unwrap()).collect::<Vec<_>>()
    };
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o777)).unwrap();
    assert_eq!(trash(&all[1]), std::slice::from_ref(&own), "nobody has made the other one safe");
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o1777)).unwrap();
    assert_eq!(trash(&all[1]), [shared.join(user.to_string()), own.clone()]);
    assert_eq!(trash(&all[0]), [at_home]);
    let folder = Folder::open(&place, &format!(".Trash-{user}")).unwrap();
    assert!(has_something(&folder));
    empty(&folder);
    assert!(!has_something(&folder));
    assert_eq!(fs::read_dir(own.join("files")).unwrap().count(), 0, "the links themselves go");
    assert_eq!(fs::read_dir(own.join("info")).unwrap().count(), 0);
    assert!(others.join("letter").exists());
    // The whole folder can be a link on a disk from somebody else.
    fs::remove_dir(own.join("files")).unwrap();
    fs::remove_dir(own.join("info")).unwrap();
    symlink(&others, own.join("files")).unwrap();
    symlink(&others, own.join("info")).unwrap();
    assert!(!has_something(&folder));
    empty(&folder);
    assert!(others.join("letter").exists());
}

type Shown = Arc<Mutex<Vec<(u32, String, Vec<String>)>>>;

struct Notices(Shown);

#[interface(name = "org.freedesktop.Notifications")]
impl Notices {
    #[allow(clippy::too_many_arguments, reason = "the interface has them")]
    fn notify(
        &self,
        _app: String,
        replaces: u32,
        _icon: String,
        title: String,
        _text: String,
        actions: Vec<String>,
        _hints: HashMap<String, zbus::zvariant::OwnedValue>,
        _for_ms: i32,
    ) -> u32 {
        let mut shown = self.0.lock().unwrap();
        let number = if replaces == 0 { shown.len() as u32 + 1 } else { replaces };
        shown.push((number, title, actions));
        number
    }

    fn close_notification(&self, number: u32) {
        self.0.lock().unwrap().push((number, "closed".into(), Vec::new()));
    }

    #[zbus(signal)]
    async fn action_invoked(emitter: &SignalEmitter<'_>, number: u32, action: &str) -> zbus::Result<()>;
}

/// A volume that fills up, whose trash is what fills it.
#[test]
fn the_user_is_told_once_and_can_empty_the_trash() {
    // Nobody is told of a volume in `/tmp`, so it is beside the test's own program.
    let program = std::env::current_exe().unwrap();
    let dir = tempfile::tempdir_in(program.parent().unwrap()).unwrap();
    let trash = dir.path().join(format!("Disk/.Trash-{}", rustix::process::getuid().as_raw()));
    fs::create_dir_all(trash.join("files")).unwrap();
    fs::write(trash.join("files/film"), "long").unwrap();
    let mounts = dir.path().join("mountinfo");
    let place = dir.path().join("Disk");
    fs::write(&mounts, format!("1 1 8:1 / {} rw - ext4 /dev/sda1 rw\n", place.display())).unwrap();
    with_a_bus(async |connect| {
        let (daemon, own) = (connect().await, connect().await);
        let shown = Shown::default();
        let path = "/org/freedesktop/Notifications";
        daemon.object_server().at(path, Notices(shown.clone())).await.unwrap();
        daemon.request_name("org.freedesktop.Notifications").await.unwrap();
        let (looks, is_full) = (Cell::new(0), RefCell::new(false));
        let space = |_: &Path| {
            looks.set(looks.get() + 1);
            let is_full = *is_full.borrow() && trash.join("files/film").exists();
            Some(Space { total: 20 * GB, free: if is_full { 500 * MB } else { 5 * GB } })
        };
        let watches = async { watch_on(&mounts, &own, space, Duration::from_millis(10)).await.unwrap() };
        let pause = || Timer::after(Duration::from_millis(5));
        let acts = async {
            let more = async |count: i32| {
                let until = looks.get() + count;
                while looks.get() < until {
                    pause().await;
                }
            };
            more(3).await;
            assert_eq!(*shown.lock().unwrap(), []);
            is_full.replace(true);
            more(5).await;
            let actions = ["empty-trash", "Empty Trash", "examine", "Examine"].map(String::from).to_vec();
            assert_eq!(*shown.lock().unwrap(), [(1, "“Disk” is almost full".into(), actions)]);
            let emitter = SignalEmitter::new(&daemon, path).unwrap();
            Notices::action_invoked(&emitter, 1, "empty-trash").await.unwrap();
            while shown.lock().unwrap().len() < 2 {
                pause().await;
            }
            assert!(trash.join("files/film").exists(), "it asks before it deletes");
            assert_eq!(shown.lock().unwrap()[1].1, "Empty the trash?");
            Notices::action_invoked(&emitter, 2, "delete-trash").await.unwrap();
            while trash.join("files/film").exists() || shown.lock().unwrap().len() < 3 {
                pause().await;
            }
            assert_eq!(shown.lock().unwrap()[2], (2, "closed".into(), vec![]));
        };
        let late = async {
            Timer::after(Duration::from_secs(60)).await;
            panic!("it takes too long");
        };
        future::or(future::or(acts, late), watches).await;
    });
}
