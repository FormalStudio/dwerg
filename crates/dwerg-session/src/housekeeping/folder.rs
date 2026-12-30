//! Folders that things are deleted in. Each is held open and everything is reached from there by a single name, so nothing
//! that is put in the place of a folder meanwhile leads out of it: no link is followed, and no other volume is entered.

use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, Metadata},
    io,
    os::{
        fd::AsRawFd,
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Path, PathBuf},
};

use rustix::fs::{AtFlags, Dir, Mode, OFlags, ResolveFlags, openat2, unlinkat};

/// One of the user's own.
#[derive(Debug)]
pub struct Folder(File);

/// A folder in another one, whoever has it.
fn step(from: &File, name: &OsStr) -> io::Result<File> {
    let how = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let stays = ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV;
    Ok(openat2(from, name, how, Mode::empty(), stays)?.into())
}

impl Folder {
    fn own(folder: File) -> io::Result<Self> {
        let is_own = folder.metadata()?.uid() == rustix::process::getuid().as_raw();
        if is_own { Ok(Self(folder)) } else { Err(io::ErrorKind::PermissionDenied.into()) }
    }

    /// One right in `top`, which is taken as it is, also when that is a link.
    pub fn open(top: &Path, name: &str) -> io::Result<Self> {
        Self::own(step(&File::open(top)?, name.as_ref())?)
    }

    /// The user's own in the trash that everybody has. The rules are that it is no link, and that nobody can delete there
    /// what is another's.
    pub fn in_shared_trash(top: &Path, user: u32) -> io::Result<Self> {
        let shared = step(&File::open(top)?, ".Trash".as_ref())?;
        if shared.metadata()?.mode() & 0o1000 == 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Self::own(step(&shared, user.to_string().as_ref())?)
    }

    /// One in this one.
    pub fn inside(&self, name: &OsStr) -> io::Result<Self> {
        Self::own(step(&self.0, name)?)
    }

    /// The names of all that is in it. Nothing when that can not be read.
    pub fn names(&self) -> Vec<OsString> {
        let all = Dir::read_from(&self.0).into_iter().flatten().flatten();
        let names = all.map(|entry| OsStr::from_bytes(entry.file_name().to_bytes()).to_owned());
        names.filter(|name| name != "." && name != "..").collect()
    }

    /// What there is by a name. Of a link it is the link itself.
    pub fn about(&self, name: &OsStr) -> io::Result<Metadata> {
        fs::symlink_metadata(self.path().join(name))
    }

    /// Where the kernel has the open folder itself, wherever it was moved to.
    pub fn path(&self) -> PathBuf {
        format!("/proc/self/fd/{}", self.0.as_raw_fd()).into()
    }

    /// Deletes a file, or a link without what it leads to. The kernel refuses it for a folder.
    pub fn delete_file(&self, name: &OsStr) -> io::Result<()> {
        Ok(unlinkat(&self.0, name, AtFlags::empty())?)
    }

    /// Deletes whatever it is, a folder with all that is in it. It goes on with the rest after something that stays, and gives
    /// the first reason.
    pub fn delete(&self, name: &OsStr) -> io::Result<()> {
        if !self.about(name)?.is_dir() {
            return self.delete_file(name);
        }
        let inner = self.inside(name)?;
        let mut done = Ok(());
        for name in inner.names() {
            done = done.and(inner.delete(&name));
        }
        done?;
        Ok(unlinkat(&self.0, name, AtFlags::REMOVEDIR)?)
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    fn name(name: &str) -> &OsStr {
        name.as_ref()
    }

    #[test]
    fn a_link_is_deleted_and_what_it_leads_to_stays() {
        let dir = tempfile::tempdir().unwrap();
        let others = dir.path().join("others");
        fs::create_dir(&others).unwrap();
        fs::write(others.join("letter"), "text").unwrap();
        fs::create_dir_all(dir.path().join("own/folder/deep")).unwrap();
        for link in ["own/link", "own/folder/link", "own/folder/deep/link"] {
            symlink(&others, dir.path().join(link)).unwrap();
        }
        symlink(others.join("letter"), dir.path().join("own/file")).unwrap();
        let own = Folder::open(dir.path(), "own").unwrap();
        for one in own.names() {
            own.delete(&one).unwrap();
        }
        assert_eq!(own.names(), [""; 0]);
        assert!(others.join("letter").exists());
    }

    /// Somebody swaps the folder between the look and the delete.
    #[test]
    fn a_folder_that_was_opened_stays_the_one_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let (own, others) = (dir.path().join("own"), dir.path().join("others"));
        for folder in [&own, &others] {
            fs::create_dir(folder).unwrap();
            fs::write(folder.join("letter"), "text").unwrap();
        }
        let folder = Folder::open(dir.path(), "own").unwrap();
        fs::rename(&own, dir.path().join("moved")).unwrap();
        symlink(&others, &own).unwrap();
        folder.delete(name("letter")).unwrap();
        assert!(others.join("letter").exists() && !dir.path().join("moved/letter").exists());
        assert!(Folder::open(dir.path(), "own").is_err(), "a link is no folder");
    }

    #[test]
    fn nothing_leads_out_of_a_folder_or_into_another_volume() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("own")).unwrap();
        let own = Folder::open(dir.path(), "own").unwrap();
        assert!(own.inside(name("..")).is_err());
        assert!(own.inside(name("/tmp")).is_err());
        let error = step(&File::open("/").unwrap(), name("proc")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::CrossesDevices);
    }

    #[test]
    fn what_can_not_be_deleted_keeps_nothing_else_from_going() {
        // Root can delete it all the same.
        if rustix::process::getuid().is_root() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("own/all/shut")).unwrap();
        for file in ["all/a", "all/shut/b", "all/z"] {
            fs::write(dir.path().join("own").join(file), "text").unwrap();
        }
        let shut = dir.path().join("own/all/shut");
        fs::set_permissions(&shut, fs::Permissions::from_mode(0o500)).unwrap();
        let own = Folder::open(dir.path(), "own").unwrap();
        assert!(own.delete(name("all")).is_err());
        assert_eq!(own.inside(name("all")).unwrap().names(), ["shut"]);
        fs::set_permissions(&shut, fs::Permissions::from_mode(0o700)).unwrap();
    }
}
