//! The helper that is root: what it can be asked, and when it changes something.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    collections::BTreeSet,
    fs,
    io::{self, Write},
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use dwerg_store::helper::{self, Change, Place};

const POLICY: &str = include_str!("../../../packaging/store/org.dwerg.store.policy");
const NOBODY: u32 = 65534;
const FILE: &str = "/home/me/yay-12.5.0-1-x86_64.pkg.tar.zst";

/// Runs the real program as somebody who is not root, and returns what it said: that, once it has nothing else to object to.
fn ask(program: &Path, arguments: &[&str]) -> String {
    let mut command = Command::new(program);
    if rustix::process::geteuid().is_root() {
        command.uid(NOBODY).gid(NOBODY);
    }
    let out = command.args(arguments).stdin(Stdio::null()).output().unwrap();
    assert_eq!(out.status.code(), Some(1), "{arguments:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn it_takes_what_the_store_asks_and_nothing_that_is_wrong_with_it() {
    // The folder of the build can be closed to everybody else.
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let program = dir.path().join("helper");
    assert!(Command::new("cp").arg(env!("CARGO_BIN_EXE_dwerg-store-helper")).arg(&program).status().unwrap().success());
    let ask = |arguments: &[&str]| ask(&program, arguments);
    let fine: [&[&str]; 7] = [
        &["install", "btop", "gtk4", "libstdc++5"],
        &["install-needed", "btop"],
        &["install-files", FILE],
        &["install-needed-files", FILE],
        &["remove", "btop"],
        &["take-back", "btop"],
        &["upgrade"],
    ];
    assert_eq!(fine.map(|it| it[0]), helper::VERBS);
    for arguments in fine {
        assert_eq!(ask(arguments), "error: only root can change packages\n", "{arguments:?}");
    }
    let names = [
        "",
        "-Rdd",
        "--root=/tmp",
        "--",
        "btop --overwrite=*",
        "btop\n--root",
        "../btop",
        "extra/btop",
        "/tmp/btop.pkg.tar.zst",
        "https://example.org/x.pkg.tar.zst",
        "btop>=1",
        "btop=1-1",
        "$(id)",
        "`id`",
        ";id",
        "b\u{f6}top",
        ".btop",
    ];
    for name in names {
        for verb in ["install", "install-needed", "remove", "take-back"] {
            assert!(ask(&[verb, "btop", name]).ends_with("is no package\n"), "{verb} {name:?}");
        }
    }
    let files = [
        "yay-1-1-any.pkg.tar.zst",
        "./yay-1-1-any.pkg.tar.zst",
        "/tmp/../etc/yay-1-1-any.pkg.tar.zst",
        "/etc/shadow",
        "/tmp/yay-1-1-any.pkg.tar.zst.sig",
        "/tmp/yay.pkg.tar.zst",
        "/tmp/yay-1;id-1-any.pkg.tar.zst",
        "/tmp/-Rdd-1-1-any.pkg.tar.zst",
        "file:///tmp/yay-1-1-any.pkg.tar.zst",
        "--config=/tmp/x-1-1-any.pkg.tar.zst",
        "btop",
        "",
    ];
    for file in files {
        for verb in ["install-files", "install-needed-files"] {
            assert!(ask(&[verb, FILE, file]).ends_with("is no package\n"), "{verb} {file:?}");
        }
    }
    let wrong: [&[&str]; 12] = [
        &[],
        &["install"],
        &["install-files"],
        &["remove"],
        &["take-back"],
        &["upgrade", "btop"],
        &["Install", "btop"],
        &["install ", "btop"],
        &["-S", "btop"],
        &["downgrade", "btop"],
        &["--help"],
        &["", "btop"],
    ];
    for arguments in wrong {
        assert!(!ask(arguments).contains("only root"), "{arguments:?}");
    }
}

/// What the policy says under a key, for each action.
fn annotated<'a>(action: &'a str, key: &str) -> Vec<&'a str> {
    let begin = format!("<annotate key=\"org.freedesktop.policykit.{key}\">");
    let found = action.split_once(&begin).and_then(|(_, rest)| rest.split_once("</annotate>"));
    found.map(|(value, _)| value.split_whitespace().collect()).unwrap_or_default()
}

