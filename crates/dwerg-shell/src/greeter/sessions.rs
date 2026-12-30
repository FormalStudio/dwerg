//! What can be logged into, from `/usr/share/wayland-sessions`.

use std::path::PathBuf;

use dwerg_curtain::{DESKTOP, SESSION};
use dwerg_services::{
    apps::{App, Apps, Session},
    bus,
};
use dwerg_setup::Sessions;

use crate::lock::login;

/// Has this one be seen in place of the login screen.
pub async fn return_to(session: dwerg_setup::Session) -> Result<(), dwerg_setup::Error> {
    Sessions::new(&bus::system().await?).return_to(&session).await
}

/// All of them, the one to begin with first. X11's are left out: greetd starts no server for them.
pub fn installed(variable: impl Fn(&str) -> Option<String>) -> Vec<App> {
    let shared = variable("XDG_DATA_DIRS").filter(|dirs| !dirs.is_empty());
    let shared = shared.unwrap_or_else(|| "/usr/local/share:/usr/share".to_owned());
    let folders: Vec<PathBuf> = std::env::split_paths(&shared).map(|dir| dir.join("wayland-sessions")).collect();
    let session = Session { desktops: Vec::new(), ..Session::new(variable) };
    let mut found: Vec<_> = Apps::read(&folders, &session).iter().filter(|app| app.shown).cloned().collect();
    found.sort_by_key(|app| app.id != DESKTOP);
    found
}

/// What greetd is to start for it. Beside the first login screen the session has the terminal that greetd found for both.
pub fn start(app: &App, is_beside: bool) -> login::Session {
    let desktops = if app.desktops.is_empty() { app.name.clone() } else { app.desktops.join(":") };
    // greetd names no terminal at the first one, since it would change to it at once.
    let terminal = (!is_beside).then(|| format!("XDG_VTNR={SESSION}"));
    let env = [
        "XDG_SESSION_TYPE=wayland".to_owned(),
        format!("XDG_SESSION_DESKTOP={}", app.id),
        format!("DESKTOP_SESSION={}", app.id),
        format!("XDG_CURRENT_DESKTOP={desktops}"),
    ];
    login::Session {
        cmd: app.exec.iter().map(|word| quoted(word)).collect(),
        env: env.into_iter().chain(terminal).collect(),
    }
}

/// A word that a shell reads as it is.
fn quoted(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use std::{fs, process::Command};

    use super::*;

    #[test]
    fn ours_is_the_first_and_hidden_ones_are_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("wayland-sessions");
        fs::create_dir(&folder).unwrap();
        for (id, more) in [
            ("a", "Name=A"),
            ("dwerg", "Name=Dwerg\nDesktopNames=Dwerg;GNOME"),
            ("z", "Name=Z\nNoDisplay=true"),
            ("y", "Name=Y\nTryExec=/nowhere/y"),
        ] {
            let text = format!("[Desktop Entry]\nType=Application\nExec=/bin/{id} \"it's\"\n{more}\n");
            fs::write(folder.join(format!("{id}.desktop")), text).unwrap();
        }
        let data = dir.path().display().to_string();
        let found = installed(|name| (name == "XDG_DATA_DIRS").then(|| data.clone()));
        assert_eq!(found.iter().map(|app| app.id.as_str()).collect::<Vec<_>>(), ["dwerg", "a"]);
        let has_terminal = |is_beside| start(&found[0], is_beside).env.contains(&"XDG_VTNR=8".to_owned());
        assert!(has_terminal(false) && !has_terminal(true));
        let session = start(&found[0], false);
        assert_eq!(session.cmd, ["'/bin/dwerg'", r"'it'\''s'"]);
        assert!(session.env.contains(&"XDG_CURRENT_DESKTOP=Dwerg:GNOME".to_owned()));
    }

    #[test]
    fn a_shell_reads_every_word_as_it_was() {
        for word in ["", "a b", "it's", "$(id)", "`id`; exit 3", "\\", "a\nb"] {
            let said = Command::new("sh").args(["-c", &format!("printf %s {}", quoted(word))]).output().unwrap();
            assert_eq!(String::from_utf8(said.stdout).unwrap(), word);
        }
    }
}
