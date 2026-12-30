//! Folders that things are deleted in. A path is walked once, to the folder that all begins at ([`Top`]), and no link is
//! followed on the way. Each folder is held open and everything is reached from there by a single name, so nothing that is
//! put in the place of one meanwhile leads out of it, and no other volume is entered.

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

use rustix::fs::{AtFlags, CWD, Dir, Mode, OFlags, ResolveFlags, StatxFlags, openat2, statx, unlinkat};

/// `STATX_MNT_ID_UNIQUE` of Linux 6.8, which rustix has no name for.
const NEVER_AGAIN: StatxFlags = StatxFlags::from_bits_retain(0x4000);
/// Which libc has no name for either.
const F_SETSIG: libc::c_int = 10;

const HOW: OFlags = OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);

/// Where the user's folders are looked for: the root of a volume, or one of the folders that programs keep things in.
#[derive(Debug)]
pub struct Top(File);

/// One of the user's own.
#[derive(Debug)]
pub struct Folder(File);

/// What tells a folder from every other one until the machine starts anew: the mount it was opened in, by a number that no
/// other mount gets, and its own number there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Identity {
    mount: u64,
    folder: u64,
}

/// A file that no process has open. Whoever opens it waits until this is gone.
#[derive(Debug)]
pub struct Unused(File);

impl Unused {
    pub fn about(&self) -> io::Result<Metadata> {
        self.0.metadata()
    }
}

/// A folder in another one, whoever has it.
fn step(from: &File, name: &OsStr) -> io::Result<File> {
    let stays = ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV;
    Ok(openat2(from, name, HOW, Mode::empty(), stays)?.into())
}

fn number(folder: &File, which: StatxFlags) -> io::Result<u64> {
    let about = statx(folder, "", AtFlags::EMPTY_PATH, which)?;
    let is_known = about.stx_mask & which.bits() != 0;
    is_known.then_some(about.stx_mnt_id).ok_or_else(|| io::ErrorKind::Unsupported.into())
}

fn identity(folder: &File, of_mount: StatxFlags) -> io::Result<Identity> {
    Ok(Identity { mount: number(folder, of_mount)?, folder: folder.metadata()?.ino() })
}

impl Top {
    /// Fails for a path with a link anywhere in it, and for a folder of another user, who could put anything there.
    pub fn open(path: &Path) -> io::Result<Self> {
        if !path.is_absolute() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let folder = File::from(openat2(CWD, path, HOW, Mode::empty(), ResolveFlags::NO_SYMLINKS)?);
        let owner = folder.metadata()?.uid();
        let is_safe = owner == 0 || owner == rustix::process::getuid().as_raw();
        if is_safe { Ok(Self(folder)) } else { Err(io::ErrorKind::PermissionDenied.into()) }
    }

    pub fn inside(&self, name: &str) -> io::Result<Folder> {
        Folder::own(step(&self.0, name.as_ref())?)
    }

    /// The user's own in the trash that everybody has. The rules are that it is no link, and that nobody can delete there
    /// what is another's.
    pub fn in_shared_trash(&self, user: u32) -> io::Result<Folder> {
        let shared = step(&self.0, ".Trash".as_ref())?;
        if shared.metadata()?.mode() & 0o1000 == 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Folder::own(step(&shared, user.to_string().as_ref())?)
    }
}

/// The number that the kernel's list of mounts has for where a folder is. Another mount can get it once this is closed.
pub fn mount(folder: &File) -> io::Result<u64> {
    number(folder, StatxFlags::MNT_ID)
}

impl Folder {
    fn own(folder: File) -> io::Result<Self> {
        let is_own = folder.metadata()?.uid() == rustix::process::getuid().as_raw();
        if is_own { Ok(Self(folder)) } else { Err(io::ErrorKind::PermissionDenied.into()) }
    }

    pub fn mount(&self) -> io::Result<u64> {
        mount(&self.0)
    }

    /// Fails before Linux 6.8, which has no such number for a mount.
    pub fn identity(&self) -> io::Result<Identity> {
        identity(&self.0, NEVER_AGAIN)
    }

    pub fn inside(&self, name: &OsStr) -> io::Result<Self> {
        Self::own(step(&self.0, name)?)
    }

    pub fn names(&self) -> io::Result<Vec<OsString>> {
        let mut names = Vec::new();
        for entry in Dir::read_from(&self.0)? {
            let name = OsStr::from_bytes(entry?.file_name().to_bytes()).to_owned();
            if name != "." && name != ".." {
                names.push(name);
            }
        }
        Ok(names)
    }

    /// Of a link it is the link itself.
    pub fn about(&self, name: &OsStr) -> io::Result<Metadata> {
        fs::symlink_metadata(self.path().join(name))
    }

    /// Leads to the open folder itself, wherever it was moved to.
    pub fn path(&self) -> PathBuf {
        format!("/proc/self/fd/{}", self.0.as_raw_fd()).into()
    }

