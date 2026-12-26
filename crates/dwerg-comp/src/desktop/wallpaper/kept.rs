//! Wallpapers as large as a display, kept in the cache folder. To read and scale the user's file again takes seconds with
//! some, at each start and each change of style.

use std::{
    fs::{self, DirBuilder, File},
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, BufWriter},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    time::SystemTime,
};

use image::{
    ExtendedColorType, ImageEncoder,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use tempfile::NamedTempFile;

use super::{MEMORY, Way, place::Part};

/// How many are kept for each display: one for each style, and one of before.
const EACH: usize = 3;
/// Another number for each change of how they are made.
const MADE: u8 = 3;

/// Where they are kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Cache {
    pub folder: PathBuf,
    /// How many displays there are.
    pub displays: usize,
}

impl Cache {
    /// One display has as many as two, so that a second one that comes and goes finds its own.
    fn most(&self) -> usize {
        EACH * self.displays.max(2)
    }
}

/// The kept ones of a picture, as its file is now and placed in one way.
#[derive(PartialEq, Eq)]
pub(super) struct Kept {
    cache: Cache,
    /// Of the file's path, size and times.
    file: u64,
}

impl Kept {
    pub fn of(cache: &Cache, picture: &Path, way: Way) -> io::Result<Self> {
        let is = fs::metadata(picture)?;
        let mut file = DefaultHasher::new();
        // The user can set the time of a change, but not that of its inode.
        let times = [is.mtime(), is.mtime_nsec(), is.ctime(), is.ctime_nsec()];
        (MADE, way, picture, is.dev(), is.ino(), is.size(), times).hash(&mut file);
        Ok(Self { cache: cache.clone(), file: file.finish() })
    }

    fn path(&self, part: &Part) -> PathBuf {
        let mut name = DefaultHasher::new();
        (self.file, part).hash(&mut name);
        self.cache.folder.join(format!("{:016x}.png", name.finish()))
    }

    /// The pixels of this one, if it is there and whole.
    pub fn read(&self, part: &Part) -> Option<Vec<u8>> {
        let path = self.path(part);
        let picture = super::read(&path, MEMORY).ok()?;
        if (picture.width() as i32, picture.height() as i32) != part.size {
            return None;
        }
        // Those that were used last stay.
        if let Err(error) = File::open(&path).and_then(|file| file.set_modified(SystemTime::now())) {
            tracing::debug!(%error, "a kept wallpaper has the time of its last use");
        }
        Some(picture.into_rgba8().into_raw())
    }

    /// Keeps one, which nothing can be seen through, and lets go of the oldest.
    pub fn keep(&self, part: &Part, data: &[u8]) -> io::Result<()> {
        DirBuilder::new().recursive(true).mode(0o700).create(&self.cache.folder)?;
        let file = NamedTempFile::new_in(&self.cache.folder)?;
        let colours: Vec<u8> = data.as_chunks::<4>().0.iter().flat_map(|[r, g, b, _]| [*r, *g, *b]).collect();
        PngEncoder::new_with_quality(BufWriter::new(&file), CompressionType::Fast, FilterType::Adaptive)
            .write_image(&colours, part.size.0 as u32, part.size.1 as u32, ExtendedColorType::Rgb8)
            .map_err(io::Error::other)?;
        file.persist(self.path(part))?;
        self.tidy()
    }

