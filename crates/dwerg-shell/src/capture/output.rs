//! A single PNG for both the user's Pictures folder and the clipboard.

use std::{
    env,
    fs::{self, File},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::Context as _;
use dwerg_ui::gpui::{AppContext, AsyncApp};
use image::{ImageEncoder as _, RgbaImage, codecs::png::PngEncoder};

use crate::surface;

pub(super) struct Saved {
    pub(super) path: PathBuf,
    pub(super) copied: bool,
}

pub(super) async fn deliver(image: RgbaImage, cx: &mut AsyncApp) -> anyhow::Result<Saved> {
    let name = dwerg_services::clock::now().format("Screenshot %Y-%m-%d at %H.%M.%S").to_string();
    let png: Arc<[u8]> = cx.background_spawn(async move { encoded(image) }).await?.into();
    // GPUI's Wayland clipboard only offers text.
    let copied = cx.update(|cx| surface::clipboard::copy(cx, png.clone(), &["image/png"]));
    let folder = folder("PICTURES", "Pictures", "Screenshots");
    cx.background_spawn(async move { output(&png, folder, &name, copied) }).await
}

pub(super) fn folder(kind: &str, fallback: &str, sub: &str) -> anyhow::Result<PathBuf> {
    let absolute = |key: &str| env::var_os(key).map(PathBuf::from).filter(|path| path.is_absolute());
    let home = env::home_dir().filter(|path| path.is_absolute()).context("no home for screenshots")?;
    let pictures = absolute(&format!("XDG_{kind}_DIR")).or_else(|| {
        let config = absolute("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
        let dirs = fs::read_to_string(config.join("user-dirs.dirs")).ok()?;
        directory_in(&dirs, &home, kind)
    });
    Ok(pictures.unwrap_or_else(|| home.join(fallback)).join(sub))
}

// xdg-user-dirs writes double-quoted paths, escaping shell metacharacters.
#[cfg(test)]
fn pictures_in(dirs: &str, home: &Path) -> Option<PathBuf> {
    directory_in(dirs, home, "PICTURES")
}

fn directory_in(dirs: &str, home: &Path, kind: &str) -> Option<PathBuf> {
    dirs.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        if key.trim() != format!("XDG_{kind}_DIR") {
            return None;
        }
        let value = value.trim().strip_prefix('"')?.strip_suffix('"')?;
        let mut chars = value.chars();
        let mut path = String::new();
        while let Some(ch) = chars.next() {
            path.push(if ch == '\\' { chars.next()? } else { ch });
        }
        let path = Path::new(&path);
        if path.is_absolute() { Some(path.to_owned()) } else { Some(home.join(path.strip_prefix("$HOME").ok()?)) }
    })
}

fn encoded(image: RgbaImage) -> image::ImageResult<Vec<u8>> {
    let mut png = Vec::new();
    PngEncoder::new(&mut png).write_image(&image, image.width(), image.height(), image::ExtendedColorType::Rgba8)?;
    Ok(png)
}

fn output(
    png: &[u8],
    folder: anyhow::Result<PathBuf>,
    name: &str,
    copied: anyhow::Result<()>,
) -> anyhow::Result<Saved> {
    let saved = folder.and_then(|folder| Ok(save(&folder, name, png)?));
    let copied = copied.inspect_err(|error| tracing::warn!("the screenshot could not be copied: {error:#}")).is_ok();
    let path =
        saved.context(if copied { "screenshot copied but not saved" } else { "screenshot not saved or copied" })?;
    Ok(Saved { path, copied })
}

fn save(folder: &Path, name: &str, png: &[u8]) -> io::Result<PathBuf> {
    fs::DirBuilder::new().recursive(true).mode(0o700).create(folder)?;
    for number in 1..=9999 {
        let file = if number == 1 { format!("{name}.png") } else { format!("{name} ({number}).png") };
        let path = folder.join(file);
        let mut file = match File::options().write(true).create_new(true).mode(0o600).open(&path) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            other => other?,
        };
        if let Err(error) = file.write_all(png) {
            fs::remove_file(&path).ok();
            return Err(error);
        }
        return Ok(path);
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    #[test]
    fn pictures_follow_the_users_folder_without_evaluating_shell_commands() {
        let home = Path::new("/home/u");
        let read = |value| pictures_in(&format!("# directories\nXDG_PICTURES_DIR=\"{value}\"\n"), home);
        assert_eq!(read("$HOME/My Pictures"), Some(home.join("My Pictures")));
        assert_eq!(read(r#"/mnt/Foto \"A\""#), Some(PathBuf::from("/mnt/Foto \"A\"")));
        assert_eq!(read("$(echo /tmp)"), None);
        assert_eq!(read("$HOMELESS/Pictures"), None);
    }

    fn picture() -> RgbaImage {
        RgbaImage::from_pixel(2, 1, image::Rgba([2, 82, 216, 255]))
    }

    #[test]
    fn the_file_has_the_pixels_and_an_existing_one_is_left_alone() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let folder = dir.path().join("Screenshots");
        let png = encoded(picture())?;
        let saved = output(&png, Ok(folder.clone()), "Shot", Ok(()))?;
        assert!(saved.copied);
        assert_eq!(fs::read(&saved.path)?, png);
        assert_eq!(image::open(&saved.path)?.into_rgba8(), picture());
        assert_eq!(folder.metadata()?.permissions().mode() & 0o077, 0);
        assert_eq!(saved.path.metadata()?.permissions().mode() & 0o077, 0);
        symlink(&saved.path, folder.join("Shot (2).png"))?;
        assert_eq!(save(&folder, "Shot", b"another")?, folder.join("Shot (3).png"));
        assert_eq!(fs::read(&saved.path)?, png);
        Ok(())
    }

    #[test]
    fn a_picture_that_was_not_copied_is_saved_and_says_so() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let failed = || Err(anyhow::anyhow!("no clipboard"));
        let saved = output(b"png", Ok(dir.path().to_owned()), "Shot", failed())?;
        assert!(!saved.copied);
        for (copied, says) in
            [(Ok(()), "screenshot copied but not saved"), (failed(), "screenshot not saved or copied")]
        {
            let error = output(b"png", Ok(saved.path.clone()), "Shot", copied).err().unwrap();
            assert_eq!(error.to_string(), says);
        }
        Ok(())
    }
}
