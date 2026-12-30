use std::{
    cell::Cell,
    os::unix::fs::{PermissionsExt, symlink},
    sync::{Arc, Mutex},
};

use zbus::{interface, object_server::SignalEmitter};

use super::*;
use crate::housekeeping::folder::{mount, tests::AsAnybody};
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
    let volume = |source: &str, places: &[&str], mounts: &[u64]| Volume {
        source: source.into(),
        places: places.iter().map(PathBuf::from).collect(),
        mounts: mounts.to_vec(),
    };
    let own = volume("/dev/nvme0n1p2", &["/", "/home"], &[30, 31, 32]);
    let disk = volume("/dev/sda1", &["/run/media/a/My Disk"], &[34]);
    assert_eq!(volume("/dev/sdb1", &["/home"], &[1]).name(), Some("home"), "the system is on another one");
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
    // One in `/tmp` is the system's.
    let [dir, _] = two_volumes();
    let top = dir.path();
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
    let mounts = top.join("mountinfo");
    fs::write(&mounts, line(&place, &place, "/dev/b")).unwrap();
    let disk = volumes(&fs::read_to_string(&mounts).unwrap()).remove(0);
    let trash = |data: Option<&Path>| paths(&disk.trash(&mounts, data, user));
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o777)).unwrap();
    assert_eq!(trash(None), std::slice::from_ref(&own), "nobody has made the other one safe");
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o1777)).unwrap();
    assert_eq!(trash(Some(&data)), [shared.join(user.to_string()), own.clone(), at_home]);
    let folder = Top::open(&place).unwrap().inside(&format!(".Trash-{user}")).unwrap();
    assert!(has_something(&folder));
    empty(&folder).unwrap();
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
    assert!(empty(&folder).is_err());
    assert!(others.join("letter").exists());
}

/// The kernel's line for a volume that is seen at `place`, with the number of the mount that `is` is in.
fn line(is: &Path, place: &Path, source: &str) -> String {
    let number = number(is);
    format!("{number} 1 8:1 / {} rw - ext4 {source} rw\n", place.display())
}

fn number(place: &Path) -> u64 {
    mount(&fs::File::open(place).unwrap()).unwrap()
}

fn paths(all: &[(Identity, Folder)]) -> Vec<PathBuf> {
    all.iter().map(|(_, folder)| fs::read_link(folder.path()).unwrap()).collect()
}

/// Two folders that are in different mounts wherever the tests run: beside the test's own program, and in memory.
fn two_volumes() -> [tempfile::TempDir; 2] {
    let program = std::env::current_exe().unwrap().canonicalize().unwrap();
    let both = [program.parent().unwrap(), Path::new("/dev/shm")].map(|top| tempfile::tempdir_in(top).unwrap());
    let [one, other] = both.each_ref().map(|dir| number(dir.path()));
    assert_ne!(one, other);
    both
}

/// A trash of the user with a file in it, and that file.
fn trash_with_a_file(folder: &Path) -> PathBuf {
    fs::create_dir_all(folder.join("files")).unwrap();
    fs::write(folder.join("files/letter"), "text").unwrap();
    folder.join("files/letter")
}

#[test]
fn a_trash_is_on_the_volume_that_the_kernel_has_it_on() {
    let [own, other] = two_volumes();
    let user = rustix::process::getuid().as_raw();
    trash_with_a_file(&own.path().join("data/Trash"));
    trash_with_a_file(&other.path().join("data/Trash"));
    let mounts = own.path().join("mountinfo");
    fs::write(&mounts, line(own.path(), own.path(), "/dev/a")).unwrap();
    let volume = volumes(&fs::read_to_string(&mounts).unwrap()).remove(0);
    let has = |data: &Path| paths(&volume.trash(&mounts, Some(data), user));
    assert_eq!(has(&own.path().join("data")), [own.path().join("data/Trash")]);
    assert_eq!(has(&other.path().join("data")), [""; 0].map(PathBuf::from));
    // Another disk has the name by now.
    fs::write(&mounts, line(other.path(), own.path(), "/dev/a")).unwrap();
    assert_eq!(has(&own.path().join("data")), [""; 0].map(PathBuf::from));
}

