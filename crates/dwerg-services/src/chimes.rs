//! The short sounds of the desktop: one of the user's sound theme, or a file that an app names. PipeWire's own player plays
//! them. That is a process of its own, since the file of an app can be anything.

use std::{
    io,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};

use rustix::{
    event::{PollFd, PollFlags, poll},
    fs::OFlags,
    io::retry_on_intr,
    process::{Pid, PidfdFlags, pidfd_open},
    time::Timespec,
};

use crate::apps;

/// What GNOME plays when the volume has changed.
pub const VOLUME: &str = "audio-volume-change";
/// The theme that all of them fall back to.
const BASE: &str = "freedesktop";
const PLAYER: &str = "pw-play";
/// A sound that an app names can go on for ever.
const LONGEST: Duration = Duration::from_secs(10);
/// How many themes one can have below it, and how much of a file is read that says so.
const THEMES: usize = 16;
const INDEX: u64 = 64 << 10;
const PATH_LIMIT: usize = 4096;

/// A theme and a sound are each a single file name.
fn is_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && name.len() <= 255 && !name.contains('/')
}

/// One of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Chime {
    /// Of the theme, by its name.
    Named(Arc<str>),
    /// A file, by its whole path.
    File(Arc<Path>),
}

impl Chime {
    /// What a notification asks for. A name is no path, and a path is a whole one.
    pub fn wanted(file: Option<&str>, name: Option<&str>) -> Option<Self> {
        let path = file.filter(|file| file.len() <= PATH_LIMIT).and_then(|file| {
            if Path::new(file).is_absolute() {
                Some(PathBuf::from(file))
            } else if file.starts_with("file://") {
                url::Url::parse(file).ok()?.to_file_path().ok()
            } else {
                None
            }
        });
        path.map(|path| Self::File(path.into())).or_else(|| name.filter(|s| is_name(s)).map(|s| Self::Named(s.into())))
    }
}

/// Plays them.
#[derive(Clone, Debug)]
pub struct Player {
    program: PathBuf,
    folders: Vec<PathBuf>,
}

impl Player {
    /// With PipeWire's player and the themes of the session.
    pub fn of_session(variable: impl Fn(&str) -> Option<String>) -> Self {
        Self::new(PLAYER.into(), apps::data_folders("sounds", variable))
    }

    /// With another program, and the themes of these folders.
    pub fn new(program: PathBuf, folders: Vec<PathBuf>) -> Self {
        Self { program, folders }
    }

    /// Plays one, and is done when that is over. One that the theme does not have is no error.
    pub async fn play(self, chime: Chime, theme: String) -> io::Result<()> {
        blocking::unblock(move || {
            let file = match chime {
                Chime::Named(name) => find(&name, &theme, &self.folders),
                Chime::File(path) => std::fs::metadata(&path)?.is_file().then(|| path.to_path_buf()),
            };
            file.map_or(Ok(()), |file| run(&self.program, &file))
        })
        .await
    }
}

fn run(program: &Path, file: &Path) -> io::Result<()> {
    let mut command = Command::new(program);
    command.arg("--media-role=Notification").arg(file);
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    let is_over = || {
        let ends = pidfd_open(Pid::from_child(&child), PidfdFlags::empty())?;
        let longest = Timespec { tv_sec: LONGEST.as_secs() as i64, tv_nsec: 0 };
        retry_on_intr(|| poll(&mut [PollFd::new(&ends, PollFlags::IN)], Some(&longest)))
    };
    if is_over() != Ok(1) {
        child.kill()?;
        child.wait()?;
        return Ok(());
    }
    let ended = child.wait()?;
    if ended.success() { Ok(()) } else { Err(io::Error::other(format!("the player: {ended}"))) }
}

