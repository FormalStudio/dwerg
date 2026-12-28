//! Reads the user's file, and keeps what was in effect for a time when that can not be read.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

use rustix::fs::OFlags;
use toml::Value;

use crate::{Mistake, Origin, Settings, parse::Lines, record};

/// More than anybody writes by hand: thousands of lines. A login waits for the parser, which takes up to 200 ms for a
/// megabyte of keys.
pub(crate) const LARGEST: u64 = 1 << 18;

/// Why a file was not read, with the line where that is known.
#[derive(Debug)]
pub(crate) struct Unread {
    pub line: Option<usize>,
    pub error: io::Error,
}

impl From<io::Error> for Unread {
    fn from(error: io::Error) -> Self {
        Self { line: None, error }
    }
}

impl From<Unread> for Mistake {
    fn from(Unread { line, error }: Unread) -> Self {
        Self { origin: Origin::User, key: String::new(), line, error: error.to_string() }
    }
}

/// Opens a file to read. Without the flag a pipe is not even open before somebody writes to it.
pub(crate) fn open(file: &Path) -> io::Result<File> {
    OpenOptions::new().read(true).custom_flags(OFlags::NONBLOCK.bits().cast_signed()).open(file)
}

/// The text of a file. What is no file, or can not be a settings file, is not waited for.
pub(crate) fn read(file: &Path) -> Result<String, Unread> {
    let file = open(file)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("it is no file").into());
    }
    let mut text = Vec::new();
    file.take(LARGEST + 1).read_to_end(&mut text)?;
    if text.len() as u64 > LARGEST {
        return Err(io::Error::other("it is too large").into());
    }
    String::from_utf8(text).map_err(|error| {
        let line = Lines::of(error.as_bytes()).number(error.utf8_error().valid_up_to());
        Unread { line: Some(line), error: io::Error::new(ErrorKind::InvalidData, "it is no text in UTF-8") }
    })
}

/// What the user's file says, which is nothing when it is not there.
pub(crate) fn text(file: &Path) -> Result<String, Unread> {
    match read(file) {
        Err(Unread { error, .. }) if error.kind() == ErrorKind::NotFound => {
            if file.is_symlink() {
                return Err(io::Error::new(error.kind(), "it is a link to a file that is not there").into());
            }
            Ok(String::new())
        }
        read => read,
    }
}

/// The settings that a text is, or the last ones for a text that is none.
pub(crate) fn settings(text: Result<String, Unread>, last: &Settings) -> (Settings, Vec<Mistake>) {
    match text {
        Ok(text) => Settings::from_layers([(Origin::User, text)], last),
        Err(error) => (last.clone(), vec![error.into()]),
    }
}

pub(crate) fn declarations(file: &Path) -> impl Iterator<Item = (Origin, std::path::PathBuf)> + '_ {
    [("fspec", "fspec.toml"), ("Home Manager", "home-manager.toml")]
        .into_iter()
        .filter(move |_| file.file_name().is_some_and(|name| name == "settings.toml"))
        .map(move |(manager, name)| (Origin::Managed(manager), file.with_file_name(name)))
}

/// A first login must not shadow declarative settings with a GNOME import.
pub fn has_declarations(file: &Path) -> bool {
    declarations(file).any(|(_, path)| path.symlink_metadata().is_ok())
}

pub(crate) fn layered(file: &Path, user: Result<String, Unread>, last: &Settings) -> (Settings, Vec<Mistake>) {
    let mut layers = Vec::new();
    let mut errors = Vec::new();
    for (origin, path) in declarations(file) {
        match text(&path) {
            Ok(data) if data.is_empty() => (),
            Ok(data) => layers.push((origin, data)),
            Err(error) => {
                errors.push(Mistake { origin: origin.clone(), ..error.into() });
                if let Some(table) = last.layer(&origin) {
                    layers.push((origin, toml::to_string(table).unwrap_or_default()));
                }
            }
        }
    }
    let Ok(data) = user else { return settings(user, last) };
    layers.push((Origin::User, data));
    let (settings, mut mistakes) = Settings::from_layers(layers, last);
    mistakes.extend(errors);
    (settings, mistakes)
}

pub(crate) fn inherited(file: &Path, key: &str) -> Option<Value> {
    if !has_declarations(file) {
        return None;
    }
    layered(file, Ok(String::new()), &Settings::default()).0.beneath(key).map(|(_, value)| value.clone())
}

/// Reads the settings once. `kept` is the file of [`kept_file`](crate::kept_file), where a value is taken from that is
/// wrong in the user's own. Whoever wants to know of a change starts a [`Watch`](crate::Watch) in place of this.
pub fn read_settings(file: &Path, kept: Option<&Path>) -> (Settings, Vec<Mistake>) {
    let (settings, mistakes) = layered(file, text(file), &Settings::default());
    match kept.filter(|_| !mistakes.is_empty()) {
        Some(kept) => layered(file, text(file), &last(kept)),
        None => (settings, mistakes),
    }
}

