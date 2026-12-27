//! The app of a connection and what its installed desktop file asks for.

use std::{
    env,
    fs::File,
    io::{ErrorKind, Read},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
};

/// Dwerg and Flatpak escape dashes within the id before adding their own.
pub(super) fn unit(unit: &str) -> Option<String> {
    let name = unit.strip_prefix("app-")?;
    let name = match name.strip_suffix(".service") {
        Some(service) => service.split('@').next()?,
        None => name.strip_suffix(".scope")?.rsplit_once('-')?.0,
    };
    let id = name.rsplit('-').next()?;
    (!id.is_empty()).then(|| id.replace(r"\x2d", "-"))
}

pub(super) fn folders() -> Vec<PathBuf> {
    let set = |key| env::var_os(key).filter(|value| !value.is_empty());
    let home = set("XDG_DATA_HOME").map(PathBuf::from).or_else(|| Some(env::home_dir()?.join(".local/share")));
    let dirs = set("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    home.into_iter()
        .chain(env::split_paths(&dirs))
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join("applications"))
        .collect()
}

/// Only a desktop id, never a path from a client. The first file wins, including a hidden one.
pub(super) fn requested(folders: &[PathBuf], id: &str) -> bool {
    const LIMIT: u64 = 1 << 20;
    if id.is_empty() || id.contains('/') {
        return true;
    }
    let name = format!("{id}.desktop");
    for folder in folders {
        let open = File::options().read(true).custom_flags(libc::O_NONBLOCK).open(folder.join(&name));
        let file = match open {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(_) => return true,
        };
        let mut text = String::new();
        if !file.metadata().is_ok_and(|about| about.is_file())
            || !file.take(LIMIT + 1).read_to_string(&mut text).is_ok_and(|size| size as u64 <= LIMIT)
        {
            return true;
        }
        return text
            .lines()
            .map(str::trim)
            .skip_while(|line| *line != "[Desktop Entry]")
            .skip(1)
            .take_while(|line| !line.starts_with('['))
            .filter_map(|line| line.split_once('='))
            .any(|(key, value)| key.trim() == "X-Dwerg-Private" && value.trim() == "true");
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_launcher_names_its_app() {
        assert_eq!(unit(r"app-dwerg-org.example.Secret\x2dBox@a1.service").as_deref(), Some("org.example.Secret-Box"));
        assert_eq!(unit("app-flatpak-org.gnome.World.Secrets-23.scope").as_deref(), Some("org.gnome.World.Secrets"));
        assert_eq!(unit("session-2.scope"), None);
    }

    #[test]
    fn only_the_first_desktop_entry_can_ask_to_be_private() {
        let home = tempfile::tempdir().unwrap();
        let shared = tempfile::tempdir().unwrap();
        let folders = [home.path().to_owned(), shared.path().to_owned()];
        let app = "org.example.Vault";
        let file = format!("{app}.desktop");
        let text = "[Desktop Entry]\nType=Application\nName=Vault\nExec=vault %U\nX-Dwerg-Private=true\n";
        std::fs::write(shared.path().join(&file), text).unwrap();
        assert!(requested(&folders, app));
        std::fs::write(home.path().join(&file), "[Desktop Entry]\n[Desktop Action Open]\nX-Dwerg-Private=true")
            .unwrap();
        assert!(!requested(&folders, app));
        assert!(requested(&folders, "../other"));
    }
}
