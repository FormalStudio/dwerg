//! What `privacy.show-at-login` is where nobody has set it.

use std::{ffi::OsString, path::Path};

use rustix::fs::{AtFlags, CWD, StatxAttributes, StatxFlags, statfs, statx};

/// File systems that have something else below them, which may be encrypted: eCryptfs, and FUSE with gocryptfs and others.
const OVER_OTHERS: [u32; 2] = [0xf15f, 0x6573_5546];

/// Whether the login screen shows the wallpaper and the picture of this user, unless they have set
/// [`show_at_login`](crate::Privacy::show_at_login). `variable` is the environment.
pub fn shows_at_login(variable: impl Fn(&str) -> Option<OsString>) -> bool {
    variable("HOME").is_some_and(|home| !is_encrypted(Path::new(&home), variable("SYSTEMD_HOME").is_some()))
}

/// Whether nothing of a home folder may be outside of it: it is encrypted by itself, so that others who can read the disk read
/// nothing of it. One that says nothing of it is taken for such.
fn is_encrypted(home: &Path, is_homed: bool) -> bool {
    let attributes = statx(CWD, home, AtFlags::empty(), StatxFlags::BASIC_STATS).map(|is| is.stx_attributes);
    let is_over_another = statfs(home).map(|is| OVER_OTHERS.contains(&(is.f_type as u32)));
    is_homed
        || attributes.map_or(true, |all| all.contains(StatxAttributes::ENCRYPTED))
        || is_over_another.unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_home_that_says_nothing_of_itself_shows_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let shows = |home: Option<&Path>, homed: Option<&str>| {
            shows_at_login(|name| match name {
                "HOME" => home.map(Into::into),
                "SYSTEMD_HOME" => homed.map(Into::into),
                _ => None,
            })
        };
        assert!(shows(Some(dir.path()), None));
        assert!(!shows(Some(dir.path()), Some("leo")));
        assert!(!shows(Some(&dir.path().join("none")), None));
        assert!(!shows(None, None));
    }
}
