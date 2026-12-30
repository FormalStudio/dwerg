//! `org.freedesktop.impl.portal.Screenshot`: a picture for an app, and the colour of a pixel. 3F's own screenshots take the
//! place of the way the user marks a piece here.

use std::{
    collections::HashMap,
    fs, io,
    net::Shutdown,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use image::RgbaImage;
use zbus::{
    Connection, ObjectServer, fdo, interface,
    message::Header,
    zvariant::{ObjectPath, OwnedValue},
};

use crate::{
    picture::{self, Want},
    request::{Caller, End, Results, done, only_frontend, option, until_closed},
    session,
};

/// How long the file of a picture stays. The app has read it long before.
const KEPT: Duration = Duration::from_secs(24 * 60 * 60);

pub(crate) struct Screenshot;

/// Takes one on a thread of its own, since the user is asked. An app that takes its question back ends the connection, and
/// with it the question.
async fn take(
    server: &ObjectServer,
    caller: Caller,
    handle: &ObjectPath<'_>,
    app_id: String,
    want: Want,
) -> fdo::Result<Result<RgbaImage, End>> {
    let failed = |error: &dyn std::fmt::Display| {
        tracing::error!("there is no picture: {error}");
        Ok(Err(End::Failed))
    };
    let (connection, socket) = match session::connect() {
        Ok(both) => both,
        Err(error) => return failed(&error),
    };
    let (tells, told) = async_channel::bounded(1);
    let takes = move || drop(tells.try_send(picture::take(&connection, &app_id, want)));
    if let Err(error) = std::thread::Builder::new().name("picture".into()).spawn(takes) {
        return failed(&error);
    }
    match until_closed(server, caller, handle, async { told.recv().await.ok() }).await? {
        Some(Ok(Some(picture))) => Ok(Ok(picture)),
        Some(Err(error)) => failed(&error),
        Some(Ok(None)) => Ok(Err(End::Cancelled)),
        None => {
            socket.shutdown(Shutdown::Both).ok();
            Ok(Err(End::Cancelled))
        }
    }
}

/// Where the pictures are until the app has them.
fn folder() -> Option<PathBuf> {
    let home = || Some(PathBuf::from(std::env::var_os("HOME")?).join(".cache"));
    let cache = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).filter(|path| path.is_absolute());
    Some(cache.or_else(home)?.join("dwerg/pictures"))
}

fn is_old(file: &fs::DirEntry) -> io::Result<bool> {
    Ok(file.metadata()?.modified()?.elapsed().is_ok_and(|age| age > KEPT))
}

/// Removes those that nobody can want any more, for whoever takes no other.
pub(crate) fn clean_up() {
    folder().iter().for_each(|folder| remove_old(folder));
}

fn remove_old(folder: &Path) {
    for file in fs::read_dir(folder).into_iter().flatten().flatten() {
        if is_old(&file).unwrap_or(false) {
            fs::remove_file(file.path()).ok();
        }
    }
}

/// Writes one into this folder and removes the old ones.
fn write(folder: &Path, picture: &RgbaImage) -> Result<PathBuf, Box<dyn std::error::Error>> {
    fs::DirBuilder::new().recursive(true).mode(0o700).create(folder)?;
    remove_old(folder);
    let path = folder.join(format!("{}.png", SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()));
    picture.save_with_format(&path, image::ImageFormat::Png)?;
    Ok(path)
}

#[interface(name = "org.freedesktop.impl.portal.Screenshot")]
impl Screenshot {
    #[allow(clippy::too_many_arguments, reason = "they are the interface's")]
    async fn screenshot(
        &self,
        handle: ObjectPath<'_>,
        app_id: String,
        _parent_window: String,
        options: HashMap<String, OwnedValue>,
        #[zbus(object_server)] server: &ObjectServer,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<(u32, Results)> {
        let caller = only_frontend(bus, &header).await?;
        // An app that wants no question has to have asked for the right to that, which the frontend sees to.
        let is_allowed = option(&options, "permission_store_checked").unwrap_or(false);
        let asks = option(&options, "interactive").unwrap_or(false) || !is_allowed;
        let picture = match take(server, caller, &handle, app_id, if asks { Want::Area } else { Want::All }).await? {
            Ok(picture) => picture,
            Err(end) => return Ok(end.alone()),
        };
        let path = folder().ok_or("there is no home".into()).and_then(|folder| write(&folder, &picture));
        let uri = path.map(|path| uri_of(&path));
        match uri {
            Ok(uri) => Ok(done([("uri", uri.into())])?),
            Err(error) => {
                tracing::error!("a picture is not written: {error}");
                Ok(End::Failed.alone())
            }
        }
    }

    #[allow(clippy::too_many_arguments, reason = "they are the interface's")]
    async fn pick_color(
        &self,
        handle: ObjectPath<'_>,
        app_id: String,
        _parent_window: String,
        _options: HashMap<String, OwnedValue>,
        #[zbus(object_server)] server: &ObjectServer,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<(u32, Results)> {
        let caller = only_frontend(bus, &header).await?;
        let picture = match take(server, caller, &handle, app_id, Want::Pixel).await? {
            Ok(picture) => picture,
            Err(end) => return Ok(end.alone()),
        };
        let Some(pixel) = picture.pixels().next() else { return Ok(End::Failed.alone()) };
        let [red, green, blue, _] = pixel.0.map(|part| f64::from(part) / 255.);
        Ok(done([("color", (red, green, blue).into())])?)
    }

    #[zbus(property(emits_changed_signal = "const"), name = "version")]
    fn version(&self) -> u32 {
        2
    }
}

/// A path as a URI. What is not plain in it is written as its bytes.
pub(crate) fn uri_of(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte);
    let mut uri = String::from("file://");
    for byte in path.as_os_str().as_bytes() {
        if plain(*byte) {
            uri.push(char::from(*byte));
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use image::Rgba;

    use super::*;

    #[test]
    fn a_picture_is_written_whole_and_an_old_one_goes() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("my pictures");
        let picture = RgbaImage::from_pixel(3, 2, Rgba([1, 2, 3, 255]));
        let first = write(&folder, &picture).unwrap();
        assert_eq!(image::open(&first).unwrap().into_rgba8(), picture);
        assert!(uri_of(&first).starts_with("file:///") && uri_of(&first).contains("my%20pictures/"));
        let old = SystemTime::now() - KEPT - Duration::from_secs(1);
        fs::File::options().write(true).open(&first).unwrap().set_modified(old).unwrap();
        let second = write(&folder, &picture).unwrap();
        assert!(!first.exists() && second.exists());
        fs::File::options().write(true).open(&second).unwrap().set_modified(old).unwrap();
        remove_old(&folder);
        assert!(!second.exists(), "it waits for another one");
    }
}
