//! What the helper that is root can be asked, and how it does it.
//!
//! It says [`READY`] and what pacman says. Whatever has to be fetched is fetched first. Then it says [`ASKS`] and waits for
//! [`GO`], so the side that has the user's cancel decides alone, and once, whether anything changes. [`CANCEL`] and an
//! input that ends are a no until then, and nothing after it.
//!
//! Packages that were built go through fspec's gate first, which writes each of them anew and says what of it acts before
//! anybody starts it. For that it is told [`BUILT_FROM`], and it [`ASKS_ABOUT`] what the gate found until it hears [`YES_TO`]
//! exactly that. pacman gets the archives of the gate and never a file of who asks. It takes the word of the other side for
//! what the user was shown and agreed to: that side has the user, and whoever gave it root's rights trusts it with that.

use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs::{self, DirBuilder},
    io::{self, BufRead, BufReader, Read},
    os::unix::{
        fs::{DirBuilderExt, symlink},
        process::CommandExt,
    },
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use fspec_gate::{Answer, Build, Built, Machine, Shown, check};
use rustix::process::{Pid, Signal, kill_process_group};
use serde::{Deserialize, Serialize};

use crate::{engine::direct::package_of, sources::alpm::is_name, transaction::spelled};

/// The helper has begun, so the user has been asked.
pub const READY: &str = "ready";
/// It would change the machine now.
pub const ASKS: &str = "commit?";
/// It may.
pub const GO: &str = "go";
/// It is to end.
pub const CANCEL: &str = "cancel";

/// Before a [`Told`] as JSON: what the packages were built from.
pub const BUILT_FROM: &str = "built-from ";
/// Before a list of [`fspec_gate::Unseen`] as JSON: somebody has to say yes to all of it.
pub const ASKS_ABOUT: &str = "asks-about ";
/// Before the [`fspec_gate::Unseen::id`] of each of these, in their order, with a space between them.
pub const YES_TO: &str = "yes-to ";
/// Before the reason for which the gate lets nobody install a package.
pub const REFUSED: &str = "refused: ";

/// The longest line that it hears. A [`Told`] is most of what there is to read of some packages of the AUR.
const LONGEST: u64 = 128 << 20;
/// How many bytes the files in a [`Told`] can have together, for it to fit into that however they are written in JSON.
pub(crate) const MOST_SHOWN: usize = 16 << 20;

/// What the helper is told of packages that were built.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Told {
    /// Those of the packages that are there only because something else needs them, so that they go when that does.
    pub needed: Vec<String>,
    /// What they were built from.
    pub recipes: Vec<Recipe>,
}

/// What packages of the AUR are built from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    /// The name of the script.
    pub base: String,
    /// Every package that it makes.
    pub names: Vec<String>,
    /// The files that the user was shown as text, by their names, with what was in them before anything was built.
    pub files: BTreeMap<String, String>,
}

/// Everything that it does, as its first argument. Each has an action of its own in
/// `packaging/store/org.dwerg.store.policy`.
pub const VERBS: [&str; 6] = ["install", "install-needed", "install-files", "remove", "take-back", "upgrade"];

/// Something that it does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// Installs packages of the repositories.
    Install {
        /// Which.
        names: Vec<String>,
        /// Whether something else needs them, so that they go when that does.
        needed: bool,
    },
    /// Installs packages that were built, from these files. Their paths are from the root on.
    Files(Vec<PathBuf>),
    /// Removes packages, and what was installed only for them.
    Remove(Vec<String>),
    /// Removes these packages and no other.
    TakeBack(Vec<String>),
    /// Fetches the lists and updates every package. There is no way to update one: Arch supports no other state than all of
    /// one day.
    Upgrade,
}