#[test]
fn the_policy_has_an_action_for_each_thing_and_says_what_a_yes_covers() {
    let mut verbs = BTreeSet::new();
    for action in POLICY.split("<action id=\"org.dwerg.store.").skip(1) {
        let id = action.split_once('"').unwrap().0;
        assert_eq!(annotated(action, "exec.argv1"), [id]);
        assert_eq!(annotated(action, "exec.path"), ["/usr/lib/dwerg/dwerg-store-helper"]);
        for (who, answer) in [("any", "auth_admin"), ("inactive", "auth_admin"), ("active", "auth_admin_keep")] {
            assert!(action.contains(&format!("<allow_{who}>{answer}</allow_{who}>")), "{id}");
        }
        let expected: &[&str] = match id {
            "install" => &["install-needed"],
            "install-files" => &["install-needed", "install-needed-files"],
            "install-needed-files" => &["install-needed", "install-files"],
            "remove" => &["take-back"],
            _ => &[],
        };
        let implied = annotated(action, "imply").into_iter();
        assert_eq!(
            implied.map(|it| it.strip_prefix("org.dwerg.store.").unwrap()).collect::<Vec<_>>(),
            expected,
            "{id}"
        );
        verbs.insert(id);
    }
    assert_eq!(verbs, BTreeSet::from(helper::VERBS));
}

/// A pacman that writes down what it is asked. `hang` has it wait where it downloads, `slow` where it changes something.
const PACMAN: &str = r#"#!/bin/sh
echo "$*" >> "$M/log"
case "$*" in
*" -w "*)
  if [ -e "$M/hang" ]; then
    # A shell hears of the signal once this has ended, as pacman waits for the process that downloads.
    trap 'echo "Interrupt signal received"; exit 1' INT
    (echo ' btop downloading...'; exec sleep 10)
  fi ;;
*) if [ -e "$M/slow" ]; then echo 'installing btop...'; sleep 0.5; fi ;;
esac
echo done"#;

struct Setup {
    dir: tempfile::TempDir,
    place: Place,
}

impl Setup {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        fs::create_dir_all(at("database/local")).unwrap();
        let script = PACMAN.replacen('\n', &format!("\nM='{}'\n", dir.path().display()), 1);
        fs::write(at("script"), script).unwrap();
        fs::set_permissions(at("script"), fs::Permissions::from_mode(0o755)).unwrap();
        // Another process copies it: one that is open here to be written, in a test beside this one, can not be run.
        assert!(Command::new("cp").arg(at("script")).arg(at("pacman")).status().unwrap().success());
        let place = Place { pacman: at("pacman"), database: at("database"), kept: at("kept"), asker: None };
        Self { place, dir }
    }

    /// Does this, and says a word or goes away once it has said `on`.
    fn serve(&self, change: Change, on: &str, says: Option<&str>) -> (io::Result<bool>, Vec<String>) {
        let (reads, writes) = io::pipe().unwrap();
        let mut writes = Some(writes);
        let mut said = Vec::new();
        let result = helper::serve(change, &self.place, reads, &mut |line| {
            said.push(line.to_owned());
            if line.contains(on) {
                match says {
                    Some(word) => writeln!(writes.as_mut().unwrap(), "{word}").unwrap(),
                    None => drop(writes.take()),
                }
            }
        });
        (result, said)
    }

    fn log(&self) -> Vec<String> {
        let log = fs::read_to_string(self.dir.path().join("log")).unwrap_or_default();
        log.lines().map(|line| line.replace("--noconfirm --noprogressbar --color=never ", "")).collect()
    }

    fn mark(&self, name: &str) {
        fs::write(self.dir.path().join(name), "").unwrap();
    }
}

fn install() -> Change {
    Change::Install { names: vec!["btop".into()], needed: false }
}