    /// Fails for a file that any process has open, for one of another user, and where the file system can not say so.
    pub fn unused(&self, name: &OsStr) -> io::Result<Unused> {
        let how = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let stays = ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV;
        let file = File::from(openat2(&self.0, name, how, Mode::empty(), stays)?);
        if !file.metadata()?.is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let number = file.as_raw_fd();
        // The kernel gives a write lease only for a file that is open nowhere else. It tells of somebody who waits with
        // SIGIO, which would end this process, and SIGURG does nothing.
        // SAFETY: both take numbers only, and the file is open.
        let is_given = unsafe {
            libc::fcntl(number, F_SETSIG, libc::SIGURG) == 0
                && libc::fcntl(number, libc::F_SETLEASE, libc::F_WRLCK) == 0
        };
        if is_given { Ok(Unused(file)) } else { Err(io::Error::last_os_error()) }
    }

    /// Deletes a file only when the name is still that of the one that `same` is about.
    pub fn delete_same(&self, name: &OsStr, same: &Metadata) -> io::Result<()> {
        let now = self.about(name)?;
        if (now.dev(), now.ino()) != (same.dev(), same.ino()) {
            return Err(io::ErrorKind::NotFound.into());
        }
        self.delete_file(name)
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
        for name in inner.names()? {
            done = done.and(inner.delete(&name));
        }
        done?;
        Ok(unlinkat(&self.0, name, AtFlags::REMOVEDIR)?)
    }
}

#[cfg(test)]
pub mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use rustix::thread::{CapabilitySet, CapabilitySets, capabilities, set_capabilities};

    use super::*;

    /// Has this thread be one of root's no more, who can open and delete all and whom the tests in the build container run
    /// as.
    pub struct AsAnybody(CapabilitySets);

    impl AsAnybody {
        pub fn begin() -> Self {
            let before = capabilities(None).unwrap();
            set_capabilities(None, CapabilitySets { effective: CapabilitySet::empty(), ..before }).unwrap();
            Self(before)
        }
    }

    impl Drop for AsAnybody {
        fn drop(&mut self) {
            set_capabilities(None, self.0).unwrap();
        }
    }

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
        let own = Top::open(dir.path()).unwrap().inside("own").unwrap();
        for one in own.names().unwrap() {
            own.delete(&one).unwrap();
        }
        assert_eq!(own.names().unwrap(), [""; 0]);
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
        let top = Top::open(dir.path()).unwrap();
        let folder = top.inside("own").unwrap();
        fs::rename(&own, dir.path().join("moved")).unwrap();
        symlink(&others, &own).unwrap();
        folder.delete(name("letter")).unwrap();
        assert!(others.join("letter").exists() && !dir.path().join("moved/letter").exists());
        assert!(top.inside("own").is_err(), "a link is no folder");
    }

    #[test]
    fn no_link_leads_to_a_top_wherever_it_is_in_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().canonicalize().unwrap();
        fs::create_dir_all(top.join("others/data/own")).unwrap();
        assert!(Top::open(&top.join("others/data")).is_ok());
        symlink(top.join("others/data"), top.join("data")).unwrap();
        symlink(top.join("others"), top.join("home")).unwrap();
        assert!(Top::open(&top.join("data")).is_err());
        assert!(Top::open(&top.join("home/data")).is_err());
        assert!(Top::open(Path::new("data")).is_err());
    }

    #[test]
    fn a_top_of_another_user_is_none() {
        // Only root can give a folder away.
        if !rustix::process::getuid().is_root() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().canonicalize().unwrap();
        fs::create_dir(top.join("own")).unwrap();
        assert!(Top::open(&top).is_ok());
        std::os::unix::fs::chown(&top, Some(65534), None).unwrap();
        assert!(Top::open(&top).is_err());
    }

    #[test]
    fn nothing_leads_out_of_a_folder_or_into_another_volume() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("own")).unwrap();
        let own = Top::open(dir.path()).unwrap().inside("own").unwrap();
        assert!(own.inside(name("..")).is_err());
        assert!(own.inside(name("/tmp")).is_err());
        let error = step(&File::open("/").unwrap(), name("proc")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::CrossesDevices);
    }

    /// The kernel can say nothing of a bit that it does not know, as one before 6.8 of this number.
    #[test]
    fn a_folder_has_no_identity_without_a_number_that_never_comes_again() {
        let folder = File::open("/").unwrap();
        assert!(identity(&folder, StatxFlags::from_bits_retain(0x4000_0000)).is_err());
        assert_ne!(identity(&folder, NEVER_AGAIN).unwrap().mount, mount(&folder).unwrap());
    }

    #[test]
    fn what_can_not_be_deleted_keeps_nothing_else_from_going() {
        let dir = tempfile::tempdir().unwrap();
        let _anybody = AsAnybody::begin();
        fs::create_dir_all(dir.path().join("own/all/shut")).unwrap();
        for file in ["all/a", "all/shut/b", "all/z"] {
            fs::write(dir.path().join("own").join(file), "text").unwrap();
        }
        let shut = dir.path().join("own/all/shut");
        fs::set_permissions(&shut, fs::Permissions::from_mode(0o500)).unwrap();
        let own = Top::open(dir.path()).unwrap().inside("own").unwrap();
        assert!(own.delete(name("all")).is_err());
        assert_eq!(own.inside(name("all")).unwrap().names().unwrap(), ["shut"]);
        fs::set_permissions(&shut, fs::Permissions::from_mode(0o700)).unwrap();
    }
}
