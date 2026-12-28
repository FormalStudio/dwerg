//! A single PNG for both the user's Pictures folder and the clipboard.

use std::{
    env,
    fs::{self, File},
    io::{self, Seek, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use anyhow::{Context as _, ensure};
use dwerg_ui::gpui::{AppContext, AsyncApp};
use image::{ImageEncoder as _, RgbaImage, codecs::png::PngEncoder};
use rustix::fs::{MemfdFlags, memfd_create};

pub(super) struct Saved {
    pub(super) path: PathBuf,
    pub(super) copied: bool,
}

pub(super) async fn deliver(image: RgbaImage, cx: &mut AsyncApp) -> anyhow::Result<Saved> {
    let name = dwerg_services::clock::now().format("Screenshot %Y-%m-%d at %H.%M.%S").to_string();
    cx.background_spawn(async move {
        // GPUI's Wayland clipboard only offers text. wl-copy makes its own connection.
        let mut copy = Command::new("wl-copy");
        copy.env_remove("WAYLAND_SOCKET").args(["--type", "image/png"]);
        output(image, folder("PICTURES", "Pictures", "Screenshots"), &name, &mut copy)
    })
    .await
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

fn output(image: RgbaImage, folder: anyhow::Result<PathBuf>, name: &str, copy: &mut Command) -> anyhow::Result<Saved> {
    let mut png = Vec::new();
    PngEncoder::new(&mut png).write_image(&image, image.width(), image.height(), image::ExtendedColorType::Rgba8)?;
    drop(image);
    let saved = folder.and_then(|folder| Ok(save(&folder, name, &png)?));
    let copied = match clipboard(copy, &png) {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!("the screenshot could not be copied: {error:#}");
            false
        }
    };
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

fn clipboard(command: &mut Command, png: &[u8]) -> anyhow::Result<()> {
    // A helper waiting for Wayland must not block a worker on a full pipe. Its copy also
    // stays the same when the user edits or deletes the file in Pictures.
    let mut input = File::from(memfd_create("dwerg-screenshot", MemfdFlags::CLOEXEC)?);
    input.write_all(png)?;
    input.rewind()?;
    let mut child = command.stdin(input).stdout(Stdio::null()).spawn()?;
    let limit = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "clipboard helper exited with {status}");
            return Ok(());
        }
        if Instant::now() >= limit {
            child.kill().ok();
            child.wait().ok();
            anyhow::bail!("clipboard helper did not answer");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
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
    fn file_and_selection_get_the_same_pixels_and_an_existing_file_is_left_alone() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let folder = dir.path().join("Screenshots");
        let selection = dir.path().join("clipboard");
        let saved = output(picture(), Ok(folder.clone()), "Shot", Command::new("tee").arg(&selection))?;
        assert!(saved.copied);
        assert_eq!(fs::read(&selection)?, fs::read(&saved.path)?);
        assert_eq!(image::open(&saved.path)?.into_rgba8(), picture());
        assert_eq!(folder.metadata()?.permissions().mode() & 0o077, 0);
        assert_eq!(saved.path.metadata()?.permissions().mode() & 0o077, 0);
        symlink(&saved.path, folder.join("Shot (2).png"))?;
        assert_eq!(save(&folder, "Shot", b"another")?, folder.join("Shot (3).png"));
        assert_eq!(fs::read(selection)?, fs::read(&saved.path)?);
        Ok(())
    }

    #[test]
    fn either_destination_can_survive_the_other_failing() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let mut missing = Command::new(dir.path().join("missing"));
        let saved = output(picture(), Ok(dir.path().to_owned()), "Shot", &mut missing)?;
        assert!(!saved.copied);
        let selection = dir.path().join("clipboard");
        assert!(output(picture(), Ok(saved.path.clone()), "Shot", Command::new("tee").arg(&selection)).is_err());
        assert_eq!(fs::read(selection)?, fs::read(saved.path)?);
        Ok(())
    }
}