#[test]
fn it_fetches_then_asks_and_changes_only_after_a_yes() {
    let setup = Setup::new();
    let (result, said) = setup.serve(install(), helper::ASKS, Some(helper::GO));
    assert!(result.unwrap());
    assert_eq!(said, [helper::READY, "done", helper::ASKS, "done"]);
    assert_eq!(setup.log(), ["-S --needed -w -- btop", "-S --needed -- btop"]);
    // A no, and an end of whoever asked.
    for says in [Some(helper::CANCEL), None] {
        let setup = Setup::new();
        assert!(setup.serve(install(), helper::ASKS, says).0.is_err());
        assert_eq!(setup.log(), ["-S --needed -w -- btop"], "{says:?}");
    }
    let setup = Setup::new();
    let remove = Change::Remove(vec!["btop".into()]);
    assert!(setup.serve(remove, helper::ASKS, Some(helper::CANCEL)).0.is_err());
    assert_eq!(setup.log(), Vec::<String>::new());
}

#[test]
fn a_cancel_ends_a_download_and_nothing_ends_a_change() {
    let setup = Setup::new();
    setup.mark("hang");
    let began = Instant::now();
    assert!(setup.serve(install(), "downloading", Some(helper::CANCEL)).0.is_err());
    assert!(began.elapsed() < Duration::from_secs(5));
    assert_eq!(setup.log(), ["-S --needed -w -- btop"]);

    let setup = Setup::new();
    setup.mark("slow");
    let (reads, mut writes) = io::pipe().unwrap();
    let mut said = Vec::new();
    let result = helper::serve(install(), &setup.place, reads, &mut |line| {
        said.push(line.to_owned());
        let word = match line {
            helper::ASKS => helper::GO,
            "installing btop..." => helper::CANCEL,
            _ => return,
        };
        writeln!(writes, "{word}").unwrap();
    });
    assert!(result.unwrap(), "it goes on to its end");
    assert_eq!(said.last().unwrap(), "done");
}

#[test]
fn an_update_fetches_into_lists_of_its_own() {
    let setup = Setup::new();
    let (result, _) = setup.serve(Change::Upgrade, helper::ASKS, Some(helper::GO));
    assert!(result.unwrap());
    let [fetch, update] = &setup.log()[..] else { unreachable!("it runs twice") };
    let lists = fetch.strip_prefix("-Syuw --dbpath ").unwrap();
    assert!(lists.starts_with(setup.place.kept.to_str().unwrap()), "pacman's own lists are as they were until a yes");
    assert_eq!(update, "-Syu");
    assert!(!Path::new(lists).exists(), "nothing is left behind");
}

#[test]
fn a_file_is_taken_only_from_who_asks_and_never_through_a_link() {
    let setup = Setup::new();
    let file = setup.dir.path().join("yay-1-1-any.pkg.tar.zst");
    fs::write(&file, "it").unwrap();
    let files = |file: &Path| Change::Files { files: vec![file.to_owned()], needed: false };
    let uid = rustix::process::getuid().as_raw();
    let serve = |change, asker| {
        let place = Place { asker: Some(asker), ..setup.place.clone() };
        let (reads, mut writes) = io::pipe().unwrap();
        helper::serve(change, &place, reads, &mut |line| {
            if line == helper::ASKS {
                writeln!(writes, "go").unwrap();
            }
        })
    };
    assert!(serve(files(&file), uid + 1).unwrap_err().to_string().contains("belongs to somebody else"));
    let link = setup.dir.path().join("link-1-1-any.pkg.tar.zst");
    std::os::unix::fs::symlink(&file, &link).unwrap();
    assert!(serve(files(&link), uid).is_err());
    assert_eq!(setup.log(), Vec::<String>::new());
    assert!(serve(files(&file), uid).unwrap());
    let log = setup.log();
    assert!(log[0].starts_with("-U -- ") && !log[0].contains(file.to_str().unwrap()), "it is a copy: {log:?}");
}
