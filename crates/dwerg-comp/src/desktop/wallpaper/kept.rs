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

use dwerg_settings::Fit;

use super::{MEMORY, place::Part};

/// How many are kept: two styles on two displays, and two of before.
const MOST: usize = 6;
/// Another number for each change of how they are made.
const MADE: u8 = 2;

/// The kept ones of a picture, as its file is now and placed in one way.
#[derive(PartialEq, Eq)]
pub(super) struct Kept {
    folder: PathBuf,
    /// Of the file's path, size and times.
    file: u64,
}

impl Kept {
    pub fn of(folder: &Path, picture: &Path, fit: Fit) -> io::Result<Self> {
        let is = fs::metadata(picture)?;
        let mut file = DefaultHasher::new();
        // The user can set the time of a change, but not that of its inode.
        let times = [is.mtime(), is.mtime_nsec(), is.ctime(), is.ctime_nsec()];
        (MADE, fit, picture, is.dev(), is.ino(), is.size(), times).hash(&mut file);
        Ok(Self { folder: folder.to_owned(), file: file.finish() })
    }

    fn path(&self, part: &Part) -> PathBuf {
        let mut name = DefaultHasher::new();
        (self.file, part).hash(&mut name);
        self.folder.join(format!("{:016x}.png", name.finish()))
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
        DirBuilder::new().recursive(true).mode(0o700).create(&self.folder)?;
        let file = NamedTempFile::new_in(&self.folder)?;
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
        let mut all: Vec<_> = fs::read_dir(&self.folder)?.filter_map(used).collect();
        all.sort_unstable_by(|a, b| b.cmp(a));
        all.iter().skip(MOST).try_for_each(|(_, path)| fs::remove_file(path))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use std::time::Duration;

    use dwerg_settings::Either;

    use super::{
        super::{load, tests::picture},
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
            load(&Either::That(self.file.clone()), Fit::Fill, &[Part::of(size)], Some(&self.folder))
                .unwrap()
                .remove(0)
                .1
                .data
        }

        fn kept(&self) -> Vec<PathBuf> {
            fs::read_dir(&self.folder).unwrap().map(|entry| entry.unwrap().path()).collect()
        }

        /// Has one other colour in what is kept, by which it is known.
        fn mark(&self) -> Vec<u8> {
            let green = [0, 200, 0, 255].repeat((SIZE.0 * SIZE.1) as usize);
            Kept::of(&self.folder, &self.file, Fit::Fill).unwrap().keep(&Part::of(SIZE), &green).unwrap();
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
        assert_eq!(desk.kept().len(), MOST);
        assert!(!old.exists());
    }

    #[test]
    fn without_a_place_to_keep_it_a_wallpaper_is_shown_all_the_same() {
        let mut desk = desk();
        let made = desk.load(SIZE);
        desk.folder = desk.dir.path().join("picture.png/no-folder");
        assert_eq!(desk.load(SIZE), made);
    }
}
