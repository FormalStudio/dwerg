//! Pictures as they have to be, a set for each work package and architecture, since the two architectures need not round
//! alike.

use std::{
    fs::{self, File},
    path::Path,
};

use crate::Image;

const GOLDEN: &str = "tests/golden";
/// Pictures wait here until all tests of a `just bless` have passed.
const BLESSED: &str = "artifacts/blessed";

/// Compares a picture with its golden one, or keeps it for `just bless`. `golden!` calls this.
pub fn check(package: &str, name: &str, image: &Image) -> Result<(), String> {
    let bless = std::env::var_os("DWERG_BLESS").is_some_and(|v| v == "1");
    check_in(crate::root(), package, name, image, bless)
}

fn check_in(root: &Path, package: &str, name: &str, image: &Image, bless: bool) -> Result<(), String> {
    let file = format!("{package}/{}/{name}.png", std::env::consts::ARCH);
    let artifact = root.join("artifacts/golden").join(&file);
    let different = artifact.with_extension("different.png");
    if different.exists() {
        fs::remove_file(&different).map_err(|e| e.to_string())?;
    }
    if bless {
        return write(&root.join(BLESSED).join(&file), image);
    }
    write(&artifact, image)?;
    let advice = "Look at artifacts/golden/, and if it is right, take it with `just bless` and the name of the test";
    let expected =
        read(&root.join(GOLDEN).join(&file)).map_err(|e| format!("no golden image {file}: {e}. {advice}"))?;
    compare(&expected, image).map_err(|Different { what, marked }| {
        match marked.map(|marked| write(&different, &marked)) {
            Some(Err(error)) => format!("{file}: {what}. {error}"),
            _ => format!("{file}: {what}. {advice}"),
        }
    })
}

/// How two pictures are different.
#[derive(Clone, Debug)]
pub struct Different {
    /// In words.
    pub what: String,
    /// The first one, pale, with the pixels that are different in red. None when the sizes are.
    pub marked: Option<Image>,
}

/// Compares two pictures. A single byte is a difference.
pub fn compare(expected: &Image, image: &Image) -> Result<(), Different> {
    if expected == image {
        return Ok(());
    }
    if (expected.width, expected.height) != (image.width, image.height) {
        let Image { width, height, .. } = expected;
        let what = format!("it is {width}x{height}, the picture {}x{}", image.width, image.height);
        return Err(Different { what, marked: None });
    }
    let mut marked = expected.clone();
    let (mut different, mut most) = (0, 0);
    let mut first = None;
    let (before, after) = (expected.pixels.as_chunks::<4>().0, image.pixels.as_chunks::<4>().0);
    for (i, (a, b)) in before.iter().zip(after).enumerate() {
        let by = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
        let mark = if by > 0 { [255, 0, 80, 255] } else { [a[0] / 4 + 190, a[1] / 4 + 190, a[2] / 4 + 190, 255] };
        marked.pixels[i * 4..][..4].copy_from_slice(&mark);
        if by > 0 {
            different += 1;
            most = most.max(by);
            first.get_or_insert((i as u32 % image.width, i as u32 / image.width));
        }
    }
    let (x, y) = first.unwrap_or_default();
    let what = format!("{different} pixels are different, by {most} at most, the first at {x},{y}");
    Err(Different { what, marked: Some(marked) })
}

/// Takes the pictures that the tests of a `just bless` drew as the golden ones, and says which are new and which are
/// different from before.
pub fn take_blessed(root: &Path) -> Result<Vec<String>, String> {
    let mut said = Vec::new();
    let mut dirs = vec![root.join(BLESSED)];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            let file = path.strip_prefix(root.join(BLESSED)).map_err(|e| e.to_string())?;
            let golden = root.join(GOLDEN).join(file);
            let image = read(&path)?;
            let what = match read(&golden).map(|before| compare(&before, &image)) {
                Ok(Ok(())) => continue,
                Ok(Err(different)) => format!("changed  {}: {}", file.display(), different.what),
                Err(_) => format!("new      {}", file.display()),
            };
            write(&golden, &image)?;
            said.push(what);
        }
    }
    said.sort();
    Ok(said)
}

/// Writes a PNG.
pub fn write(path: &Path, image: &Image) -> Result<(), String> {
    let write = || -> Result<(), Box<dyn std::error::Error>> {
        fs::create_dir_all(path.parent().ok_or("no directory")?)?;
        let mut encoder = png::Encoder::new(File::create(path)?, image.width, image.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.write_header()?.write_image_data(&image.pixels)?;
        Ok(())
    };
    write().map_err(|e| format!("{}: {e}", path.display()))
}

/// Reads a PNG with 8 bits for each colour, with or without a palette.
pub fn read(path: &Path) -> Result<Image, String> {
    let read = || -> Result<Image, Box<dyn std::error::Error>> {
        let mut decoder = png::Decoder::new(std::io::BufReader::new(File::open(path)?));
        decoder.set_transformations(png::Transformations::ALPHA);
        let mut reader = decoder.read_info()?;
        let mut pixels = vec![0; reader.output_buffer_size().ok_or("too large")?];
        let info = reader.next_frame(&mut pixels)?;
        if info.color_type != png::ColorType::Rgba {
            return Err("not RGBA".into());
        }
        Ok(Image { width: info.width, height: info.height, pixels })
    };
    read().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture() -> Image {
        Image { width: 4, height: 3, pixels: vec![200; 48] }
    }

    #[test]
    fn one_wrong_byte_fails_and_is_marked_until_it_is_right() {
        let dir = tempfile::tempdir().unwrap();
        let mut image = picture();
        let check = |image: &Image, bless| check_in(dir.path(), "p", "n", image, bless);
        assert!(check(&image, false).unwrap_err().contains("no golden image"));
        check(&image, true).unwrap();
        assert!(check(&image, false).unwrap_err().contains("no golden image"), "it is taken before all tests passed");
        take_blessed(dir.path()).unwrap();
        check(&image, false).unwrap();
        image.pixels[4 * 6 + 1] = 201;
        let error = check(&image, false).unwrap_err();
        assert!(error.contains("1 pixels are different, by 1 at most, the first at 2,1"), "{error}");
        let marked = dir.path().join(format!("artifacts/golden/p/{}/n.different.png", std::env::consts::ARCH));
        assert_eq!(read(&marked).unwrap().at(2, 1), [255, 0, 80, 255]);
        check(&picture(), false).unwrap();
        assert!(!marked.exists());
        check(&image, false).unwrap_err();
        assert!(marked.exists());
        check(&image, true).unwrap();
        assert!(!marked.exists(), "it is what `just bless` was called for");
    }

    #[test]
    fn what_is_blessed_is_said() {
        let dir = tempfile::tempdir().unwrap();
        let bless = |name: &str, image: &Image| check_in(dir.path(), "p", name, image, true).unwrap();
        bless("a", &picture());
        bless("b", &picture());
        let file = |name| format!("p/{}/{name}.png", std::env::consts::ARCH);
        assert_eq!(
            take_blessed(dir.path()).unwrap(),
            [format!("new      {}", file("a")), format!("new      {}", file("b"))]
        );
        let mut image = picture();
        image.pixels[0] = 100;
        bless("b", &image);
        let said = take_blessed(dir.path()).unwrap();
        let changed = format!("changed  {}: 1 pixels are different, by 100 at most, the first at 0,0", file("b"));
        assert_eq!(said, [changed]);
        assert_eq!(read(&dir.path().join(GOLDEN).join(file("b"))).unwrap(), image);
    }
}