/// Reads what it was started with, and refuses whatever is not exactly one of these.
pub fn parse(arguments: &[String]) -> Result<Change, String> {
    let (verb, things) = arguments.split_first().ok_or("nothing to do")?;
    let names = || match things.iter().find(|name| !is_name(name)) {
        _ if things.is_empty() => Err("no package".to_owned()),
        Some(name) => Err(format!("{name:?} is no package")),
        None => Ok(things.to_vec()),
    };
    let files = || {
        let is_plain =
            |file: &Path| file.components().all(|it| matches!(it, Component::RootDir | Component::Normal(_)));
        let is_file = |file: &&String| {
            let file = Path::new(file);
            file.is_absolute() && is_plain(file) && package_of(file).is_some()
        };
        match things.iter().find(|file| !is_file(file)) {
            _ if things.is_empty() => Err("no file".to_owned()),
            Some(file) => Err(format!("{file:?} is no package")),
            None => Ok(things.iter().map(PathBuf::from).collect()),
        }
    };
    match &**verb {
        "install" => Ok(Change::Install { names: names()?, needed: false }),
        "install-needed" => Ok(Change::Install { names: names()?, needed: true }),
        "install-files" => Ok(Change::Files(files()?)),
        "remove" => Ok(Change::Remove(names()?)),
        "take-back" => Ok(Change::TakeBack(names()?)),
        "upgrade" if things.is_empty() => Ok(Change::Upgrade),
        _ => Err(format!("{verb:?} is nothing that this does")),
    }
}

/// Where the helper does its work.
#[derive(Clone, Debug)]
pub struct Place {
    /// The program.
    pub pacman: PathBuf,
    /// Where pacman has its records.
    pub database: PathBuf,
    /// A folder of its own.
    pub kept: PathBuf,
    /// The user who asks, whose files it takes.
    pub asker: Option<u32>,
}

/// Does it, and returns whether pacman did. `machine` is the one that the gate looks at.
pub fn serve(
    change: Change,
    place: &Place,
    machine: &Machine,
    input: impl Read + Send + 'static,
    say: &mut dyn FnMut(&str),
) -> io::Result<bool> {
    let words = Words::listen(input);
    say(READY);
    let (mut kept, mut needed) = (None, Vec::new());
    let mut fetch: Option<Vec<PathBuf>> = None;
    let options = |options: &[&str]| -> Vec<PathBuf> { options.iter().map(PathBuf::from).collect() };
    let (mut does, things): (_, Vec<PathBuf>) = match change {
        Change::Install { names, needed } => {
            let does = options(if needed { &["-S", "--needed", "--asdeps"] } else { &["-S", "--needed"] });
            fetch = Some([does.clone(), options(&["-w"])].concat());
            (does, names.into_iter().map(PathBuf::from).collect())
        }
        Change::Files(files) => {
            let told = words.hear(BUILT_FROM).ok_or_else(cancelled)?;
            let told: Told = serde_json::from_str(&told).map_err(io::Error::other)?;
            let folder = kept.insert(Kept::new(place, 0o700)?);
            let Some(files) = judged(&files, &told, &folder.0, place, machine, &words, say)? else { return Ok(false) };
            needed = told.needed;
            (options(&["-U"]), files)
        }
        Change::Remove(names) => (options(&["-Rs"]), names.into_iter().map(PathBuf::from).collect()),
        Change::TakeBack(names) => (options(&["-R"]), names.into_iter().map(PathBuf::from).collect()),
        Change::Upgrade => {
            // Into lists of its own: were pacman's newer than the packages, and this ended here, then the next package that
            // is installed would break the machine.
            let lists = kept.insert(Kept::new(place, 0o711)?).lists(&place.database)?;
            fetch = Some([options(&["-Syuw", "--dbpath"]), vec![lists]].concat());
            (options(&["-Syu"]), Vec::new())
        }
    };
    let end = |mut arguments: Vec<PathBuf>| {
        if !things.is_empty() {
            arguments.push("--".into());
            arguments.extend(things.iter().cloned());
        }
        arguments
    };
    if let Some(fetch) = fetch {
        let fetched = pacman(place, &end(fetch), say, Some(&words))?;
        if words.lock().stopped {
            return Err(cancelled());
        }
        if !fetched {
            return Ok(false);
        }
    }
    say(ASKS);
    if !words.may_go() {
        return Err(cancelled());
    }
    does = end(does);
    if !pacman(place, &does, say, None)? {
        return Ok(false);
    }
    // All of them have to come at once, and one call has one reason for all.
    let because = [options(&["-D", "--asdeps", "--"]), needed.iter().map(PathBuf::from).collect()].concat();
    Ok(needed.is_empty() || pacman(place, &because, say, None)?)
}

fn cancelled() -> io::Error {
    io::Error::other("cancelled")
}

