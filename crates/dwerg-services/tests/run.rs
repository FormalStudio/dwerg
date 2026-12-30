//! The model of the dialog that runs a command.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{fs, os::unix::fs::PermissionsExt, path::Path};

use dwerg_services::{
    apps::{Apps, Session},
    run::{Completion, Mistake, Runner},
};

fn write(file: &Path, text: &str, mode: u32) {
    fs::write(file, text).unwrap();
    fs::set_permissions(file, fs::Permissions::from_mode(mode)).unwrap();
}

/// With some programs and apps.
fn stage() -> (tempfile::TempDir, Runner, Apps) {
    let folder = tempfile::tempdir().unwrap();
    let (bin, applications) = (folder.path().join("bin"), folder.path().join("applications"));
    [&bin, &applications].into_iter().for_each(|folder| fs::create_dir(folder).unwrap());
    for name in ["htop", "gnome-disks", "gnome-text-editor", "gnome-terminal"] {
        write(&bin.join(name), "", 0o755);
    }
    write(&bin.join("gnome-readme"), "", 0o644);
    let entry = |name: &str, more: &str| format!("[Desktop Entry]\nType=Application\nName={name}\n{more}");
    let editor = entry("Text Editor", "Exec=gnome-text-editor --new\n");
    write(&applications.join("org.example.Editor.desktop"), &editor, 0o644);
    let hidden = entry("Text Hidden", "Exec=htop\nNoDisplay=true\n");
    write(&applications.join("org.example.Hidden.desktop"), &hidden, 0o644);
    let monitor = entry("Processes", "Exec=htop\nTerminal=true\n");
    write(&applications.join("htop.desktop"), &monitor, 0o644);
    let runner = Runner::read(Some(folder.path().join("state/commands")), Some(bin.as_os_str()));
    let path = bin.to_str().unwrap().to_owned();
    let session = Session::new(|name| (name == "PATH").then(|| path.clone()));
    let apps = Apps::read(&[applications], &session);
    (folder, runner, apps)
}

#[test]
fn a_line_is_completed_to_what_was_run_to_programs_and_to_apps() {
    let (_folder, mut runner, apps) = stage();
    let program = |name: &str| Completion::Program(name.into());
    assert_eq!(runner.complete("", &apps), []);
    assert_eq!(runner.complete("gnome-te", &apps), [program("gnome-terminal"), program("gnome-text-editor")]);
    assert_eq!(runner.extend("gn").as_deref(), Some("gnome-"));
    assert_eq!(runner.extend("gnome-te"), None, "they go apart there");
    assert_eq!(runner.extend("gnome-d").as_deref(), Some("gnome-disks"));
    assert_eq!(runner.extend("gnome-r"), None, "it is no program");
    let editor = Completion::App { id: "org.example.Editor".into(), name: "Text Editor".into() };
    assert_eq!(runner.complete("edit", &apps), [editor]);
    runner.note("gnome-text-editor notes.txt")().unwrap();
    let before = Completion::Before("gnome-text-editor notes.txt".into());
    assert_eq!(runner.complete("gnome-tex", &apps), [before, program("gnome-text-editor")]);
}

#[test]
fn what_was_run_is_kept_for_the_next_time_and_only_for_the_user() {
    let (folder, mut runner, _) = stage();
    assert_eq!(runner.older(""), None);
    for line in ["htop", "gnome-disks", " secret --password=1", "htop ", "  "] {
        runner.note(line)().unwrap();
    }
    let file = folder.path().join("state/commands");
    assert_eq!(fs::read_to_string(&file).unwrap(), "gnome-disks\nhtop\n");
    assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    let mut runner = Runner::read(Some(file), None);
    assert_eq!(runner.newer(), None);
    assert_eq!(runner.older("half"), Some("htop"));
    assert_eq!(runner.older("htop"), Some("gnome-disks"));
    assert_eq!(runner.older("gnome-disks"), None);
    assert_eq!(runner.newer(), Some("htop"));
    assert_eq!(runner.newer(), Some("half"), "what was written is still there");
    assert_eq!(runner.newer(), None);
    runner.older("");
    runner.older("");
    runner.typed("gnome-disks");
    assert_eq!(runner.newer(), Some("htop"), "it is still that line");
    runner.typed("htop --tree");
    assert_eq!(runner.older("htop --tree"), Some("htop"));
    (0..150).for_each(|n| drop(runner.note(&format!("echo {n}"))));
    assert_eq!(std::iter::from_fn(|| runner.older("").map(drop)).count(), 100);
}

#[test]
fn a_line_starts_a_program_a_shell_or_an_app() {
    let (folder, runner, apps) = stage();
    let app = |line: &str| runner.app(line, false, &apps);
    let exec = |line: &str| app(line).map(|app| app.exec);
    let words = |words: &[&str]| Ok(words.iter().map(|word| (*word).to_owned()).collect::<Vec<_>>());
    assert_eq!(exec("gnome-text-editor 'my notes.txt'"), words(&["gnome-text-editor", "my notes.txt"]));
    assert_eq!(app("gnome-disks --all").unwrap().id, "gnome-disks");
    let whole = folder.path().join("bin/htop");
    let whole = whole.to_str().unwrap();
    assert_eq!((app(whole).unwrap().id, exec(whole)), ("htop".into(), words(&[whole])));
    for line in ["htop | sort", "htop > ~/list", "LANG=C htop", "gnome-text-editor ~/notes", "htop && gnome-disks"] {
        assert_eq!(exec(line), words(&["sh", "-c", line]));
    }
    assert_eq!(
        exec("gnome-disks https://example.org/?a=1&b=2"),
        words(&["gnome-disks", "https://example.org/?a=1&b=2"])
    );
    // By its name, and in the terminal that it wants.
    let editor = app("text editor").unwrap();
    assert_eq!((&*editor.id, editor.terminal), ("org.example.Editor", false));
    assert!(app("Processes").unwrap().terminal && !app("htop").unwrap().terminal);
    assert!(runner.app("htop", true, &apps).unwrap().terminal);
    assert_eq!(app("  "), Err(Mistake::Empty));
    assert_eq!(app("htop 'a"), Err(Mistake::OpenQuote));
    for missing in ["nothing", "gnome-readme", "./htop", "/nowhere/htop -a"] {
        let first = missing.split(' ').next().unwrap();
        assert_eq!(app(missing), Err(Mistake::NoProgram(first.into())));
    }
}
