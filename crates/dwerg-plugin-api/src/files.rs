use std::{
    fs::File,
    io::{self, ErrorKind, Read, Write},
    path::{Component, Path},
};

use rustix::{
    fs::{self, AtFlags, Dir, Mode, OFlags, RenameFlags},
    io::Errno,
};

use super::{Manifest, Plugin, check_id, invalid};

const MANIFEST: &str = "manifest.toml";
const SCRIPT: &str = "main.js";
const ENABLED: &str = "enabled";
const MANIFEST_LIMIT: u64 = 16 * 1024;
const SCRIPT_LIMIT: u64 = 64 * 1024;
const DIRECTORY: OFlags = OFlags::DIRECTORY.union(OFlags::CLOEXEC).union(OFlags::NOFOLLOW);

// Walk by descriptor so neither an existing link nor a concurrent replacement can redirect a write.
fn directory(path: &Path, create: bool) -> io::Result<File> {
    let base = if path.is_absolute() { "/" } else { "." };
    let mut folder = fs::open(base, DIRECTORY, Mode::empty())?;
    for component in path.components() {
        let name = match component {
            Component::Normal(name) => name,
            Component::RootDir | Component::CurDir => continue,
            _ => return Err(invalid("unexpected parent in plugin path")),
        };
        folder = match fs::openat(&folder, name, DIRECTORY, Mode::empty()) {
            Err(Errno::NOENT) if create => {
                match fs::mkdirat(&folder, name, Mode::RWXU) {
                    Ok(()) | Err(Errno::EXIST) => {}
                    Err(error) => return Err(error.into()),
                }
                fs::openat(&folder, name, DIRECTORY, Mode::empty())?
            }
            result => result?,
        };
    }
    Ok(folder.into())
}

fn text(folder: &File, name: &str, limit: u64) -> io::Result<String> {
    let flags = OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY;
    let file = File::from(fs::openat(folder, name, flags, Mode::empty())?);
    if !file.metadata()?.is_file() {
        return Err(invalid("expected a regular plugin file"));
    }
    let mut contents = String::new();
    file.take(limit + 1).read_to_string(&mut contents)?;
    if contents.len() as u64 > limit || contents.contains('\0') {
        return Err(invalid("plugin file too large or contains a NUL"));
    }
    Ok(contents)
}

fn enabled(folder: &File) -> io::Result<bool> {
    match text(folder, ENABLED, 0) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn load(folder: &File, id: Option<&str>) -> io::Result<(Plugin, String)> {
    let contents = text(folder, MANIFEST, MANIFEST_LIMIT)?;
    let manifest = Manifest::parse(&contents)?;
    if id.is_some_and(|id| id != manifest.id) {
        return Err(invalid("plugin directory does not match manifest ID"));
    }
    let script = text(folder, SCRIPT, SCRIPT_LIMIT)?;
    if script.trim().is_empty() {
        return Err(invalid("empty main.js"));
    }
    // A package can never grant itself consent by shipping an enabled marker.
    let enabled = id.is_some() && enabled(folder)?;
    Ok((Plugin { manifest, script, enabled }, contents))
}

/// Installed directory names, including broken plugins so each can be diagnosed separately.
pub fn list(root: &Path) -> io::Result<Vec<String>> {
    let root = match directory(root, false) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        result => result?,
    };
    let mut ids = Vec::new();
    for entry in Dir::read_from(&root)? {
        let entry = entry?;
        let Ok(id) = entry.file_name().to_str() else { continue };
        if check_id(id).is_ok() && fs::openat(&root, id, DIRECTORY, Mode::empty()).is_ok() {
            ids.push(id.to_owned());
        }
    }
    ids.sort_unstable();
    Ok(ids)
}

/// Read and validate an installation again before handing its source to a host.
pub fn read(root: &Path, id: &str) -> io::Result<Plugin> {
    check_id(id)?;
    let root = directory(root, false)?;
    // An update exchanges directories and then unlinks the old files. Keep this
    // snapshot together until we have also read the local enabled marker.
    root.lock_shared()?;
    let folder = fs::openat(&root, id, DIRECTORY, Mode::empty())?;
    Ok(load(&folder.into(), Some(id))?.0)
}

fn create(folder: &File, name: &str, contents: &str) -> io::Result<()> {
    let flags = OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
    let mut file = File::from(fs::openat(folder, name, flags, Mode::RUSR | Mode::WUSR)?);
    file.write_all(contents.as_bytes())?;
    file.sync_all()
}