/// The number, the title, the text and what can be pressed.
type Notice = (u32, String, String, Vec<String>);
type Shown = Arc<Mutex<Vec<Notice>>>;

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
        text: String,
        actions: Vec<String>,
        _hints: HashMap<String, zbus::zvariant::OwnedValue>,
        _for_ms: i32,
    ) -> u32 {
        let mut shown = self.0.lock().unwrap();
        let number = if replaces == 0 { shown.len() as u32 + 1 } else { replaces };
        shown.push((number, title, text, actions));
        number
    }

    fn close_notification(&self, number: u32) {
        self.0.lock().unwrap().push((number, "closed".into(), String::new(), Vec::new()));
    }

    #[zbus(signal)]
    async fn action_invoked(emitter: &SignalEmitter<'_>, number: u32, action: &str) -> zbus::Result<()>;
}

/// One volume with a trash that is full, and what the user has seen and presses.
struct Desktop<'a> {
    mounts: &'a Path,
    data: Option<&'a Path>,
    is_full: &'a dyn Fn() -> bool,
    looks: Cell<usize>,
    shown: Shown,
}

impl<'a> Desktop<'a> {
    fn new(mounts: &'a Path, data: Option<&'a Path>, is_full: &'a dyn Fn() -> bool) -> Self {
        Self { mounts, data, is_full, looks: Cell::new(0), shown: Shown::default() }
    }

    fn runs(&self, acts: impl AsyncFnOnce(&Connection)) {
        with_a_bus(async |connect| {
            let (daemon, own) = (connect().await, connect().await);
            daemon.object_server().at(NOTICES, Notices(self.shown.clone())).await.unwrap();
            daemon.request_name("org.freedesktop.Notifications").await.unwrap();
            let space = |_: &Path| {
                self.looks.set(self.looks.get() + 1);
                Some(Space { total: 20 * GB, free: if (self.is_full)() { 500 * MB } else { 5 * GB } })
            };
            let every = Duration::from_millis(10);
            let set = |name: &str| (name == "XDG_DATA_HOME").then(|| self.data.map(Into::into)).flatten();
            let watches = async { watch_on(self.mounts, set, &own, space, every).await.unwrap() };
            let late = async {
                Timer::after(Duration::from_secs(60)).await;
                panic!("it takes too long");
            };
            future::or(future::or(acts(&daemon), late), watches).await;
        });
    }

    async fn looks(&self, more: usize) {
        let until = self.looks.get() + more;
        while self.looks.get() < until {
            Timer::after(Duration::from_millis(5)).await;
        }
    }

    async fn shows(&self, count: usize) -> Vec<Notice> {
        while self.shown.lock().unwrap().len() < count {
            Timer::after(Duration::from_millis(5)).await;
        }
        self.shown.lock().unwrap().clone()
    }

    async fn press(&self, daemon: &Connection, number: u32, action: &str) {
        let emitter = SignalEmitter::new(daemon, NOTICES).unwrap();
        Notices::action_invoked(&emitter, number, action).await.unwrap();
    }
}

const NOTICES: &str = "/org/freedesktop/Notifications";

/// A volume that fills up, whose trash is what fills it.
#[test]
fn the_user_is_told_once_and_can_empty_the_trash() {
    // Nobody is told of a volume in `/tmp`, so it is beside the test's own program.
    let [dir, _] = two_volumes();
    let place = dir.path().join("Disk");
    let film = trash_with_a_file(&place.join(format!(".Trash-{}", rustix::process::getuid().as_raw())));
    let mounts = dir.path().join("mountinfo");
    fs::write(&mounts, line(&place, &place, "/dev/sda1")).unwrap();
    let fills = Cell::new(false);
    let is_full = || fills.get() && film.exists();
    let desktop = Desktop::new(&mounts, None, &is_full);
    desktop.runs(async |daemon| {
        desktop.looks(3).await;
        assert_eq!(desktop.shows(0).await, []);
        fills.set(true);
        desktop.looks(5).await;
        let actions = ["empty-trash", "Empty Trash", "examine", "Examine"].map(String::from).to_vec();
        assert_eq!(
            desktop.shows(1).await,
            [(
                1,
                "“Disk” is almost full".into(),
                "500 MB left. Apps can fail to save when there is none.".into(),
                actions
            )]
        );
        desktop.press(daemon, 1, EMPTY).await;
        let asks = desktop.shows(2).await.remove(1);
        assert_eq!(asks.1, "Empty the trash on “Disk”?");
        assert_eq!(asks.2, format!("Everything in the trash on the disk at {} is deleted for good.", place.display()));
        assert!(film.exists(), "it asks before it deletes");
        desktop.press(daemon, 2, DELETE).await;
        assert_eq!(desktop.shows(3).await[2], (2, "closed".into(), String::new(), vec![]));
        assert!(!film.exists());
    });
}

