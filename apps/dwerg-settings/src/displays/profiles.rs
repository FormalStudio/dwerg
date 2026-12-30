//! The colour profiles of displays that are installed, and one more from anywhere.

use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

/// What a file of a profile ends in.
pub const ENDS: [&str; 2] = ["icc", "icm"];

/// A file that says less of itself is none.
const HEAD: usize = 128;

/// The user's own folder, and all that profiles are in.
pub fn folders(variable: impl Fn(&str) -> Option<std::ffi::OsString>) -> (Option<PathBuf>, Vec<PathBuf>) {
    let own = variable("XDG_DATA_HOME").map(PathBuf::from).filter(|folder| folder.is_absolute());
    let own = own.or_else(|| Some(PathBuf::from(variable("HOME")?).join(".local/share"))).map(|data| data.join("icc"));
    let all = own.iter().cloned().chain(["/var/lib/colord/icc", "/usr/share/color/icc"].map(PathBuf::from));
    (own.clone(), all.collect())
}

/// Whether a file is a profile of a display with red, green and blue.
fn is_of_display(file: &Path) -> io::Result<bool> {
    let mut head = [0; HEAD];
    match File::open(file)?.read_exact(&mut head) {
        Ok(()) => Ok(&head[12..20] == b"mntrRGB " && &head[36..40] == b"acsp"),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(error),
    }
}

fn is_named_so(file: &Path) -> bool {
    file.extension().and_then(OsStr::to_str).is_some_and(|end| ENDS.iter().any(|one| end.eq_ignore_ascii_case(one)))
}

/// Those in these folders and in what is in them, by their names.
pub fn installed(folders: &[PathBuf]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut left: Vec<_> = folders.iter().map(|folder| (folder.clone(), 0)).collect();
    while let Some((folder, depth)) = left.pop() {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() && depth < 3 => left.push((path, depth + 1)),
                Ok(_) if is_named_so(&path) && is_of_display(&path).unwrap_or(false) => found.push(path),
                _ => {}
            }
        }
    }
    found.sort_by_cached_key(|file| (name(file).to_lowercase(), file.clone()));
    found
}

/// What a profile is called.
pub fn name(file: &Path) -> String {
    file.file_stem().unwrap_or(file.as_os_str()).to_string_lossy().into_owned()
}

/// Copies a profile to the user's others, so that it is there also when the disk it is on has gone. Gives where it is then,
/// or what to tell the user.
pub fn add(from: &Path, own: Option<&Path>, all: &[PathBuf]) -> Result<PathBuf, String> {
    let not_read = |error: io::Error| format!("Couldn’t add the profile: {error}.");
    if !is_of_display(from).map_err(not_read)? {
        return Err("This file isn’t a color profile for a display.".into());
    }
    if all.iter().any(|folder| from.starts_with(folder)) {
        return Ok(from.to_owned());
    }
    let own = own.ok_or("Couldn’t add the profile: there is no home folder.")?;
    let bytes = fs::read(from).map_err(not_read)?;
    fs::create_dir_all(own).map_err(not_read)?;
    let (stem, end) = (name(from), from.extension().unwrap_or(OsStr::new(ENDS[0])).to_string_lossy());
    for number in 1.. {
        let to = own.join(if number == 1 { format!("{stem}.{end}") } else { format!("{stem} {number}.{end}") });
        match File::create_new(&to) {
            Ok(mut file) => {
                let written = io::Write::write_all(&mut file, &bytes);
                return written.map(|()| to).map_err(not_read);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                if fs::read(&to).is_ok_and(|there| there == bytes) {
                    return Ok(to);
                }
            }
            Err(error) => return Err(not_read(error)),
        }
    }
    unreachable!("a folder has fewer files than there are numbers")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(kind: &[u8; 8], more: u8) -> Vec<u8> {
        let mut bytes = vec![more; HEAD + 4];
        bytes[12..20].copy_from_slice(kind);
        bytes[36..40].copy_from_slice(b"acsp");
        bytes
    }

    #[test]
    fn the_profiles_of_displays_are_found_by_what_is_in_them() {
        let folder = tempfile::tempdir().unwrap();
        let (own, system) = (folder.path().join("own"), folder.path().join("system"));
        fs::create_dir_all(system.join("Maker")).unwrap();
        fs::create_dir(&own).unwrap();
        for (file, bytes) in [
            (own.join("b.icc"), profile(b"mntrRGB ", 0)),
            (system.join("Maker/A.ICM"), profile(b"mntrRGB ", 0)),
            (system.join("printer.icc"), profile(b"prtrCMYK", 0)),
            (system.join("short.icc"), b"mntr".to_vec()),
            (system.join("c.txt"), profile(b"mntrRGB ", 0)),
        ] {
            fs::write(file, bytes).unwrap();
        }
        let found = installed(&[own, system, folder.path().join("nothing")]);
        assert_eq!(found.iter().map(|file| name(file)).collect::<Vec<_>>(), ["A", "b"]);
    }

    #[test]
    fn a_profile_is_copied_once_and_over_no_other() {
        let folder = tempfile::tempdir().unwrap();
        let (own, from) = (folder.path().join("data/icc"), folder.path().join("Screen.icc"));
        let all = [own.clone()];
        let add = || add(&from, Some(&own), &all);
        assert!(add().is_err(), "there is no such file");
        fs::write(&from, "a picture").unwrap();
        assert_eq!(add().unwrap_err(), "This file isn’t a color profile for a display.");
        fs::write(&from, profile(b"mntrRGB ", 1)).unwrap();
        assert_eq!(add().unwrap(), own.join("Screen.icc"));
        assert_eq!(add().unwrap(), own.join("Screen.icc"), "it is there already");
        fs::write(&from, profile(b"mntrRGB ", 2)).unwrap();
        assert_eq!(add().unwrap(), own.join("Screen 2.icc"));
        assert_eq!(fs::read(own.join("Screen.icc")).unwrap(), profile(b"mntrRGB ", 1));
        let there = own.join("Screen 2.icc");
        assert_eq!(super::add(&there, Some(&own), &all).unwrap(), there);
    }

    #[test]
    fn the_users_folder_comes_first() {
        let variable = |home: &'static str| move |name: &str| (name == "HOME").then(|| home.into());
        let (own, all) = folders(variable("/home/a"));
        assert_eq!(own.as_deref(), Some(Path::new("/home/a/.local/share/icc")));
        assert_eq!(all[0], own.unwrap());
        assert_eq!(folders(|_| None).1.len(), 2);
    }
}
