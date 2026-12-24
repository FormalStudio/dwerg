//! Pictures as they have to be, a set for each work package and architecture, since the two architectures need not round
//! alike.

use std::{
    fs::{self, File},
    path::Path,
};

use crate::Image;

/// Compares a picture with its golden one. `golden!` calls this.
pub fn check(package: &str, name: &str, image: &Image) -> Result<(), String> {
    let bless = std::env::var_os("DWERG_BLESS").is_some_and(|v| v == "1");
    check_in(&crate::root().join("tests/golden"), &crate::root().join("artifacts/golden"), package, name, image, bless)
}

fn check_in(
    golden: &Path,
    artifacts: &Path,
    package: &str,
    name: &str,
    image: &Image,
    bless: bool,
) -> Result<(), String> {
    let file = format!("{package}/{}/{name}.png", std::env::consts::ARCH);
    let golden = golden.join(&file);
    write(&artifacts.join(&file), image)?;
    if bless {
        return write(&golden, image);
    }
    let advice = "Look at artifacts/golden/, and if it is right, run the test again with DWERG_BLESS=1";
    let expected = read(&golden).map_err(|e| format!("no golden image {file}: {e}. {advice}"))?;
    if expected == *image {
        return Ok(());
    }
    if (expected.width, expected.height) != (image.width, image.height) {
        let Image { width, height, .. } = expected;
        return Err(format!("{file} is {width}x{height}, the picture {}x{}", image.width, image.height));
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
    write(&artifacts.join(&file).with_extension("different.png"), &marked)?;
    let (x, y) = first.unwrap_or_default();
    Err(format!("{file}: {different} pixels are different, by {most} at most, the first at {x},{y}. {advice}"))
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

    #[test]
    fn one_wrong_byte_fails_and_is_marked() {
        let dir = tempfile::tempdir().unwrap();
        let (golden, artifacts) = (dir.path().join("golden"), dir.path().join("artifacts"));
        let mut image = Image { width: 4, height: 3, pixels: vec![200; 48] };
        let check = |image: &Image, bless| check_in(&golden, &artifacts, "p", "n", image, bless);
        assert!(check(&image, false).unwrap_err().contains("no golden image"));
        check(&image, true).unwrap();
        check(&image, false).unwrap();
        image.pixels[4 * 6 + 1] = 201;
        let error = check(&image, false).unwrap_err();
        assert!(error.contains("1 pixels are different, by 1 at most, the first at 2,1"), "{error}");
        let marked = artifacts.join(format!("p/{}/n.different.png", std::env::consts::ARCH));
        assert_eq!(read(&marked).unwrap().at(2, 1), [255, 0, 80, 255]);
    }
}
