//! What the login screen shows of somebody before they log in. Their own session writes it, so it is read as something that
//! anybody can have written: a line of numbers, and bare pixels of which only the length is looked at.

use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    ops::RangeInclusive,
    path::PathBuf,
};

use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

/// Another number for each change of what is in it. One of another number is as if there were none.
const VERSION: u32 = 1;
/// The line of numbers is no longer.
const HEAD: u64 = 16 * 1024;
/// So many displays have a wallpaper of their own size.
pub const PAPERS: usize = 3;
/// The side of the picture of a user.
pub const FACE: u32 = 256;
/// The most pixels that a wallpaper has: those of 8K.
const PIXELS: u64 = 7680 * 4320;
/// Red, green and blue.
const DEPTH: u64 = 3;
/// The longest name of a region, and of a font.
const NAME: usize = 64;
/// How large text can be, in millionths of the usual size.
const SCALES: RangeInclusive<u32> = 200_000..=10_000_000;
/// The most that is said of displays.
const DISPLAYS: usize = 8 * 1024;

/// All but the pixels.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Look {
    /// What the user's side knows this one by.
    pub mark: u64,
    /// Whose names the days have, as in `LC_TIME`.
    pub region: String,
    /// The hours of the clock, or the region's.
    pub is_24_hours: Option<bool>,
    /// The font of the clock, or none for the usual one, and how large it is in millionths of the usual size.
    pub font: Option<(String, u32)>,
    /// How the displays are arranged, as in the user's settings.
    pub displays: String,
    /// Whether there is a picture of the user, which is [`FACE`] wide and high.
    pub has_face: bool,
    /// The wallpapers. None where the user keeps them to themselves.
    pub papers: Vec<Paper>,
}

/// The wallpaper of a display.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Paper {
    pub size: (u32, u32),
    /// Where the display is on the desktop, for one that has its part of a picture over all of them.
    pub at: Option<(i32, i32)>,
}

/// The line.
#[derive(Serialize, Deserialize)]
struct Head<L> {
    version: u32,
    look: L,
}

/// One of its pictures.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Part {
    Face,
    /// By its place in [`Look::papers`].
    Paper(usize),
}

fn length((width, height): (u32, u32)) -> u64 {
    u64::from(width) * u64::from(height) * DEPTH
}

