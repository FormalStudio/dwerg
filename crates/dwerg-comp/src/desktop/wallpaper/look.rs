//! What the login screen has of a user: a session leaves it with the curtain ([`dwerg_curtain`]), and the login screen's
//! compositor shows the wallpaper of whoever is about to log in.

use std::{
    env, fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::ErrorKind,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use dwerg_curtain::{FACE, Look, PAPERS, Part as Of};
use dwerg_settings::{Either, Fit, Hours, Picture};
use image::RgbImage;
use rustix::fs::{AtFlags, CWD, StatxAttributes, StatxFlags, statfs, statx};

use super::{Cache, Found, MEMORY, Part, Way, find, place, read};
use crate::{State, TimerId, desktop::upload::Pixels};

/// Whoever moves through wallpapers or displays is at the last one after so long.
const RESTS: Duration = Duration::from_secs(5);
/// How long after a failure it is tried again.
const AGAIN: Duration = Duration::from_secs(30);

/// Where the curtain listens, and what goes there.
#[derive(Debug, Default)]
pub(super) struct Curtain {
    pub socket: Option<PathBuf>,
    tells: Option<TimerId>,
    /// Counts what was to go there. Only the last of it still goes.
    told: Arc<AtomicU64>,
    /// Held while something goes there, so that nothing older comes after it.
    turn: Arc<Mutex<()>>,
    /// The user whose wallpaper the login screen shows.
    pub guest: Option<u32>,
}

/// All that a session's look is made from.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Own {
    region: String,
    is_24_hours: Option<bool>,
    face: Option<PathBuf>,
    paper: Option<(Picture, Way, Vec<Part>)>,
    cache: Option<Cache>,
}

/// File systems that have something else below them, which may be encrypted: eCryptfs, and FUSE with gocryptfs and others.
const OVER_OTHERS: [u32; 2] = [0xf15f, 0x6573_5546];

/// Whether nothing of a home folder may be outside of it: it is encrypted by itself, so that others who can read the disk read
/// nothing of it. One that says nothing of it is taken for such.
fn is_encrypted(home: &Path, is_homed: bool) -> bool {
    let attributes = statx(CWD, home, AtFlags::empty(), StatxFlags::BASIC_STATS).map(|is| is.stx_attributes);
    let is_over_another = statfs(home).map(|is| OVER_OTHERS.contains(&(is.f_type as u32)));
    is_homed
        || attributes.map_or(true, |all| all.contains(StatxAttributes::ENCRYPTED))
        || is_over_another.unwrap_or(true)
}

/// Which file it is, as it is now.
fn hash_file(path: &Path, into: &mut DefaultHasher) {
    let is = fs::metadata(path).map(|is| (is.dev(), is.ino(), is.size(), is.ctime(), is.ctime_nsec()));
    (path, is.ok()).hash(into);
}

fn bare(pixels: &[u8]) -> Vec<u8> {
    pixels.as_chunks::<4>().0.iter().flat_map(|[r, g, b, _]| [*r, *g, *b]).collect()
}

impl Own {
    /// What the curtain knows this one by. It is another one after an update that changes how it is made.
    fn mark(&self) -> u64 {
        let mut mark = DefaultHasher::new();
        (env!("CARGO_PKG_VERSION"), &self.region, self.is_24_hours).hash(&mut mark);
        self.face.iter().for_each(|face| hash_file(face, &mut mark));
        if let Some((picture, way, parts)) = &self.paper {
            (way, parts).hash(&mut mark);
            match picture {
                Either::This(colour) => colour.rgba().hash(&mut mark),
                Either::That(path) => hash_file(path, &mut mark),
            }
        }
        mark.finish()
    }

    /// Leaves it with the curtain unless that has it. Reads files and waits, so it is no work for the compositor's thread.
    fn tell(&self, socket: &Path) -> std::io::Result<()> {
        let mark = self.mark();
        if dwerg_curtain::has(socket, mark)? {
            return Ok(());
        }
        let face = self.face.as_ref().and_then(|path| {
            let picture =
                read(path, MEMORY).inspect_err(|error| tracing::warn!(%error, "no picture of the user")).ok()?;
            let part = Part { size: (FACE as i32, FACE as i32), place: None };
            Some(bare(&place::fill(&picture, Fit::Fill, &part, [0; 3])))
        });
        let (mut sizes, mut pictures) = (Vec::new(), Vec::new());
        let has_face = face.is_some();
        pictures.extend(face);
        if let Some((picture, way, parts)) = &self.paper {
            match find(picture, *way, parts, self.cache.clone()) {
                Ok(Found { mut kept, source }) => {
                    kept.extend(source.iter().flat_map(|by| by.missing.iter().map(|part| (*part, by.make(part)))));
                    for (_, pixels) in kept {
                        sizes.push(pixels.size);
                        pictures.push(bare(&pixels.data));
                    }
                }
                Err(error) => tracing::warn!(%error, "the login screen gets no wallpaper"),
            }
        }
        let look = Look { mark, region: self.region.clone(), is_24_hours: self.is_24_hours, has_face, papers: sizes };
        dwerg_curtain::looks(socket, &look, pictures)
    }
}