/// Between the question and the answer, `change` puts something else where the trash was. It gets the volume's place, one like
/// it on another volume, and the list of mounts, and says where the user's file is after it.
fn nothing_goes_after(change: impl Fn(&Path, &Path, &Path) -> PathBuf) {
    let dirs = two_volumes();
    let [place, other] = dirs.each_ref().map(|dir| dir.path().join("Disk"));
    let user = rustix::process::getuid().as_raw();
    let data = place.join("home/data");
    trash_with_a_file(&data.join("Trash"));
    let others = ["home/data/Trash", &format!(".Trash-{user}")].map(|trash| trash_with_a_file(&other.join(trash)));
    let mounts = dirs[0].path().join("mountinfo");
    fs::write(&mounts, line(&place, &place, "/dev/sda1")).unwrap();
    let desktop = Desktop::new(&mounts, Some(&data), &|| true);
    desktop.runs(async |daemon| {
        assert!(desktop.shows(1).await[0].3.contains(&EMPTY.to_owned()));
        desktop.press(daemon, 1, EMPTY).await;
        desktop.shows(2).await;
        let own = change(&place, &other, &mounts);
        desktop.press(daemon, 2, DELETE).await;
        assert_eq!(desktop.shows(3).await[2].1, "The trash on “Disk” was not emptied");
        assert!(others.iter().all(|file| file.exists()), "what is on the other volume stays");
        assert!(own.exists(), "and what is not where it was");
    });
}

#[test]
fn a_link_that_comes_to_the_place_of_the_data_folder_leads_nowhere() {
    nothing_goes_after(|place, other, _| {
        fs::rename(place.join("home/data"), place.join("home/was")).unwrap();
        symlink(other.join("home/data"), place.join("home/data")).unwrap();
        place.join("home/was/Trash/files/letter")
    });
}

#[test]
fn a_link_above_the_data_folder_leads_nowhere_either() {
    nothing_goes_after(|place, other, _| {
        fs::rename(place.join("home"), place.join("was")).unwrap();
        symlink(other.join("home"), place.join("home")).unwrap();
        place.join("was/data/Trash/files/letter")
    });
}

#[test]
fn a_link_in_the_place_of_a_volume_leads_nowhere() {
    nothing_goes_after(|place, other, _| {
        let was = place.with_file_name("was");
        fs::rename(place, &was).unwrap();
        symlink(other, place).unwrap();
        was.join("home/data/Trash/files/letter")
    });
}

/// The user said yes to the one before.
#[test]
fn another_disk_with_the_same_name_keeps_its_trash() {
    nothing_goes_after(|place, other, mounts| {
        fs::write(mounts, line(other, other, "/dev/sda1")).unwrap();
        place.join("home/data/Trash/files/letter")
    });
}

/// It is on the same disk, and has its place there only since the question.
#[test]
fn a_mount_that_comes_after_the_question_keeps_its_trash() {
    let dirs = two_volumes();
    let [place, more] = dirs.each_ref().map(|dir| dir.path().join("Disk"));
    let own = format!(".Trash-{}", rustix::process::getuid().as_raw());
    let [asked, new] = [&place, &more].map(|place| trash_with_a_file(&place.join(&own)));
    let mounts = dirs[0].path().join("mountinfo");
    let line = |place: &Path| line(place, place, "/dev/sda1");
    fs::write(&mounts, line(&place)).unwrap();
    let is_full = || asked.exists();
    let desktop = Desktop::new(&mounts, None, &is_full);
    desktop.runs(async |daemon| {
        desktop.shows(1).await;
        desktop.press(daemon, 1, EMPTY).await;
        desktop.shows(2).await;
        fs::write(&mounts, line(&place) + &line(&more)).unwrap();
        desktop.press(daemon, 2, DELETE).await;
        assert_eq!(desktop.shows(3).await[2].1, "closed");
        assert!(!asked.exists() && new.exists());
    });
}