/// The settings that were kept, as far as they are still any, without those that can give somebody a right.
fn last(kept: &Path) -> Settings {
    let (settings, mistakes) = settings(text(kept), &Settings::default());
    let mut table = Value::Table(settings.layer(&Origin::User).cloned().unwrap_or_default());
    record::close(&mut table, &record::root().kind);
    let (settings, _) =
        self::settings(toml::to_string(&table).map_err(|error| io::Error::other(error).into()), &Settings::default());
    mistakes.iter().for_each(|mistake| tracing::warn!("{}: {mistake}", kept.display()));
    settings
}

/// Keeps what the user's file says in effect, if that is not what is kept already.
pub(crate) fn keep(kept: &Path, settings: &Settings) -> io::Result<()> {
    let table = settings.layer(&Origin::User).cloned().unwrap_or_default();
    let text = toml::to_string(&table).map_err(io::Error::other)?;
    let text = format!("# Made by Dwerg from settings.toml, for a time when that has a mistake.\n{text}");
    if read(kept).is_ok_and(|kept| kept == text) {
        return Ok(());
    }
    let folder = kept.parent().ok_or_else(|| io::Error::other("it is in no folder"))?;
    fs::create_dir_all(folder)?;
    let mut new = tempfile::Builder::new().prefix(".last-settings.").tempfile_in(folder)?;
    new.write_all(text.as_bytes())?;
    new.persist(kept)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{fs::File, os::unix::fs::PermissionsExt};

    use super::*;

    #[test]
    fn what_is_no_settings_file_is_not_waited_for() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        let error = |name: &str| read(&path(name)).unwrap_err();
        rustix::fs::mknodat(rustix::fs::CWD, path("pipe"), rustix::fs::FileType::Fifo, 0o600.into(), 0).unwrap();
        fs::create_dir(path("folder")).unwrap();
        for name in ["pipe", "folder"] {
            assert_eq!(error(name).error.to_string(), "it is no file");
        }
        File::create(path("large")).unwrap().set_len(LARGEST + 1).unwrap();
        assert_eq!(error("large").error.to_string(), "it is too large");
        File::create(path("most")).unwrap().set_len(LARGEST).unwrap();
        assert_eq!(read(&path("most")).unwrap().len() as u64, LARGEST);
        fs::write(path("latin"), b"# one\n# two\n# ma\xf1ana\n").unwrap();
        assert_eq!(error("latin").line, Some(3));
    }

    #[test]
    fn what_was_in_effect_is_there_at_a_login_with_a_mistake() {
        let dir = tempfile::tempdir().unwrap();
        let [file, kept] = ["settings.toml", "state/last-settings.toml"].map(|name| dir.path().join(name));
        let load = || {
            let (settings, mistakes) = read_settings(&file, Some(&kept));
            ((settings.appearance.blur, settings.fonts.scale), mistakes.len())
        };
        fs::write(&file, "[appearance]\nblur = 0.1\n[fonts]\nscale = 1.1").unwrap();
        keep(&kept, &read_settings(&file, None).0).unwrap();
        assert_eq!(kept.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        for (text, wanted) in [
            (&b"[appearance]\nblur = 7"[..], ((0.1, 1.), 1)),
            (b"[appearance]\nblur = 0.2\n[fonts", ((0.1, 1.1), 1)),
            (b"[fonts]\nscale = \n", ((0.1, 1.1), 1)),
            (b"\xff", ((0.1, 1.1), 1)),
            (b"", ((1., 1.), 0)),
        ] {
            fs::write(&file, text).unwrap();
            assert_eq!(load(), wanted, "{}", String::from_utf8_lossy(text));
        }
        let programs = |text: &str| {
            fs::write(&file, text).unwrap();
            read_settings(&file, Some(&kept)).0.privacy.allowed_programs.len()
        };
        let allowed = "[privacy]\nallowed-programs = [\"/bin/a\"]\n";
        assert_eq!(programs(allowed), 1);
        keep(&kept, &read_settings(&file, None).0).unwrap();
        for text in ["[privacy]\nallowed-programs = 3", "[privacy]\nallowed-programs = []\n[dock", "x"] {
            assert_eq!(programs(text), 0, "a right that was taken away does not come back");
        }
        for (record, more) in crate::records().iter().map(|record| (record, record.about.more)) {
            // The defaults show more at the login screen than whoever turned it off wants.
            let is_closed = record.key == "privacy.show-at-login";
            assert!(more.opens != is_closed || !record.key.starts_with("privacy."), "{}", record.key);
        }
        fs::write(&kept, "blur = [").unwrap();
        fs::write(&file, "[fonts").unwrap();
        assert_eq!(load(), ((1., 1.), 1), "with nothing to go by there are the defaults");
    }
}