/// The best of these sizes for a display: its own, or else the largest of those that lose the least at the edges.
fn best(papers: &[(u32, u32)], (width, height): (i32, i32)) -> Option<usize> {
    let shape = |(width, height): (f64, f64)| (width / height).ln();
    let own = shape((width.into(), height.into()));
    let loses = |size: (u32, u32)| ((shape((size.0.into(), size.1.into())) - own).abs() * 100.).round() as u64;
    let is_own = |size: (u32, u32)| size == (width as u32, height as u32);
    let all = papers.iter().copied().enumerate();
    all.min_by_key(|(_, size)| (!is_own(*size), loses(*size), u64::MAX - u64::from(size.0) * u64::from(size.1)))
        .map(|(at, _)| at)
}

/// The wallpaper that this user's session has left, for each of these displays.
pub(super) fn of_guest(socket: &Path, user: u32, parts: &[Part]) -> std::io::Result<Found> {
    let none = || std::io::Error::new(std::io::ErrorKind::NotFound, "it has no wallpaper");
    let (look, _) = dwerg_curtain::look(socket, user, None)?;
    let make = |part: &Part| {
        let (at, wants) = (best(&look.papers, part.size).ok_or_else(none)?, (part.size.0 as u32, part.size.1 as u32));
        // It can have been left again since then, and each answer says what it is.
        let (look, pixels) = dwerg_curtain::look(socket, user, Some(Of::Paper(at)))?;
        let (width, height) = look.size(Of::Paper(at)).ok_or_else(none)?;
        let picture = RgbImage::from_raw(width, height, pixels).ok_or_else(none)?;
        let filled = if (width, height) == wants {
            image::DynamicImage::from(picture).into_rgba8()
        } else {
            place::fill(&picture.into(), Fit::Fill, part, [0; 3])
        };
        Ok((*part, Pixels { size: filled.dimensions(), data: filled.into_raw() }))
    };
    Ok(Found { kept: parts.iter().map(make).collect::<std::io::Result<_>>()?, source: None })
}

impl State {
    /// Something changed that the login screen shows of this user.
    pub(crate) fn look_changed(&mut self) {
        if self.desktop.wallpaper.curtain.socket.is_none() || self.is_login_screen() {
            return;
        }
        if let Some(timer) = self.desktop.wallpaper.curtain.tells.take() {
            self.cancel(timer);
        }
        let timer = self.after(RESTS, State::tell_look);
        self.desktop.wallpaper.curtain.tells = Some(timer);
    }