    /// Files that a crash left half written are among those that go.
    fn tidy(&self) -> io::Result<()> {
        let used = |entry: io::Result<fs::DirEntry>| {
            let entry = entry.ok()?;
            Some((entry.metadata().ok()?.modified().ok()?, entry.path()))
        };
        let mut all: Vec<_> = fs::read_dir(&self.cache.folder)?.filter_map(used).collect();
        all.sort_unstable_by(|a, b| b.cmp(a));
        all.iter().skip(self.cache.most()).try_for_each(|(_, path)| fs::remove_file(path))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use std::time::Duration;

    use dwerg_settings::{Either, Fit};

    use super::{
        super::{
            Ground, find,
            place::Place,
            tests::{load, picture, way},
        },
        *,
    };

    const SIZE: (i32, i32) = (40, 20);

    struct Desk {
        dir: tempfile::TempDir,
        file: PathBuf,
        folder: PathBuf,
    }

    /// With a wallpaper that is red on the left half and blue on the right one.
    fn desk() -> Desk {
        let dir = tempfile::tempdir().unwrap();
        let (file, folder) = (dir.path().join("picture.png"), dir.path().join("cache/wallpapers"));
        picture(80, 40).save(&file).unwrap();
        Desk { dir, file, folder }
    }

    impl Desk {
        /// What is shown at this size.
        fn load(&self, size: (i32, i32)) -> Vec<u8> {
            self.load_as(way(Fit::Fill), Part::of(size), 1)
        }

        fn load_as(&self, way: Way, part: Part, displays: usize) -> Vec<u8> {
            let cache = Cache { folder: self.folder.clone(), displays };
            load(&Either::That(self.file.clone()), way, &[part], Some(&cache)).unwrap().remove(0).1.data
        }

        fn kept(&self) -> Vec<PathBuf> {
            fs::read_dir(&self.folder).unwrap().map(|entry| entry.unwrap().path()).collect()
        }

        /// Has one other colour in what is kept, by which it is known.
        fn mark(&self) -> Vec<u8> {
            let green = [0, 200, 0, 255].repeat((SIZE.0 * SIZE.1) as usize);
            let cache = Cache { folder: self.folder.clone(), displays: 1 };
            Kept::of(&cache, &self.file, way(Fit::Fill)).unwrap().keep(&Part::of(SIZE), &green).unwrap();
            green
        }
    }

    #[test]
    fn a_wallpaper_is_made_once_and_is_the_same_from_the_cache() {
        let desk = desk();
        let made = desk.load(SIZE);
        assert_eq!(desk.kept().len(), 1);
        assert_eq!(desk.load(SIZE), made);
        let marked = desk.mark();
        assert_eq!(desk.load(SIZE), marked, "it is not made again");
        assert_ne!(desk.load((20, 20)), marked[..20 * 20 * 4], "another size is");
        assert_eq!(desk.kept().len(), 2);
        assert_eq!(fs::metadata(&desk.folder).unwrap().mode() & 0o777, 0o700);
    }

    #[test]
    fn another_picture_in_the_same_file_is_made_anew_also_with_the_time_of_the_old_one() {
        let desk = desk();
        let made = desk.load(SIZE);
        let time = fs::metadata(&desk.file).unwrap().modified().unwrap();
        desk.mark();
        // The clock that inodes have goes on in steps.
        std::thread::sleep(Duration::from_millis(20));
        let bytes = fs::read(&desk.file).unwrap();
        fs::write(&desk.file, bytes).unwrap();
        File::options().write(true).open(&desk.file).unwrap().set_modified(time).unwrap();
        assert_eq!(desk.load(SIZE), made);
    }

    #[test]
    fn a_kept_one_that_is_broken_or_of_another_size_is_made_anew() {
        let desk = desk();
        let made = desk.load(SIZE);
        let path = desk.kept().remove(0);
        let whole = fs::read(&path).unwrap();
        let mut wrong = whole.clone();
        let middle = wrong.len() / 2;
        wrong[middle] ^= 0xff;
        for bytes in [&[][..], &whole[..whole.len() / 2], &wrong] {
            fs::write(&path, bytes).unwrap();
            assert_eq!(desk.load(SIZE), made);
            assert_eq!(fs::read(&path).unwrap(), whole);
        }
        picture(10, 10).save(&path).unwrap();
        assert_eq!(desk.load(SIZE), made);
    }

    /// The process ends when a picture is shown and only a part of it is written.
    #[test]
    fn nothing_that_was_half_written_is_ever_taken_for_a_picture() {
        let desk = desk();
        let made = desk.load(SIZE);
        let path = desk.kept().remove(0);
        let whole = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        let mut half = NamedTempFile::new_in(&desk.folder).unwrap();
        std::io::Write::write_all(&mut half, &whole[..whole.len() / 2]).unwrap();
        half.keep().unwrap();
        let cache = Cache { folder: desk.folder.clone(), displays: 1 };
        let found = find(&Either::That(desk.file.clone()), way(Fit::Fill), &[Part::of(SIZE)], Some(cache)).unwrap();
        assert!(found.kept.is_empty());
        found.source.unwrap().make(&Part::of(SIZE));
        assert!(!path.exists(), "it is written after it was made, on its own");
        assert_eq!(desk.load(SIZE), made);
        assert_eq!(fs::read(&path).unwrap(), whole);
    }

    #[test]
    fn a_few_are_kept_and_those_that_were_used_last() {
        let desk = desk();
        let marked = desk.mark();
        let old = desk.folder.join(".tmp-of-a-crash");
        fs::write(&old, "half").unwrap();
        File::options().write(true).open(&old).unwrap().set_modified(SystemTime::UNIX_EPOCH).unwrap();
        for width in 1..=12 {
            std::thread::sleep(Duration::from_millis(20));
            desk.load((width, 10));
            assert_eq!(desk.load(SIZE), marked, "it was used");
        }
        assert_eq!(desk.kept().len(), 6);
        assert!(!old.exists());
    }

    #[test]
    fn four_displays_have_all_of_theirs_in_both_styles() {
        let desk = desk();
        let sizes = [10, 20, 30, 40, 50, 60, 70, 80].map(|width| Part::of((width, 10)));
        for part in sizes {
            std::thread::sleep(Duration::from_millis(20));
            desk.load_as(way(Fit::Fill), part, 4);
        }
        assert_eq!(desk.kept().len(), 8);
    }

    /// The same file at the same size, which is another picture all the same.
    #[test]
    fn one_that_is_placed_in_another_way_is_not_taken_for_it() {
        let desk = desk();
        let marked = desk.mark();
        assert_eq!(desk.load(SIZE), marked);
        let (part, fill) = (Part::of(SIZE), way(Fit::Fill));
        assert_ne!(desk.load_as(way(Fit::Centre), part, 1), marked, "the way");
        assert_ne!(desk.load_as(Way { ground: Ground([1, 2, 3]), ..fill }, part, 1), marked, "the colour behind it");
        let place = Place { at: (0, 0), size: SIZE, desktop: (80, 20), scale: 120 };
        assert_ne!(desk.load_as(fill, Part { place: Some(place), ..part }, 1), marked, "the place");
    }

    #[test]
    fn without_a_place_to_keep_it_a_wallpaper_is_shown_all_the_same() {
        let mut desk = desk();
        let made = desk.load(SIZE);
        desk.folder = desk.dir.path().join("picture.png/no-folder");
        assert_eq!(desk.load(SIZE), made);
    }
}