/// What the user sees of the trash at home when the data folder is `data` from the start on, and `begins` comes later.
fn offers(data: &Path, place: &Path, begins: impl Fn()) -> bool {
    let mounts = place.join("mountinfo");
    fs::write(&mounts, line(place, place, "/dev/sda1")).unwrap();
    let is_full = Cell::new(false);
    let fills = || is_full.get();
    let desktop = Desktop::new(&mounts, Some(data), &fills);
    let offers = Cell::new(false);
    desktop.runs(async |_| {
        desktop.looks(2).await;
        begins();
        is_full.set(true);
        offers.set(desktop.shows(1).await[0].3.contains(&EMPTY.to_owned()));
    });
    offers.get()
}

/// Else what it led to then would be the trash at home for good.
#[test]
fn a_link_that_is_there_from_the_start_leads_nowhere() {
    let [dir, _] = two_volumes();
    let top = dir.path();
    trash_with_a_file(&top.join("archive/data/Trash"));
    symlink(top.join("archive/data"), top.join("data")).unwrap();
    symlink(top.join("archive"), top.join("home")).unwrap();
    assert!(!offers(&top.join("data"), top, || ()));
    assert!(!offers(&top.join("home/data"), top, || ()));
    assert!(offers(&top.join("archive/data"), top, || ()));
}

#[test]
fn a_data_folder_that_comes_later_is_found() {
    let [dir, _] = two_volumes();
    let data = dir.path().join("data");
    assert!(offers(&data, dir.path(), || drop(trash_with_a_file(&data.join("Trash")))));
}

/// First the folder can not be searched, and then one thing in it can not be deleted.
#[test]
fn what_stays_in_the_trash_keeps_its_note_and_the_user_hears_of_it() {
    // The folder that the test's own program is in can be another user's, and shut for everybody else.
    let [_, dir] = two_volumes();
    let _anybody = AsAnybody::begin();
    let place = dir.path().join("Disk");
    let trash = place.join(format!(".Trash-{}", rustix::process::getuid().as_raw()));
    let letter = trash_with_a_file(&trash);
    fs::create_dir(trash.join("info")).unwrap();
    // The second one is of a program that moves its file next.
    let notes = ["letter", "coming"].map(|name| trash.join("info").join(format!("{name}.trashinfo")));
    notes.iter().for_each(|note| fs::write(note, "[Trash Info]").unwrap());
    let mounts = dir.path().join("mountinfo");
    fs::write(&mounts, line(&place, &place, "/dev/sda1")).unwrap();
    let rights = |mode| fs::set_permissions(trash.join("files"), fs::Permissions::from_mode(mode)).unwrap();
    rights(0o400);
    let desktop = Desktop::new(&mounts, None, &|| true);
    desktop.runs(async |daemon| {
        desktop.shows(1).await;
        desktop.press(daemon, 1, EMPTY).await;
        desktop.shows(2).await;
        desktop.press(daemon, 2, DELETE).await;
        let says = desktop.shows(3).await.remove(2);
        assert_eq!((&*says.1, says.3.len()), ("Not everything in the trash on “Disk” was deleted", 0));
        rights(0o700);
        assert!(letter.exists() && notes.iter().all(|note| note.exists()));
        let (shut, its) = (trash.join("files/shut"), trash.join("info/shut.trashinfo"));
        fs::create_dir(&shut).unwrap();
        fs::write(shut.join("page"), "text").unwrap();
        fs::write(&its, "[Trash Info]").unwrap();
        fs::set_permissions(&shut, fs::Permissions::from_mode(0o500)).unwrap();
        desktop.press(daemon, 2, EMPTY).await;
        desktop.shows(4).await;
        desktop.press(daemon, 4, DELETE).await;
        assert_eq!(desktop.shows(5).await[4].1, says.1);
        assert!(!letter.exists() && !notes[0].exists());
        assert!(shut.join("page").exists() && its.exists() && notes[1].exists());
        fs::set_permissions(&shut, fs::Permissions::from_mode(0o700)).unwrap();
    });
}

/// Two disks can have one name, and somebody can name one like a tag.
#[test]
fn a_question_says_which_disk_it_is_about() {
    let [one, other] = ["/run/media/a/Disk", "/mnt/Disk"].map(|place| asks(Some("Disk"), Path::new(place)));
    assert_eq!(one.title, "Empty the trash on “Disk”?");
    assert_ne!(one.text, other.text);
    assert_eq!(asks(None, Path::new("/")).title, "Empty the trash on your disk?");
    let named = asks(Some("<b>"), Path::new("/mnt/<b> & c")).text;
    assert_eq!(named, "Everything in the trash on the disk at /mnt/&lt;b&gt; &amp; c is deleted for good.");
}