fn wrong(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

impl Look {
    /// This one, if all of it is as it can be.
    fn checked(self) -> io::Result<Self> {
        let is_paper = |size: &(u32, u32)| size.0 > 0 && size.1 > 0 && u64::from(size.0) * u64::from(size.1) <= PIXELS;
        let is_letter = |letter: u8| letter.is_ascii_alphanumeric() || b"_.@-".contains(&letter);
        if self.papers.len() > PAPERS || !self.papers.iter().map(|paper| &paper.size).all(is_paper) {
            Err(wrong("its wallpapers are too large or too many"))
        } else if self.displays.len() > DISPLAYS {
            Err(wrong("it says too much of displays"))
        } else if self.font.as_ref().is_some_and(|(font, scale)| font.len() > NAME || !SCALES.contains(scale)) {
            Err(wrong("it names no font"))
        } else if self.region.len() > NAME || !self.region.bytes().all(is_letter) {
            Err(wrong("it names no region"))
        } else {
            Ok(self)
        }
    }

    fn face(&self) -> u64 {
        if self.has_face { length((FACE, FACE)) } else { 0 }
    }

    /// How many bytes its pixels are.
    fn pixels(&self) -> u64 {
        self.face() + self.papers.iter().map(|paper| length(paper.size)).sum::<u64>()
    }

    /// Where the pixels of a picture begin behind the line, and how many bytes they are.
    fn place(&self, part: Part) -> Option<(u64, u64)> {
        match part {
            Part::Face => self.has_face.then(|| (0, self.face())),
            Part::Paper(at) => {
                let before = self.papers.iter().take(at).map(|paper| length(paper.size)).sum::<u64>();
                Some((self.face() + before, length(self.papers.get(at)?.size)))
            }
        }
    }

    /// The size of a picture that it has.
    pub fn size(&self, part: Part) -> Option<(u32, u32)> {
        match part {
            Part::Face => self.has_face.then_some((FACE, FACE)),
            Part::Paper(at) => self.papers.get(at).map(|paper| paper.size),
        }
    }

    /// The first line of what comes.
    pub(crate) fn read(from: &mut impl BufRead) -> io::Result<Self> {
        let mut line = Vec::new();
        from.take(HEAD).read_until(b'\n', &mut line)?;
        let head: Head<Self> = serde_json::from_slice(&line)?;
        if head.version == VERSION { head.look.checked() } else { Err(wrong("it is of another version")) }
    }

    pub(crate) fn write(&self, to: &mut impl Write) -> io::Result<()> {
        to.write_all(&serde_json::to_vec(&Head { version: VERSION, look: self })?)?;
        to.write_all(b"\n")
    }
}

/// The files of all users, one for each: the line, the picture of the user and the wallpapers.
#[derive(Clone, Debug)]
pub(crate) struct Records {
    folder: PathBuf,
    /// Whose there can be.
    people: RangeInclusive<u32>,
}

impl Records {
    /// Without the files that a crash left half written.
    pub fn new(folder: PathBuf, people: RangeInclusive<u32>) -> Self {
        let files = std::fs::read_dir(&folder).into_iter().flatten().flatten();
        for file in files.filter(|file| file.file_name().as_encoded_bytes().starts_with(b".tmp")) {
            if let Err(error) = std::fs::remove_file(file.path()) {
                tracing::warn!(%error, "half a file stays");
            }
        }
        Self { folder, people }
    }

    fn path(&self, user: u32) -> PathBuf {
        self.folder.join(user.to_string())
    }

    /// Keeps what comes in place of what this user had. All of it, or nothing.
    pub fn keep(&self, user: u32, from: &mut impl BufRead) -> io::Result<()> {
        if !self.people.contains(&user) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let look = Look::read(from)?;
        let mut file = NamedTempFile::new_in(&self.folder)?;
        look.write(&mut file)?;
        // One more than there may be, to see whether there are too many.
        if io::copy(&mut from.take(look.pixels() + 1), &mut file)? != look.pixels() {
            return Err(wrong("it has more or fewer pixels than it says"));
        }
        file.persist(self.path(user))?;
        Ok(())
    }

    /// Whether the one of this user is that one.
    pub fn has(&self, user: u32, mark: u64) -> bool {
        let look = File::open(self.path(user)).and_then(|file| Look::read(&mut BufReader::new(file)));
        look.is_ok_and(|look| look.mark == mark)
    }

    /// Sends the line, and the pixels of a picture where one is asked for that there is.
    pub fn send(&self, user: u32, part: Option<Part>, to: &mut impl Write) -> io::Result<()> {
        let mut file = BufReader::new(File::open(self.path(user))?);
        let look = Look::read(&mut file)?;
        look.write(to)?;
        if let Some((begins, length)) = part.and_then(|part| look.place(part)) {
            let begins = file.stream_position()? + begins;
            file.seek(SeekFrom::Start(begins))?;
            io::copy(&mut file.take(length), to)?;
        }
        Ok(())
    }
}

/// What comes back for [`Records::send`].
pub(crate) fn receive(from: &mut impl BufRead, part: Option<Part>) -> io::Result<(Look, Vec<u8>)> {
    let look = Look::read(from)?;
    let length = part.and_then(|part| look.place(part)).map_or(0, |(_, length)| length);
    let mut pixels = Vec::new();
    from.take(length).read_to_end(&mut pixels)?;
    if pixels.len() as u64 == length { Ok((look, pixels)) } else { Err(wrong("it has fewer pixels than it says")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEO: u32 = 1000;
    const PEOPLE: RangeInclusive<u32> = LEO..=60_000;

    fn records() -> (tempfile::TempDir, Records) {
        let dir = tempfile::tempdir().unwrap();
        let records = Records::new(dir.path().into(), PEOPLE);
        (dir, records)
    }

    fn paper(size: (u32, u32)) -> Paper {
        Paper { size, at: None }
    }

    fn look() -> Look {
        let font = Some(("Inter".into(), 1_500_000));
        let displays = "[[display]]\nscale = 1.5\n".into();
        let papers = vec![Paper { size: (4, 2), at: Some((-4, 0)) }, paper((3, 3))];
        Look { region: "de_DE.UTF-8".into(), font, displays, has_face: true, papers, ..Look::default() }
    }

    /// As it is sent, with these many bytes of each picture.
    fn sent(look: &Look, bytes: [usize; 3]) -> Vec<u8> {
        let mut all = Vec::new();
        look.write(&mut all).unwrap();
        for (value, count) in (1..).zip(bytes) {
            all.extend(std::iter::repeat_n(value, count));
        }
        all
    }

    const WHOLE: [usize; 3] = [256 * 256 * 3, 24, 27];

    fn read(records: &Records, part: Option<Part>) -> io::Result<(Look, Vec<u8>)> {
        let mut answer = Vec::new();
        records.send(LEO, part, &mut answer)?;
        receive(&mut answer.as_slice(), part)
    }

    #[test]
    fn each_picture_is_found_in_it() {
        let (_dir, records) = records();
        assert!(read(&records, None).is_err(), "there is none yet");
        records.keep(LEO, &mut sent(&look(), WHOLE).as_slice()).unwrap();
        assert_eq!(read(&records, None).unwrap(), (look(), Vec::new()));
        assert!(records.has(LEO, look().mark) && !records.has(LEO, 1) && !records.has(LEO + 1, look().mark));
        for (value, (part, count)) in (1..).zip([Part::Face, Part::Paper(0), Part::Paper(1)].into_iter().zip(WHOLE)) {
            assert_eq!(read(&records, Some(part)).unwrap(), (look(), vec![value; count]), "{part:?}");
        }
        assert_eq!(read(&records, Some(Part::Paper(2))).unwrap(), (look(), Vec::new()), "there is no third one");
        // Whoever keeps theirs to themselves from now on leaves nothing behind.
        records.keep(LEO, &mut sent(&Look::default(), [0; 3]).as_slice()).unwrap();
        assert_eq!(read(&records, Some(Part::Paper(0))).unwrap(), (Look::default(), Vec::new()));
        assert!(std::fs::metadata(records.path(LEO)).unwrap().len() < HEAD);
    }

    #[test]
    fn what_is_not_as_it_says_changes_nothing() {
        let (dir, records) = records();
        records.keep(LEO, &mut sent(&look(), WHOLE).as_slice()).unwrap();
        let refused = |sent: Vec<u8>| {
            assert!(records.keep(LEO, &mut sent.as_slice()).is_err());
            assert_eq!(read(&records, None).unwrap().0, look());
        };
        refused(sent(&look(), [WHOLE[0], 24, 26]));
        refused(sent(&look(), [WHOLE[0], 24, 28]));
        refused(vec![b'['; 1 << 20]);
        refused(serde_json::to_vec(&Head { version: VERSION + 1, look: look() }).unwrap());
        for other in [
            Look { papers: vec![paper((1, 1)); 4], ..Look::default() },
            Look { papers: vec![paper((0, 9))], ..Look::default() },
            Look { papers: vec![paper((u32::MAX, u32::MAX))], ..Look::default() },
            Look { region: "../../etc".into(), ..Look::default() },
            Look { font: Some(("a".repeat(65), 1_000_000)), ..Look::default() },
            Look { font: Some(("Inter".into(), 1_000_000_000)), ..Look::default() },
            Look { displays: "#".repeat(9000), ..Look::default() },
        ] {
            refused(sent(&other, [0; 3]));
        }
        std::fs::write(dir.path().join(".tmpAbc"), "half").unwrap();
        Records::new(dir.path().into(), PEOPLE);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "nothing half written stays");
    }

    #[test]
    fn a_damaged_file_is_none() {
        let (_dir, records) = records();
        records.keep(LEO, &mut sent(&look(), WHOLE).as_slice()).unwrap();
        let whole = std::fs::read(records.path(LEO)).unwrap();
        std::fs::write(records.path(LEO), &whole[..whole.len() - 1]).unwrap();
        assert!(read(&records, Some(Part::Paper(1))).is_err());
        std::fs::write(records.path(LEO), "{}\n").unwrap();
        assert!(read(&records, None).is_err());
    }

    #[test]
    fn only_people_have_one() {
        let (_dir, records) = records();
        for user in [0, 999, 60_001, 65_534, 524_288] {
            assert!(records.keep(user, &mut sent(&Look::default(), [0; 3]).as_slice()).is_err(), "{user}");
        }
    }
}