/// Has the gate judge every one of these before any is installed, and returns its archives, or nothing if it refused one.
fn judged(
    files: &[PathBuf],
    told: &Told,
    folder: &Path,
    place: &Place,
    machine: &Machine,
    words: &Words,
    say: &mut dyn FnMut(&str),
) -> io::Result<Option<Vec<PathBuf>>> {
    let wrong = |why: String| io::Error::other(why);
    let mut packages: BTreeMap<&str, (&PathBuf, &Recipe, Shown)> = BTreeMap::new();
    for file in files {
        let name = package_of(file).ok_or_else(|| wrong(format!("{file:?} is no package")))?;
        let mut of = told.recipes.iter().filter(|recipe| recipe.names.iter().any(|it| it == name));
        let (Some(recipe), None) = (of.next(), of.next()) else {
            return Err(wrong(format!("nothing says what {name} was built from")));
        };
        let shown = recipe.files.iter().map(|(name, text)| (name.clone(), text.clone().into_bytes())).collect();
        // Two of one name could take the place of each other between the answer and the installation.
        if packages.insert(name, (file, recipe, shown)).is_some() {
            return Err(wrong(format!("{name} is there twice")));
        }
    }
    let is_known = |name: &String| packages.contains_key(&**name);
    let names = told.recipes.iter().flat_map(|recipe| recipe.names.iter().chain([&recipe.base]));
    if let Some(name) = names.chain(&told.needed).find(|name| !is_name(name)) {
        return Err(wrong(format!("{name:?} is no package")));
    }
    if let Some(name) = told.needed.iter().find(|name| !is_known(name)) {
        return Err(wrong(format!("{name} is not among them")));
    }
    let (mut ready, mut agreed) = (BTreeMap::new(), BTreeMap::<&str, String>::new());
    loop {
        let (mut asked, mut unseen) = (Vec::new(), Vec::new());
        for (&name, (file, recipe, shown)) in &packages {
            if words.lock().stopped {
                return Err(cancelled());
            }
            if ready.contains_key(name) {
                continue;
            }
            let build = Build { base: &recipe.base, names: &recipe.names };
            let built = Built { file, owner: place.asker, build };
            match check(&built, shown, folder, machine, agreed.get(name).map(String::as_str)) {
                Ok(Answer::Install(file)) => drop(ready.insert(name, file)),
                Ok(Answer::Ask(what)) => {
                    asked.push(name);
                    unseen.push(what);
                }
                Err(error) => {
                    say(&format!("{REFUSED}{name} is not installed: {}", spelled(&format!("{error:#}"), &[])));
                    return Ok(None);
                }
            }
        }
        if unseen.is_empty() {
            return Ok(Some(ready.into_values().collect()));
        }
        say(&format!("{ASKS_ABOUT}{}", serde_json::to_string(&unseen).map_err(io::Error::other)?));
        let yes = words.hear(YES_TO).ok_or_else(cancelled)?;
        agreed = asked.into_iter().zip(yes.split(' ').map(str::to_owned)).collect();
    }
}

/// Runs pacman and passes on what it says. It is read here to the end: pacman that writes to nobody dies, and leaves its
/// lock and maybe half a package.
fn pacman(place: &Place, arguments: &[PathBuf], say: &mut dyn FnMut(&str), words: Option<&Words>) -> io::Result<bool> {
    let (says, said) = io::pipe()?;
    // To a pipe it writes only once it has 4096 bytes, which is after the download of all but the largest updates.
    // Whoever began this in the background of a shell had SIGINT ignored, which all that comes after inherits.
    let mut command = Command::new("/usr/bin/env");
    command
        .args(["--default-signal=INT", "/usr/bin/stdbuf", "--output=L"])
        .arg(&place.pacman)
        .args(["--noconfirm", "--color=never"].map(OsStr::new))
        // What only changes its records has no bar, and knows no word against one.
        .args((arguments.first() != Some(&PathBuf::from("-D"))).then_some("--noprogressbar"))
        .args(arguments);
    command.env_clear().env("PATH", "/usr/local/sbin:/usr/local/bin:/usr/bin").env("LC_ALL", "C.UTF-8");
    // It downloads in a process of its own, and waits for that one whatever it is told. A terminal tells both as well.
    command.process_group(0);
    command.current_dir("/").stdin(Stdio::null()).stdout(said.try_clone()?).stderr(said);
    let mut child = {
        let mut state = words.map(Words::lock);
        if state.as_ref().is_some_and(|state| state.stopped) {
            return Ok(false);
        }
        let child = command.spawn()?;
        if let Some(state) = &mut state {
            state.running = Some(Pid::from_child(&child));
        }
        child
    };
    // It has the ends that are written to.
    drop(command);
    for line in BufReader::new(says).split(b'\n') {
        say(&String::from_utf8_lossy(&line?));
    }
    // From here on its number can become another's.
    if let Some(words) = words {
        words.lock().running = None;
    }
    Ok(child.wait()?.success())
}

