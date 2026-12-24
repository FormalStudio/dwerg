use std::{
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use async_io::{Async, Timer};
use rustix::{
    fd::OwnedFd,
    fs::inotify::{CreateFlags, WatchFlags, add_watch, init},
    io::Errno,
};

/// An installer writes many files, and all of them are one change.
const QUIET: Duration = Duration::from_millis(300);

/// Tells when an app was installed, changed or removed.
pub struct Watch(Async<OwnedFd>);

impl Watch {
    /// Watches these folders and those directly in them, as far as they can be read. Files are looked at one by one, so
    /// this belongs on a thread that may wait.
    pub fn new(folders: &[PathBuf]) -> io::Result<Self> {
        let watch = init(CreateFlags::NONBLOCK | CreateFlags::CLOEXEC)?;
        let what = WatchFlags::CREATE | WatchFlags::DELETE | WatchFlags::MOVE | WatchFlags::CLOSE_WRITE;
        let add = |folder: &Path| {
            if let Err(error) = add_watch(&watch, folder, what) {
                tracing::warn!("apps in {} are not watched: {error}", folder.display());
            }
        };
        for folder in folders {
            // One that is not there yet is made with the first app in it.
            let folder =
                if folder.is_dir() { Some(folder.as_path()) } else { folder.parent().filter(|dir| dir.is_dir()) };
            let Some(folder) = folder else { continue };
            add(folder);
            for below in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                if below.path().is_dir() {
                    add(&below.path());
                }
            }
        }
        Ok(Self(Async::new(watch)?))
    }

    /// Returns when something has changed and nothing more follows.
    pub async fn changed(&self) -> io::Result<()> {
        self.0.readable().await?;
        while self.drain()? {
            Timer::after(QUIET).await;
        }
        Ok(())
    }

    /// Takes what is there. What exactly has changed is read from the folders.
    fn drain(&self) -> io::Result<bool> {
        let mut any = false;
        loop {
            match rustix::io::read(self.0.get_ref(), &mut [0; 4096]) {
                Ok(_) => any = true,
                Err(Errno::AGAIN) => return Ok(any),
                Err(Errno::INTR) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{fs::Permissions, os::unix::fs::PermissionsExt};

    use rustix::process::Uid;

    use super::*;

    #[test]
    fn a_new_file_is_told_also_in_a_folder_that_was_not_there() {
        let dir = std::env::temp_dir().join(format!("dwerg-watch-{}", std::process::id()));
        let there = dir.join("there");
        std::fs::create_dir_all(&there).unwrap();
        async_io::block_on(async {
            for (folder, make) in [(there.clone(), there.join("a.desktop")), (dir.join("later"), dir.join("later/b"))] {
                let watch = Watch::new(&[folder]).unwrap();
                std::fs::create_dir_all(make.parent().unwrap()).unwrap();
                std::fs::write(make, "x").unwrap();
                watch.changed().await.unwrap();
                assert!(!watch.drain().unwrap());
            }
        });
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_folder_that_can_not_be_read_does_not_end_the_watch_of_the_others() {
        let dir = std::env::temp_dir().join(format!("dwerg-watch-closed-{}", std::process::id()));
        let [closed, open] = ["closed", "open"].map(|name| dir.join(name));
        for folder in [&closed, &open] {
            std::fs::create_dir_all(folder.join("below")).unwrap();
        }
        std::fs::set_permissions(&closed, Permissions::from_mode(0o000)).unwrap();
        let folders = [closed.clone(), open.clone()];
        // Root can read everything, so a thread of its own is somebody else.
        let watch = std::thread::spawn(move || {
            if rustix::process::getuid().is_root() {
                rustix::thread::set_thread_uid(Uid::from_raw(65534)).unwrap();
            }
            assert!(std::fs::read_dir(&folders[0]).is_err());
            Watch::new(&folders).unwrap()
        });
        let watch = watch.join().unwrap();
        std::fs::write(open.join("below/a.desktop"), "x").unwrap();
        async_io::block_on(watch.changed()).unwrap();
        std::fs::set_permissions(&closed, Permissions::from_mode(0o700)).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