    fn tell_look(&mut self) {
        self.desktop.wallpaper.curtain.tells = None;
        let Some(socket) = self.desktop.wallpaper.curtain.socket.clone() else { return };
        let own = self.own_look();
        let Curtain { told: last, turn, .. } = &self.desktop.wallpaper.curtain;
        let (last, turn) = (last.clone(), turn.clone());
        let number = last.fetch_add(1, Ordering::Relaxed) + 1;
        let told = std::thread::Builder::new().name("look".into()).spawn(move || {
            loop {
                let told = {
                    let _turn = turn.lock().unwrap_or_else(PoisonError::into_inner);
                    if last.load(Ordering::Relaxed) != number {
                        break;
                    }
                    own.tell(&socket)
                };
                let Err(error) = told else { break };
                tracing::info!(%error, "the login screen has nothing new of this user");
                // It is not installed, or does not run.
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) {
                    break;
                }
                // What this user does not want to be seen any more may still be there.
                std::thread::sleep(AGAIN);
            }
        });
        if let Err(error) = told {
            tracing::warn!(%error, "no thread to tell the login screen on");
        }
    }

    fn own_look(&self) -> Own {
        let text = |name: &str| env::var(name).ok().filter(|value| !value.is_empty());
        let home = env::home_dir();
        let shows = self.settings.privacy.show_at_login.unwrap_or_else(|| {
            home.as_deref().is_some_and(|home| !is_encrypted(home, env::var_os("SYSTEMD_HOME").is_some()))
        });
        let outputs = self.outputs.lit();
        let mut parts = Vec::new();
        for part in outputs.iter().filter_map(|output| self.part_of(*output)) {
            if parts.len() < PAPERS && !parts.contains(&part) {
                parts.push(part);
            }
        }
        let wallpaper = &self.desktop.wallpaper;
        let paper = wallpaper.picture.clone().filter(|_| shows && !parts.is_empty());
        Own {
            region: text("LC_ALL").or_else(|| text("LC_TIME")).or_else(|| text("LANG")).unwrap_or_default(),
            is_24_hours: self.settings.clock.format.map(|hours| hours == Hours::Day),
            face: text("USER").and_then(|name| dwerg_settings::face(&name, home.as_deref().filter(|_| shows))),
            paper: paper.map(|(picture, way)| (picture, way, parts)),
            cache: wallpaper.cache.clone().map(|folder| Cache { folder, displays: outputs.len() }),
        }
    }

    /// Shows the wallpaper of this user behind the login screen, or the usual one for nobody.
    pub(crate) fn show_guest(&mut self, user: Option<u32>) {
        if self.desktop.wallpaper.curtain.guest != user {
            self.desktop.wallpaper.curtain.guest = user;
            self.renew_wallpaper();
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use std::os::unix::net::UnixListener;

    use dwerg_curtain::{Keeper, Nowhere};

    use super::{
        super::tests::{picture, way},
        *,
    };

    fn part(size: (i32, i32)) -> Part {
        Part { size, place: None }
    }

    /// The curtain, where this test is the user and the login screen.
    fn curtain(folder: &Path) -> (PathBuf, u32) {
        let (socket, me) = (folder.join("socket"), rustix::process::getuid().as_raw());
        let listener = UnixListener::bind(&socket).unwrap();
        let keeper = Keeper::new(folder.into(), me, me..=me, "a".into(), Nowhere);
        std::thread::spawn(move || dwerg_curtain::serve(&listener, keeper));
        (socket, me)
    }

    #[test]
    fn a_wallpaper_and_a_face_come_back_as_they_were() {
        let dir = tempfile::tempdir().unwrap();
        let (socket, me) = curtain(dir.path());
        let file = dir.path().join("picture.png");
        picture(80, 40).save(&file).unwrap();
        let sizes = [part((40, 20)), part((16, 16))];
        let paper = (Either::That(file.clone()), way(Fit::Fill), sizes.to_vec());
        let own = Own { region: "es_ES".into(), is_24_hours: None, face: Some(file), paper: Some(paper), cache: None };
        own.clone().tell(&socket).unwrap();
        let (look, face) = dwerg_curtain::look(&socket, me, Some(Of::Face)).unwrap();
        assert_eq!((look.region.as_str(), look.papers.as_slice()), ("es_ES", &[(40, 20), (16, 16)][..]));
        assert_eq!((&face[..3], &face[face.len() - 3..]), (&[255, 0, 0][..], &[0, 0, 255][..]));
        // Its own size, another one of the same shape, and one of another shape.
        let wanted = [part((40, 20)), part((20, 10)), part((10, 30))];
        let kept = of_guest(&socket, me, &wanted).unwrap().kept;
        assert_eq!(kept.iter().map(|(part, _)| *part).collect::<Vec<_>>(), wanted);
        for (part, pixels) in &kept {
            assert_eq!((pixels.size.0 as i32, pixels.size.1 as i32), part.size);
            assert_eq!(pixels.data.len() as i32, part.size.0 * part.size.1 * 4);
            assert_eq!((&pixels.data[..4], pixels.data.last_chunk()), (&[255, 0, 0, 255][..], Some(&[0, 0, 255, 255])));
        }
        // Who keeps it to themselves leaves nothing, and has the usual one.
        Own { paper: None, face: None, ..own }.tell(&socket).unwrap();
        assert!(of_guest(&socket, me, &wanted).is_err());
        assert!(!dwerg_curtain::look(&socket, me, None).unwrap().0.has_face);
    }

    #[test]
    fn a_home_that_says_nothing_of_itself_counts_as_encrypted() {
        let dir = tempfile::tempdir().unwrap();
        assert!(is_encrypted(&dir.path().join("none"), false));
        assert!(is_encrypted(dir.path(), true));
        assert!(!is_encrypted(dir.path(), false));
    }

    #[test]
    fn what_is_there_already_is_not_sent_again() {
        let dir = tempfile::tempdir().unwrap();
        let (socket, me) = curtain(dir.path());
        let file = dir.path().join("picture.png");
        picture(80, 40).save(&file).unwrap();
        let paper = (Either::That(file.clone()), way(Fit::Fill), vec![part((8, 4))]);
        let own = Own { region: String::new(), is_24_hours: Some(true), face: None, paper: Some(paper), cache: None };
        let left = || fs::metadata(dir.path().join(me.to_string())).unwrap().ino();
        own.clone().tell(&socket).unwrap();
        let first = left();
        own.clone().tell(&socket).unwrap();
        assert_eq!(left(), first);
        // Another picture in the same place.
        picture(60, 40).save(&file).unwrap();
        own.tell(&socket).unwrap();
        assert_ne!(left(), first);
    }

    #[test]
    fn a_display_gets_its_own_size_or_the_one_that_loses_least() {
        let papers = [(1920, 1080), (3840, 2160), (1080, 1920)];
        for (display, at) in [((1920, 1080), 0), ((2560, 1440), 1), ((1200, 1920), 2), ((1920, 1200), 1)] {
            assert_eq!(best(&papers, display), Some(at), "{display:?}");
        }
        assert_eq!(best(&[], (1920, 1080)), None);
    }
}