/// What the other side has said.
struct Words(Arc<(Mutex<Said>, Condvar)>);

#[derive(Default)]
struct Said {
    stopped: bool,
    goes: bool,
    /// Nothing more comes.
    ended: bool,
    /// What it was told and has not looked at.
    told: Option<String>,
    /// What a stop ends.
    running: Option<Pid>,
}

impl Words {
    fn listen(input: impl Read + Send + 'static) -> Self {
        let words = Self(Arc::default());
        let heard = Self(words.0.clone());
        std::thread::spawn(move || {
            let mut input = BufReader::new(input);
            while let Some(line) = line(&mut input) {
                if line == GO {
                    heard.lock().goes = true;
                } else if line == CANCEL {
                    heard.stop();
                } else if heard.lock().told.replace(line).is_some() {
                    // Each is waited for, so whoever sends one more does not know what this does.
                    break;
                }
                heard.0.1.notify_all();
            }
            heard.lock().ended = true;
            heard.stop();
            heard.0.1.notify_all();
        });
        words
    }

    fn lock(&self) -> MutexGuard<'_, Said> {
        self.0.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends what may still be ended. One signal is lost on a process that is about to start another one, so it is told until it has
    /// ended: it only downloads.
    fn stop(&self) {
        loop {
            let mut said = self.lock();
            said.stopped |= !said.goes;
            let Some(pid) = said.running.filter(|_| said.stopped) else { return };
            let _ = kill_process_group(pid, Signal::INT);
            drop(said);
            std::thread::sleep(Duration::from_millis(300));
        }
    }

    /// Waits for a word that begins like this, and returns the rest of it. Any other is none.
    fn hear(&self, begin: &str) -> Option<String> {
        let nothing_yet = |said: &mut Said| said.told.is_none() && !said.stopped && !said.ended;
        let mut said = self.0.1.wait_while(self.lock(), nothing_yet).unwrap_or_else(PoisonError::into_inner);
        let told = said.told.take().filter(|_| !said.stopped)?;
        told.strip_prefix(begin).map(str::to_owned)
    }

    fn may_go(&self) -> bool {
        let said = self.0.1.wait_while(self.lock(), |said| !said.goes && !said.stopped);
        let said = said.unwrap_or_else(PoisonError::into_inner);
        said.goes && !said.stopped
    }
}

/// The next line, unless it is longer than any that means something, or was cut off.
fn line(input: &mut impl BufRead) -> Option<String> {
    let mut line = Vec::new();
    input.take(LONGEST).read_until(b'\n', &mut line).ok()?;
    line.pop_if(|end| *end == b'\n')?;
    String::from_utf8(line).ok()
}

/// A folder for as long as it is needed.
struct Kept(PathBuf);

impl Kept {
    fn new(place: &Place, mode: u32) -> io::Result<Self> {
        let folder = place.kept.join(std::process::id().to_string());
        // Whom pacman downloads as has to get through it, and through one with lists.
        DirBuilder::new().recursive(true).mode(0o755).create(&place.kept)?;
        // One of the same name was left by a helper that is long gone.
        let _ = fs::remove_dir_all(&folder);
        DirBuilder::new().mode(mode).create(&folder)?;
        Ok(Self(folder))
    }

    /// Records for pacman in which the packages are those of the machine and the lists are new.
    fn lists(&self, database: &Path) -> io::Result<PathBuf> {
        let lists = self.0.join("lists");
        DirBuilder::new().mode(0o755).create(&lists)?;
        symlink(database.join("local"), lists.join("local"))?;
        Ok(lists)
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