/// Try shorter names within each theme before moving to its parents. A disabled sound stops the search.
fn find(name: &str, theme: &str, folders: &[PathBuf]) -> Option<PathBuf> {
    if !is_name(name) {
        return None;
    }
    let mut themes = Vec::new();
    let mut pending = vec![theme.to_owned()];
    while let Some(theme) = pending.pop() {
        if !is_name(&theme) || themes.iter().any(|(seen, _)| seen == &theme) {
            continue;
        }
        let index = Index::read(&theme, folders);
        pending.extend(index.below.iter().rev().cloned());
        themes.push((theme, index));
        if themes.len() == THEMES {
            break;
        }
    }
    if themes.iter().all(|(theme, _)| theme != BASE) {
        themes.push((BASE.into(), Index::read(BASE, folders)));
    }
    for (theme, index) in &themes {
        let mut candidate = name;
        loop {
            for (within, folder) in index.within.iter().flat_map(|w| folders.iter().map(move |folder| (w, folder))) {
                let file = |ending: &str| folder.join(theme).join(within).join(format!("{candidate}.{ending}"));
                if let Some(ending) = ["disabled", "oga", "ogg", "wav"].into_iter().find(|it| file(it).is_file()) {
                    return (ending != "disabled").then(|| file(ending));
                }
            }
            let Some((shorter, _)) = candidate.rsplit_once('-') else { break };
            candidate = shorter;
        }
    }
    None
}

/// What a theme says of itself.
struct Index {
    /// The themes that it falls back to.
    below: Vec<String>,
    /// Its folders with sounds.
    within: Vec<String>,
}

impl Index {
    fn read(theme: &str, folders: &[PathBuf]) -> Self {
        let read = |folder: &PathBuf| {
            // It could be a pipe, which nobody would write to.
            let flags = OFlags::NONBLOCK.bits() as i32;
            let file =
                std::fs::File::options().read(true).custom_flags(flags).open(folder.join(theme).join("index.theme"));
            io::read_to_string(io::Read::take(file.ok()?, INDEX)).ok()
        };
        let text = folders.iter().find_map(read).unwrap_or_default();
        let lines = text.lines().skip_while(|line| line.trim() != "[Sound Theme]").skip(1);
        let lines: Vec<_> =
            lines.take_while(|line| !line.starts_with('[')).filter_map(|it| it.split_once('=')).collect();
        let list = |key: &str| -> Vec<String> {
            let value = lines.iter().find(|(name, _)| name.trim() == key).map_or("", |(_, value)| value);
            let is_inside = |name: &&str| (key == "Directories" && *name == ".") || name.split('/').all(is_name);
            value.split(',').map(str::trim).filter(is_inside).take(THEMES).map(str::to_owned).collect()
        };
        let within = Some(list("Directories")).filter(|within| !within.is_empty());
        Self { below: list("Inherits"), within: within.unwrap_or_else(|| vec!["stereo".into()]) }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use futures_lite::future::block_on;

    use super::*;

    fn write(folder: &Path, file: &str, text: &str) {
        let file = folder.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    #[test]
    fn a_sound_follows_the_theme_and_its_inheritance_order() {
        let (own, shared) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (own, shared) = (own.path(), shared.path());
        write(
            shared,
            "sea/index.theme",
            "[Sound Theme]\nName=Sea\nInherits=lake, sea\nDirectories=stereo,more\n[stereo]\nInherits=no\n",
        );
        write(shared, "lake/index.theme", "[Sound Theme]\nInherits=sea\n");
        for file in ["sea/more/bell.oga", "lake/stereo/bell.oga", "lake/stereo/dialog-warning.wav"] {
            write(shared, file, "");
        }
        for file in ["freedesktop/stereo/dialog.oga", "freedesktop/stereo/dialog-warning.oga", "no/stereo/wind.oga"] {
            write(shared, file, "");
        }
        write(own, "sea/stereo/quiet.disabled", "");
        write(shared, "freedesktop/stereo/quiet.oga", "");
        let folders = [own.to_owned(), shared.to_owned()];
        let found = |name, theme| {
            let file = find(name, theme, &folders)?;
            Some(file.strip_prefix(shared).unwrap().to_str().unwrap().to_owned())
        };
        assert_eq!(found("bell", "sea").as_deref(), Some("sea/more/bell.oga"));
        assert_eq!(found("dialog-warning", "sea").as_deref(), Some("lake/stereo/dialog-warning.wav"));
        assert_eq!(found("dialog-warning-battery", "sea").as_deref(), Some("lake/stereo/dialog-warning.wav"));
        assert_eq!(found("dialog-question", "sea").as_deref(), Some("freedesktop/stereo/dialog.oga"));
        assert_eq!(found("quiet", "sea"), None, "the user's own folder wants it not to be heard");
        assert_eq!(found("quiet", "none").as_deref(), Some("freedesktop/stereo/quiet.oga"));
        assert_eq!(found("wind", "sea"), None);
    }

    #[test]
    fn a_custom_theme_can_replace_or_disable_sounds_at_its_root() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        write(root, "__custom/index.theme", "[Sound Theme]\nDirectories=.\n");
        write(root, "__custom/bell.wav", "");
        write(root, "__custom/quiet.disabled", "");
        write(root, "freedesktop/stereo/quiet.oga", "");
        let folders = [root.to_owned()];
        assert_eq!(find("bell", "__custom", &folders), Some(root.join("__custom/bell.wav")));
        assert_eq!(find("quiet", "__custom", &folders), None);
    }

    #[test]
    fn a_shorter_name_in_the_selected_theme_beats_an_exact_parent_match() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        write(root, "sea/index.theme", "[Sound Theme]\nInherits=lake\n");
        write(root, "lake/stereo/message-new-email.oga", "");
        write(root, "sea/stereo/message.oga", "");
        let folders = [root.to_owned()];
        assert_eq!(find("message-new-email", "sea", &folders), Some(root.join("sea/stereo/message.oga")));
        write(root, "sea/stereo/message.disabled", "");
        assert_eq!(find("message-new-email", "sea", &folders), None);
    }