fn clear(root: &File, name: &str) -> io::Result<()> {
    let folder = fs::openat(root, name, DIRECTORY, Mode::empty())?;
    for item in [ENABLED, MANIFEST, SCRIPT] {
        match fs::unlinkat(&folder, item, AtFlags::empty()) {
            Ok(()) | Err(Errno::NOENT) => {}
            Err(error) => return Err(error.into()),
        }
    }
    fs::unlinkat(root, name, AtFlags::REMOVEDIR)?;
    Ok(())
}

/// Install a validated pair, initially disabled. Never replace an existing installation.
pub fn install(root: &Path, source: &Path) -> io::Result<Manifest> {
    publish(root, source, None)
}

/// Exchange both files in one operation, keeping the local switch for the same kind of plugin.
pub fn update(root: &Path, id: &str, source: &Path) -> io::Result<Manifest> {
    check_id(id)?;
    publish(root, source, Some(id))
}

fn publish(root: &Path, source: &Path, replacing: Option<&str>) -> io::Result<Manifest> {
    let (plugin, contents) = load(&directory(source, false)?, None)?;
    if replacing.is_some_and(|id| id != plugin.manifest.id) {
        return Err(invalid("Choose an update with the same plugin ID."));
    }
    let root = directory(root, replacing.is_none())?;
    root.lock()?;
    let mut on = false;
    let flags = if let Some(id) = replacing {
        let folder = checked_folder(&root, id)?;
        let (current, _) = load(&folder, Some(id))?;
        if current.manifest.layout != plugin.manifest.layout
            || current.manifest.has_view() != plugin.manifest.has_view()
        {
            return Err(invalid("An update cannot make another kind of plugin of this one."));
        }
        // The user has agreed to what the copy before could do, and to no more.
        on = current.enabled && plugin.manifest.is_covered_by(&current.manifest);
        RenameFlags::EXCHANGE
    } else {
        RenameFlags::NOREPLACE
    };
    let staging = format!(".install-{}", std::process::id());
    fs::mkdirat(&root, &*staging, Mode::RWXU)?;
    let publish = || -> io::Result<()> {
        let folder = File::from(fs::openat(&root, &*staging, DIRECTORY, Mode::empty())?);
        create(&folder, MANIFEST, &contents)?;
        create(&folder, SCRIPT, &plugin.script)?;
        if on {
            create(&folder, ENABLED, "")?;
        }
        folder.sync_all()?;
        fs::renameat_with(&root, &*staging, &root, plugin.manifest.id.as_str(), flags)?;
        Ok(())
    };
    if let Err(error) = publish() {
        let _ = clear(&root, &staging);
        return Err(error);
    }
    if replacing.is_some() {
        clear(&root, &staging)?;
    }
    root.sync_all()?;
    Ok(plugin.manifest)
}

/// Change the on-disk switch watched by the shell. A broken plugin can still be turned off.
pub fn set_enabled(root: &Path, id: &str, on: bool) -> io::Result<()> {
    check_id(id)?;
    let root = directory(root, false)?;
    root.lock()?;
    let folder = File::from(fs::openat(&root, id, DIRECTORY, Mode::empty())?);
    if on {
        if !load(&folder, Some(id))?.0.enabled {
            create(&folder, ENABLED, "")?;
        }
    } else if enabled(&folder)? {
        fs::unlinkat(&folder, ENABLED, AtFlags::empty())?;
    }
    folder.sync_all()
}

/// Withdraw the plugin in a single rename. Never delete unrelated files in its directory.
pub fn remove(root: &Path, id: &str) -> io::Result<()> {
    check_id(id)?;
    let root = directory(root, false)?;
    root.lock()?;
    checked_folder(&root, id)?;
    let hidden = format!(".remove-{}", std::process::id());
    fs::renameat_with(&root, id, &root, &*hidden, RenameFlags::NOREPLACE)?;
    clear(&root, &hidden)?;
    root.sync_all()
}

fn checked_folder(root: &File, id: &str) -> io::Result<File> {
    let folder = fs::openat(root, id, DIRECTORY, Mode::empty())?;
    for entry in Dir::read_from(&folder)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().to_str() else { return Err(invalid("unexpected plugin file")) };
        if matches!(name, "." | "..") {
            continue;
        }
        if !matches!(name, MANIFEST | SCRIPT | ENABLED)
            || !fs::FileType::from_raw_mode(fs::statat(&folder, name, AtFlags::SYMLINK_NOFOLLOW)?.st_mode).is_file()
        {
            return Err(invalid("unexpected plugin file"));
        }
    }
    Ok(folder.into())
}
