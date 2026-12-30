//! What the login screen has of a user: a session leaves it with the curtain ([`dwerg_curtain`]), and the login screen's
//! compositor shows the wallpaper of whoever is about to log in.

use std::{
    env, fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::ErrorKind,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use dwerg_curtain::{FACE, Look, PAPERS, Paper, Part as Of};
use dwerg_settings::{Either, Fit, Hours, Picture};
use image::RgbImage;
use smithay::reexports::calloop::channel::{Event, channel};

use super::{Cache, Found, MEMORY, Part, Way, find, place, read};
use crate::{State, TimerId, desktop::upload::Pixels};

/// Whoever moves through wallpapers or displays is at the last one after so long.
const RESTS: Duration = Duration::from_secs(5);
/// How long after a failure it is tried again.
const AGAIN: Duration = Duration::from_secs(30);
/// The service restarts after one second. Give it another second to answer before logout.
const BACK: Duration = Duration::from_millis(250);
const TRIES: u32 = 9;

/// Where the curtain listens, and what goes there.
#[derive(Debug, Default)]
pub(super) struct Curtain {
    pub socket: Option<PathBuf>,
    tells: Option<TimerId>,
    turn: Turn,
    /// A session from GDM can have the socket's name without ever having a curtain.
    was_there: bool,
    /// Only the curtain can confirm that it has all that changed.
    is_told: bool,
    /// The user whose wallpaper the login screen shows.
    pub guest: Option<u32>,
}

/// What goes to the curtain is numbered. Only the last of it still goes, and nothing older comes after it.
#[derive(Clone, Debug, Default)]
struct Turn {
    number: u64,
    last: Arc<AtomicU64>,
    goes: Arc<Mutex<()>>,
}

impl Turn {
    fn next(&mut self) -> Self {
        self.number = self.last.fetch_add(1, Ordering::Relaxed) + 1;
        self.clone()
    }

    /// Held while something goes there. None once there is something newer.
    fn take(&self) -> Option<MutexGuard<'_, ()>> {
        let goes = self.goes.lock().unwrap_or_else(PoisonError::into_inner);
        (self.last.load(Ordering::Relaxed) == self.number).then_some(goes)
    }
}

/// All that a session's look is made from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Own {
    region: String,
    is_24_hours: Option<bool>,
    font: (String, u32),
    displays: String,
    face: Option<PathBuf>,
    paper: Option<(Picture, Way, Vec<Part>)>,
    cache: Option<Cache>,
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
        (env!("CARGO_PKG_VERSION"), &self.region, self.is_24_hours, &self.font, &self.displays).hash(&mut mark);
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
    /// Pictures are made outside of the turn: whoever takes them back does not wait for that. Says whether it was its turn.
    fn tell(&self, socket: &Path, turn: &Turn) -> std::io::Result<bool> {
        let mark = self.mark();
        {
            let Some(_goes) = turn.take() else { return Ok(false) };
            if dwerg_curtain::has(socket, mark)? {
                return Ok(true);
            }
        }
        let face = self.face.as_ref().and_then(|path| {
            let picture =
                read(path, MEMORY).inspect_err(|error| tracing::warn!(%error, "no picture of the user")).ok()?;
            let part = Part { size: (FACE as i32, FACE as i32), place: None };
            Some(bare(&place::fill(&picture, Fit::Fill, &part, [0; 3])))
        });
        let (mut papers, mut pictures) = (Vec::new(), Vec::new());
        let has_face = face.is_some();
        pictures.extend(face);
        if let Some((picture, way, parts)) = &self.paper {
            match find(picture, *way, parts, self.cache.clone()) {
                Ok(Found { mut kept, source }) => {
                    kept.extend(source.iter().flat_map(|by| by.missing.iter().map(|part| (*part, by.make(part)))));
                    for (part, pixels) in kept {
                        papers.push(Paper { size: pixels.size, at: part.place.map(|place| place.at) });
                        pictures.push(bare(&pixels.data));
                    }
                }
                Err(error) => tracing::warn!(%error, "the login screen gets no wallpaper"),
            }
        }
        let look = Look {
            mark,
            region: self.region.clone(),
            is_24_hours: self.is_24_hours,
            font: Some(self.font.clone()),
            displays: self.displays.clone(),
            has_face,
            papers,
        };
        let Some(_goes) = turn.take() else { return Ok(false) };
        dwerg_curtain::looks(socket, &look, pictures).map(|()| true)
    }
}

/// The best of these for a display: the one of its own size, and of its own place where a picture goes over all displays, or
/// else the largest of those that lose the least at the edges.
fn best(papers: &[Paper], part: &Part) -> Option<usize> {
    let (width, height) = part.size;
    let shape = |(width, height): (f64, f64)| (width / height).ln();
    let own = shape((width.into(), height.into()));
    let loses = |size: (u32, u32)| ((shape((size.0.into(), size.1.into())) - own).abs() * 100.).round() as u64;
    let is_own = |size: (u32, u32)| size == (width as u32, height as u32);
    let is_there = |paper: &Paper| paper.at == part.place.map(|place| place.at);
    let all = papers.iter().enumerate();
    let area = |size: (u32, u32)| u64::from(size.0) * u64::from(size.1);
    all.min_by_key(|(_, it)| (!is_own(it.size), loses(it.size), u64::MAX - area(it.size), !is_there(it)))
        .map(|(at, _)| at)
}