    #[test]
    fn a_theme_and_its_fallbacks_stay_in_the_sound_folders() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let folders = [root.join("sounds")];
        write(root, "other/stereo/bell.wav", "");
        write(root, "sounds/sea/index.theme", "[Sound Theme]\nInherits=../other\nDirectories=../../other/stereo\n");
        assert_eq!(find("bell", "../other", &folders), None);
        assert_eq!(find("bell", "sea", &folders), None);
        assert_eq!(find("bell", &root.join("other").to_string_lossy(), &folders), None);
        write(root, "sounds/sea/index.theme", "[Sound Theme]\nInherits=lake,river\n");
        write(root, "sounds/lake/index.theme", "[Sound Theme]\nInherits=sea,pond\n");
        write(root, "sounds/pond/stereo/bell.wav", "");
        write(root, "sounds/river/stereo/bell.wav", "");
        assert_eq!(find("bell", "sea", &folders), Some(root.join("sounds/pond/stereo/bell.wav")));
    }

    #[test]
    fn a_notification_names_a_file_or_a_sound_and_nothing_else() {
        let wanted = Chime::wanted;
        assert_eq!(wanted(Some("file:///a/b.oga"), Some("bell")), Some(Chime::File(Path::new("/a/b.oga").into())));
        assert_eq!(wanted(Some("file:///a/b%20c.oga"), None), Some(Chime::File(Path::new("/a/b c.oga").into())));
        assert_eq!(wanted(Some("https://localhost/b.oga"), Some("bell")), Some(Chime::Named("bell".into())));
        assert_eq!(wanted(Some("b.oga"), Some("bell")), Some(Chime::Named("bell".into())));
        assert_eq!(wanted(None, Some("../../bell")), None);
        assert_eq!(wanted(Some(""), Some("")), None);
    }

    #[test]
    fn the_player_is_given_the_file_and_how_it_ends_is_told() {
        let folder = tempfile::tempdir().unwrap();
        let at = |name: &str| folder.path().join(name);
        write(folder.path(), "freedesktop/stereo/bell.oga", "");
        let play = |script: &str, chime| {
            let program = at("player");
            write(folder.path(), "player", &format!("#!/bin/sh\n{script}\n"));
            std::fs::set_permissions(&program, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            block_on(Player::new(program, vec![folder.path().into()]).play(chime, "none".into()))
        };
        let bell = || Chime::Named("bell".into());
        play(&format!("echo \"$@\" > {}", at("said").display()), bell()).unwrap();
        let said = std::fs::read_to_string(at("said")).unwrap();
        assert_eq!(said, format!("--media-role=Notification {}\n", at("freedesktop/stereo/bell.oga").display()));
        play("exit 1", bell()).unwrap_err();
        play("exit 1", Chime::Named("wind".into())).unwrap();
        play("exit 1", Chime::File(folder.path().into())).unwrap();
        let begin = Instant::now();
        play("exec sleep 60", bell()).unwrap();
        assert!((LONGEST..LONGEST * 3).contains(&begin.elapsed()));
    }
}