/// The wallpaper that this user's session has left, for each of these displays.
pub(super) fn of_guest(socket: &Path, user: u32, parts: &[Part]) -> std::io::Result<Found> {
    let none = || std::io::Error::new(std::io::ErrorKind::NotFound, "it has no wallpaper");
    let (look, _) = dwerg_curtain::look(socket, user, None)?;
    let make = |part: &Part| {
        let (at, wants) = (best(&look.papers, part).ok_or_else(none)?, (part.size.0 as u32, part.size.1 as u32));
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
    /// It can come back between startup, the privacy change and logout, before any update has run.
    pub(crate) fn notice_curtain(&mut self) {
        let curtain = &mut self.desktop.wallpaper.curtain;
        if !curtain.was_there && curtain.socket.as_deref().is_some_and(Path::exists) {
            curtain.was_there = true;
        }
    }

    /// Something changed that the login screen shows of this user.
    pub(crate) fn look_changed(&mut self) {
        if self.desktop.wallpaper.curtain.socket.is_none() || self.is_login_screen() {
            return;
        }
        if let Some(timer) = self.desktop.wallpaper.curtain.tells.take() {
            self.cancel(timer);
        }
        // What is not to be seen any more goes at once, or the session could end before that.
        let rests = if self.shows_at_login() {
            RESTS
        } else {
            self.notice_curtain();
            Duration::ZERO
        };
        let timer = self.after(rests, State::tell_look);
        let curtain = &mut self.desktop.wallpaper.curtain;
        (curtain.tells, curtain.is_told) = (Some(timer), false);
    }

    fn tell_look(&mut self) {
        self.desktop.wallpaper.curtain.tells = None;
        // It can have been asked for before this was known to be the login screen.
        if self.is_login_screen() {
            return;
        }
        let Some(socket) = self.desktop.wallpaper.curtain.socket.clone() else { return };
        let own = self.own_look();
        let (tell, told) = channel();
        let heard = self.handle.insert_source(told, |event, (), state: &mut Self| {
            let curtain = &mut state.desktop.wallpaper.curtain;
            let Event::Msg(number) = event else { return };
            curtain.was_there = true;
            if number == curtain.turn.number && curtain.tells.is_none() {
                curtain.is_told = true;
                state.check_last_picture();
            }
        });
        if let Err(error) = heard {
            return tracing::warn!(%error, "the login screen has nothing new of this user");
        }
        let withdrawing = !self.is_look_private();
        let turn = self.desktop.wallpaper.curtain.turn.next();
        let told = std::thread::Builder::new().name("look".into()).spawn(move || {
            let mut away = 0;
            loop {
                match own.tell(&socket, &turn) {
                    Ok(true) => break,
                    Ok(false) => return,
                    Err(error) => {
                        tracing::info!(%error, "the login screen has nothing new of this user");
                        let missing = matches!(error.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused);
                        if missing || withdrawing {
                            away += 1;
                            if away < TRIES {
                                std::thread::sleep(BACK);
                                continue;
                            }
                            if missing && !withdrawing {
                                return;
                            }
                        }
                    }
                }
                // What this user does not want to be seen any more may still be there.
                std::thread::sleep(AGAIN);
            }
            tell.send(turn.number).ok();
        });
        if let Err(error) = told {
            tracing::warn!(%error, "no thread to tell the login screen on");
        }
    }

    /// Whether the login screen cannot show anything that this user keeps to themselves.
    pub(crate) fn is_look_private(&self) -> bool {
        let curtain = &self.desktop.wallpaper.curtain;
        self.is_login_screen() || self.shows_at_login() || !curtain.was_there || curtain.is_told
    }

    /// A withdrawal can already be on the slow retry when the session ends.
    pub(crate) fn withdraw_at_logout(&mut self) -> Duration {
        if self.is_look_private() {
            return Duration::ZERO;
        }
        if let Some(timer) = self.desktop.wallpaper.curtain.tells.take() {
            self.cancel(timer);
        }
        self.tell_look();
        BACK * TRIES
    }

    /// Whether the login screen has the wallpaper of this user.
    pub(crate) fn shows_at_login(&self) -> bool {
        let shown = self.settings.privacy.show_at_login;
        shown.unwrap_or_else(|| dwerg_settings::shows_at_login(|name| env::var_os(name)))
    }

    fn own_look(&self) -> Own {
        let text = |name: &str| env::var(name).ok().filter(|value| !value.is_empty());
        let home = env::home_dir();
        let (shows, fonts) = (self.shows_at_login(), &self.settings.fonts);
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
            font: (
                fonts.family().unwrap_or_default(),
                (fonts.text_scale() * self.settings.accessibility.text() * 1e6).round() as u32,
            ),
            displays: self.settings.displays(),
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
        let own = Own {
            region: "es_ES".into(),
            face: Some(file),
            paper: Some(paper),
            font: (String::new(), 1_000_000),
            ..Own::default()
        };
        own.clone().tell(&socket, &Turn::default()).unwrap();
        let (look, face) = dwerg_curtain::look(&socket, me, Some(Of::Face)).unwrap();
        let sizes: Vec<_> = look.papers.iter().map(|paper| paper.size).collect();
        assert_eq!((look.region.as_str(), sizes.as_slice()), ("es_ES", &[(40, 20), (16, 16)][..]));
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
        Own { paper: None, face: None, ..own }.tell(&socket, &Turn::default()).unwrap();
        assert!(of_guest(&socket, me, &wanted).is_err());
        assert!(!dwerg_curtain::look(&socket, me, None).unwrap().0.has_face);
    }

    #[test]
    fn what_is_there_already_is_not_sent_again() {
        let dir = tempfile::tempdir().unwrap();
        let (socket, me) = curtain(dir.path());
        let file = dir.path().join("picture.png");
        picture(80, 40).save(&file).unwrap();
        let paper = (Either::That(file.clone()), way(Fit::Fill), vec![part((8, 4))]);
        let own =
            Own { is_24_hours: Some(true), paper: Some(paper), font: (String::new(), 1_000_000), ..Own::default() };
        let left = || fs::metadata(dir.path().join(me.to_string())).unwrap().ino();
        own.clone().tell(&socket, &Turn::default()).unwrap();
        let first = left();
        own.clone().tell(&socket, &Turn::default()).unwrap();
        assert_eq!(left(), first);
        // Another picture in the same place.
        picture(60, 40).save(&file).unwrap();
        own.tell(&socket, &Turn::default()).unwrap();
        assert_ne!(left(), first);
    }

    /// The user takes the pictures back after the first check, before the curtain answers.
    #[test]
    fn a_turn_can_end_while_the_curtain_checks_the_mark() {
        use std::io::{Read, Write};

        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("socket");
        let listener = UnixListener::bind(&socket).unwrap();
        let mut turn = Turn::default();
        let older = turn.next();
        let curtain = std::thread::spawn(move || {
            let (mut client, _) = listener.accept().unwrap();
            client.read_to_end(&mut Vec::new()).unwrap();
            turn.next();
            client.write_all(b"false").unwrap();
        });
        assert!(!Own::default().tell(&socket, &older).unwrap());
        curtain.join().unwrap();
    }

    #[test]
    fn nothing_older_comes_after_what_was_said_last() {
        let dir = tempfile::tempdir().unwrap();
        let (socket, me) = curtain(dir.path());
        let paper = Some((Either::This("#336699".to_owned().try_into().unwrap()), way(Fit::Fill), vec![part((8, 4))]));
        let shows = Own { paper, font: (String::new(), 1_000_000), ..Own::default() };
        let hides = Own { paper: None, ..shows.clone() };
        let mut turn = Turn::default();
        let (older, newer) = (turn.next(), turn.next());
        assert!(hides.tell(&socket, &newer).unwrap());
        assert!(!shows.tell(&socket, &older).unwrap());
        assert!(dwerg_curtain::look(&socket, me, None).unwrap().0.papers.is_empty());
    }

    #[test]
    fn a_display_gets_its_own_size_or_the_one_that_loses_least() {
        let papers = [(1920, 1080), (3840, 2160), (1080, 1920)].map(|size| Paper { size, at: None });
        for (display, at) in [((1920, 1080), 0), ((2560, 1440), 1), ((1200, 1920), 2), ((1920, 1200), 1)] {
            assert_eq!(best(&papers, &part(display)), Some(at), "{display:?}");
        }
        assert_eq!(best(&[], &part((1920, 1080))), None);
    }

    /// One picture over two displays of one size, of which each has its half again.
    #[test]
    fn displays_of_one_size_get_the_parts_of_their_places() {
        let dir = tempfile::tempdir().unwrap();
        let (socket, me) = curtain(dir.path());
        let file = dir.path().join("picture.png");
        picture(80, 20).save(&file).unwrap();
        let place = |x| Some(place::Place { at: (x, 0), size: (40, 20), desktop: (80, 20), scale: 120 });
        let parts = [0, 40].map(|x| Part { size: (40, 20), place: place(x) });
        let paper = Some((Either::That(file), way(Fit::Span), parts.to_vec()));
        Own { paper, font: (String::new(), 1_000_000), ..Own::default() }.tell(&socket, &Turn::default()).unwrap();
        for (part, colour) in parts.iter().zip([[255, 0, 0], [0, 0, 255]]) {
            let kept = of_guest(&socket, me, &[*part]).unwrap().kept;
            assert_eq!((kept[0].0, &kept[0].1.data[..3]), (*part, &colour[..]));
        }
    }
}
