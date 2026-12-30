//! The helper that is root: what it can be asked, and when it changes something.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read, Write},
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use dwerg_store::helper::{self, Change, Place, Recipe, Told};
use fspec_gate::{Machine, Said, Unseen};
use tar::EntryType;

const POLICY: &str = include_str!("../../../packaging/store/org.dwerg.store.policy");
const NOBODY: u32 = 65534;
const FILE: &str = "/home/me/yay-12.5.0-1-x86_64.pkg.tar";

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
    let fine: [&[&str]; 6] = [
        &["install", "btop", "gtk4", "libstdc++5"],
        &["install-needed", "btop"],
        &["install-files", FILE],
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
        "/tmp/btop.pkg.tar",
        "https://example.org/x.pkg.tar",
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
        "yay-1-1-any.pkg.tar",
        "./yay-1-1-any.pkg.tar",
        "/tmp/../etc/yay-1-1-any.pkg.tar",
        "/etc/shadow",
        "/tmp/yay-1-1-any.pkg.tar.sig",
        "/tmp/yay.pkg.tar",
        "/tmp/yay-1-1-any.pkg.tar.zst",
        "/tmp/yay-1;id-1-any.pkg.tar",
        "/tmp/-Rdd-1-1-any.pkg.tar",
        "file:///tmp/yay-1-1-any.pkg.tar",
        "--config=/tmp/x-1-1-any.pkg.tar",
        "btop",
        "",
    ];
    for file in files {
        assert!(ask(&["install-files", FILE, file]).ends_with("is no package\n"), "{file:?}");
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
            "install" | "install-files" => &["install-needed"],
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

/// A pacman that writes down what it is asked, and keeps the files that it is given and the mode of their folder. `hang` has it
/// wait where it downloads, `slow` where it changes something.
const PACMAN: &str = r#"#!/bin/sh
echo "$*" >> "$M/log"
case "$*" in *--noprogressbar*" -D "* | *" -D "*--noprogressbar*) echo "error: invalid option '--noprogressbar'"; exit 1 ;; esac
for file; do
  case $file in
  /*.pkg.tar*) cp "$file" "$M/given"; stat -c %a "${file%/*}" > "$M/mode"; ls -A "${file%/*}" > "$M/beside" ;;
  esac
done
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
        fs::create_dir_all(at("root")).unwrap();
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
        let result = helper::serve(change, &self.place, &nothing_there(&self.root()), reads, &mut |line| {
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

    /// Has it install packages that were built. `answer` has the word for each question, or goes away.
    fn installs(
        &self,
        files: &[&Path],
        told: &Told,
        mut answer: impl FnMut(&[Unseen]) -> Option<String>,
    ) -> (io::Result<bool>, Vec<String>) {
        let (reads, writes) = io::pipe().unwrap();
        let mut writes = Some(writes);
        let mut said = Vec::new();
        let change = Change::Files(files.iter().map(|file| file.to_path_buf()).collect());
        let result = helper::serve(change, &self.place, &nothing_there(&self.root()), reads, &mut |line| {
            said.push(line.to_owned());
            let word = match line {
                helper::READY => Some(format!("{}{}", helper::BUILT_FROM, serde_json::to_string(told).unwrap())),
                helper::ASKS => Some(helper::GO.to_owned()),
                _ => match line.strip_prefix(helper::ASKS_ABOUT) {
                    Some(unseen) => answer(&serde_json::from_str::<Vec<Unseen>>(unseen).unwrap()),
                    None => return,
                },
            };
            match word {
                Some(word) => writeln!(writes.as_mut().unwrap(), "{word}").unwrap(),
                None => drop(writes.take()),
            }
        });
        assert_eq!(fs::read_dir(&self.place.kept).unwrap().count(), 0, "nothing is left behind");
        (result, said)
    }

    fn root(&self) -> PathBuf {
        self.dir.path().join("root")
    }

    /// A package as makepkg leaves it, named like this.
    fn built(&self, name: &str, holds: &[Holds]) -> PathBuf {
        let info = format!("pkgname = {name}\npkgver = 1-1\n");
        self.packed(name, &[&[file(".PKGINFO", &info)], holds].concat())
    }

    fn packed(&self, name: &str, holds: &[Holds]) -> PathBuf {
        let path = self.dir.path().join(format!("{name}-1-1-any.pkg.tar"));
        fs::write(&path, packed(holds)).unwrap();
        path
    }

    /// What is in the archive that pacman got.
    fn given(&self) -> String {
        let mut text = String::new();
        let given = self.dir.path().join("given");
        let mut archive = tar::Archive::new(fspec_gate::contents(&given).unwrap());
        for entry in archive.entries().unwrap() {
            let mut entry = entry.unwrap();
            if !entry.path().unwrap().starts_with(".MTREE") {
                entry.read_to_string(&mut text).unwrap();
            }
        }
        text
    }

    fn log(&self) -> Vec<String> {
        let log = fs::read_to_string(self.dir.path().join("log")).unwrap_or_default();
        log.lines().map(|line| line.replace("--noconfirm --color=never ", "").replace("--noprogressbar ", "")).collect()
    }

    fn mark(&self, name: &str) {
        fs::write(self.dir.path().join(name), "").unwrap();
    }
}

/// A machine on which there is nothing of anybody.
fn nothing_there(root: &Path) -> Machine<'_> {
    let run = &|program: &str, arguments: &[&str]| {
        let said = |status, stdout: &str| Ok(Said { status, stdout: stdout.into(), stderr: String::new() });
        match (program, arguments) {
            ("pacman-conf", ["DBPath"]) => said(0, "/var/lib/pacman/\n"),
            ("pacman-conf", ["CacheDir"]) => said(0, "/var/cache/pacman/pkg/\n"),
            ("pacman-conf", ["GPGDir"]) => said(0, "/etc/pacman.d/gnupg/\n"),
            ("pacman-conf", ["HookDir"]) => said(0, "/etc/pacman.d/hooks/\n"),
            ("pacman", ["-Ql"]) => said(0, ""),
            ("pacman", ["-Qqo", ..]) => said(1, ""),
            _ => unreachable!("it only asks: {program} {arguments:?}"),
        }
    };
    Machine { root, run }
}

/// Something in a package: its path, what it is, its mode, and what is in it or where it leads.
type Holds = (&'static str, EntryType, u32, String);

fn file(path: &'static str, text: &str) -> Holds {
    (path, EntryType::Regular, 0o644, text.to_owned())
}

fn packed(holds: &[Holds]) -> Vec<u8> {
    let mut archive = tar::Builder::new(Vec::new());
    for (path, kind, mode, text) in holds {
        let mut header = tar::Header::new_ustar();
        header.set_entry_type(*kind);
        header.set_mode(*mode);
        header.set_uid(0);
        header.set_gid(0);
        header.set_username("root").unwrap();
        header.set_groupname("root").unwrap();
        header.set_mtime(0);
        header.set_path(path).unwrap();
        let text = if kind.is_file() {
            text.as_bytes()
        } else {
            header.set_link_name(text).unwrap();
            &[]
        };
        header.set_size(text.len() as u64);
        header.set_cksum();
        archive.append(&header, text).unwrap();
    }
    archive.into_inner().unwrap()
}

/// What the packages of these names are built from, each from a script of its own. The user was shown these files of each.
fn told(names: &[&str], files: &[(&str, &str)]) -> Told {
    let files: BTreeMap<_, _> = files.iter().map(|(name, text)| ((*name).to_owned(), (*text).to_owned())).collect();
    let recipe = |name: &&str| Recipe { base: (*name).into(), names: vec![(*name).into()], files: files.clone() };
    Told { needed: Vec::new(), recipes: names.iter().map(recipe).collect() }
}

fn yes(unseen: &[Unseen]) -> Option<String> {
    let ids: Vec<_> = unseen.iter().map(|it| it.id().unwrap()).collect();
    Some(format!("{}{}", helper::YES_TO, ids.join(" ")))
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
    let result = helper::serve(install(), &setup.place, &nothing_there(&setup.root()), reads, &mut |line| {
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

const HOOK: &str = "usr/share/libalpm/hooks/paint.hook";

#[test]
fn a_package_in_which_nothing_acts_is_written_anew_and_installed_without_a_question() {
    let setup = Setup::new();
    let paint = setup.built("paint", &[file("usr/share/paint/about", "it")]);
    let (result, said) = setup.installs(&[&paint], &told(&["paint"], &[]), |_| unreachable!("nothing acts"));
    assert!(result.unwrap());
    assert_eq!(said, [helper::READY, helper::ASKS, "done"]);
    let [log] = &setup.log()[..] else { unreachable!("it runs once") };
    let given = log.strip_prefix("-U -- ").unwrap();
    assert!(given.starts_with(setup.place.kept.to_str().unwrap()) && !given.contains(' '), "it is the gate's: {given}");
    assert!(setup.given().ends_with("it"));
    let read = |name: &str| fs::read_to_string(setup.dir.path().join(name)).unwrap();
    assert_eq!((read("mode").trim(), read("beside").lines().count()), ("700", 1), "nobody else sees or changes it");
}

#[test]
fn whatever_acts_is_asked_about_and_only_a_yes_to_exactly_that_installs_it() {
    let program = |path, mode| (path, EntryType::Regular, mode, "\u{7f}ELF\0".to_owned());
    let cases: [(Holds, &str); 6] = [
        (file(HOOK, "[Trigger]\n"), "a hook"),
        (file("usr/lib/systemd/system/paint.service", "[Service]\nExecStart=/usr/bin/paint\n"), "a unit"),
        (program("usr/bin/paint", 0o4755), "a program with the rights of root"),
        (program("usr/bin/mount.paint", 0o755), "a helper of mount"),
        (file("usr/share/bash-completion/completions/sudo", "true\n"), "a completion of another command"),
        (file("usr/lib/tmpfiles.d/paint.conf", ""), "an empty file that root goes by"),
    ];
    for (holds, what) in cases {
        let setup = Setup::new();
        let paint = setup.built("paint", std::slice::from_ref(&holds));
        // That it was read before the build says nothing of where it goes to.
        let told = told(&["paint"], &[("file", &holds.3)]);
        let (result, said) = setup.installs(&[&paint], &told, |_| None);
        assert!(result.is_err() && !said.iter().any(|line| line == helper::ASKS), "{what}");
        assert_eq!(setup.log(), Vec::<String>::new(), "{what}");

        let mut asked = 0;
        let (result, _) = setup.installs(&[&paint], &told, |unseen| {
            asked += 1;
            assert_eq!(unseen[0].items[0].path, format!("/{}", holds.0), "{what}");
            assert_eq!((unseen.len(), unseen[0].items.len(), &*unseen[0].package), (1, 1, "paint"));
            if asked == 1 {
                return Some(format!("{}sha256-{}", helper::YES_TO, "0".repeat(64)));
            }
            assert!(setup.log().is_empty(), "a yes to something else is none to this");
            yes(unseen)
        });
        assert_eq!((result.unwrap(), asked, setup.log().len()), (true, 2, 1), "{what}");
    }
}

#[test]
fn what_is_installed_is_what_the_yes_was_to() {
    let setup = Setup::new();
    let paint = setup.built("paint", &[file(HOOK, "agreed")]);
    let other = || setup.built("paint", &[file(HOOK, "changed")]);
    // The file of the user changes after the question. The one that was asked about is still there.
    let (result, _) = setup.installs(&[&paint], &told(&["paint"], &[]), |unseen| {
        other();
        yes(unseen)
    });
    assert!(result.unwrap() && setup.given().ends_with("agreed"));

    // The one that was asked about is gone as well.
    let (setup, mut asked) = (Setup::new(), Vec::new());
    let paint = setup.built("paint", &[file(HOOK, "agreed")]);
    let (result, _) = setup.installs(&[&paint], &told(&["paint"], &[]), |unseen| {
        asked.push(unseen[0].items[0].text.clone().unwrap());
        if asked.len() > 1 {
            return None;
        }
        setup.built("paint", &[file(HOOK, "changed")]);
        for folder in fs::read_dir(&setup.place.kept).unwrap() {
            for archive in fs::read_dir(folder.unwrap().path()).unwrap() {
                fs::remove_file(archive.unwrap().path()).unwrap();
            }
        }
        yes(unseen)
    });
    assert!(result.is_err());
    assert_eq!((asked.join(" "), setup.log()), ("agreed changed".to_owned(), Vec::new()));
}

#[test]
fn a_yes_for_one_transaction_is_none_for_another() {
    let setup = Setup::new();
    let paint = setup.built("paint", &[file(HOOK, "one")]);
    let mut first = None;
    assert!(
        setup
            .installs(&[&paint], &told(&["paint"], &[]), |it| {
                first = yes(it);
                first.clone()
            })
            .0
            .unwrap()
    );
    // The same package is asked about again, and the old word is no answer for the next build of it.
    let mut asked = 0;
    let again = setup.installs(&[&paint], &told(&["paint"], &[]), |_| {
        asked += 1;
        None
    });
    assert!(again.0.is_err() && asked == 1);
    setup.built("paint", &[file(HOOK, "two")]);
    let next = setup.installs(&[&paint], &told(&["paint"], &[]), |_| {
        asked += 1;
        first.take()
    });
    assert!(next.0.is_err() && asked == 3);
    assert_eq!(setup.log().len(), 1);
}

#[test]
fn several_packages_are_asked_about_together_and_installed_together() {
    let setup = Setup::new();
    let lib = setup.built("lib", &[file(HOOK, "lib")]);
    let app = setup.built("app", &[file("usr/share/libalpm/hooks/app.hook", "app")]);
    let doc = setup.built("doc", &[file("usr/share/doc/app", "doc")]);
    let told = Told { needed: vec!["doc".into(), "lib".into()], ..told(&["lib", "app", "doc"], &[]) };
    let mut asked = Vec::new();
    let (result, _) = setup.installs(&[&lib, &app, &doc], &told, |unseen| {
        asked.push(unseen.iter().map(|it| it.package.clone()).collect::<Vec<_>>().join(" "));
        let ids: Vec<_> = unseen.iter().map(|it| it.id().unwrap()).collect();
        match asked.len() {
            // Each is the answer to its own question.
            1 => Some(format!("{}{}", helper::YES_TO, ids.iter().rev().cloned().collect::<Vec<_>>().join(" "))),
            // One yes is not one to all.
            2 => Some(format!("{}{}", helper::YES_TO, ids[0])),
            _ => yes(unseen),
        }
    });
    assert!(result.unwrap());
    assert_eq!(asked, ["app lib", "app lib", "lib"]);
    let [install, because] = &setup.log()[..] else { unreachable!("it runs twice") };
    assert_eq!(install.split(' ').skip(2).count(), 3, "{install}");
    assert_eq!(because, "-D --asdeps -- doc lib");
}

#[test]
fn what_the_gate_can_not_judge_is_refused_and_nothing_is_installed() {
    let info = |text: &str| file(".PKGINFO", text);
    let plain = "pkgname = paint\npkgver = 1-1\n";
    let cases: [(&str, Vec<Holds>); 6] = [
        ("another package", vec![info("pkgname = sudo\npkgver = 1-1\n")]),
        ("two names", vec![info("pkgname = paint\npkgname = sudo\npkgver = 1-1\n")]),
        ("two that say what it is", vec![info(plain), info("pkgname = sudo\npkgver = 1-1\n")]),
        ("nothing that says what it is", vec![file("usr/share/paint", "")]),
        ("another version", vec![info("pkgname = paint\npkgver = 2-1\n")]),
        ("an install script that nobody was shown", vec![info(plain), file(".INSTALL", "post_install() { true; }\n")]),
    ];
    for (what, holds) in cases {
        let setup = Setup::new();
        let (paint, fine) = (setup.packed("paint", &holds), setup.built("fine", &[]));
        let told = told(&["fine", "paint"], &[("PKGBUILD", "install=logo.png")]);
        let (result, said) = setup.installs(&[&fine, &paint], &told, |_| unreachable!("it is no question: {what}"));
        assert!(!result.unwrap(), "{what}");
        let refused = said.last().unwrap();
        assert!(refused.starts_with(&format!("{}paint is not installed: ", helper::REFUSED)), "{what}: {refused}");
        assert_eq!(setup.log(), Vec::<String>::new(), "{what}");
    }
    let script = "post_install() { true; }\n";
    let setup = Setup::new();
    let paint = setup.built("paint", &[file(".INSTALL", script)]);
    assert!(setup.installs(&[&paint], &told(&["paint"], &[("paint.install", script)]), yes).0.unwrap(), "it was shown");
}

#[test]
fn a_file_is_taken_only_from_who_asks_and_never_through_a_link() {
    let uid = rustix::process::getuid().as_raw();
    let mut setup = Setup::new();
    let paint = setup.built("paint", &[]);
    let link = setup.dir.path().join("link-1-1-any.pkg.tar");
    std::os::unix::fs::symlink(&paint, &link).unwrap();
    setup.place.asker = Some(uid + 1);
    let (result, said) = setup.installs(&[&paint], &told(&["paint"], &[]), yes);
    assert!(!result.unwrap() && said.last().unwrap().contains("somebody else"), "{said:?}");
    setup.place.asker = Some(uid);
    assert!(!setup.installs(&[&link], &told(&["link"], &[]), yes).0.unwrap());
    assert_eq!(setup.log(), Vec::<String>::new());
    assert!(setup.installs(&[&paint], &told(&["paint"], &[]), yes).0.unwrap());
}

#[test]
fn what_the_helper_is_told_has_to_be_whole_and_plain() {
    let setup = Setup::new();
    let paint = setup.built("paint", &[]);
    let newer = setup.dir.path().join("paint-2-1-any.pkg.tar");
    fs::copy(&paint, &newer).unwrap();
    let whole = told(&["paint"], &[]);
    let [one] = &whole.recipes[..] else { unreachable!() };
    let of = |change: &dyn Fn(&mut Told)| {
        let mut told = whole.clone();
        change(&mut told);
        told
    };
    let wrong = [
        of(&|it| it.recipes.clear()),
        of(&|it| it.recipes.push(one.clone())),
        of(&|it| it.recipes[0].names.push("-Rdd".into())),
        of(&|it| it.recipes[0].base = "../paint".into()),
        of(&|it| it.needed.push("glibc".into())),
        of(&|it| it.needed.push("--root=/tmp".into())),
    ];
    for told in wrong {
        assert!(setup.installs(&[&paint], &told, yes).0.is_err(), "{told:?}");
    }
    assert!(setup.installs(&[&paint, &newer], &whole, yes).0.is_err(), "one could take the place of the other");

    let machine_root = setup.root();
    let hears = |input: Box<dyn Read + Send>| {
        let change = Change::Files(vec![paint.clone()]);
        helper::serve(change, &setup.place, &nothing_there(&machine_root), input, &mut |_| {})
    };
    let json = serde_json::to_string(&whole).unwrap();
    let begin = helper::BUILT_FROM;
    let more = json.replacen('{', r#"{"yes":true,"#, 1);
    for words in [
        String::new(),
        "go\n".into(),
        "cancel\n".into(),
        format!("{json}\ngo\n"),
        format!("{begin}{more}\ngo\n"),
        format!("{begin}{}\ngo\n", &json[1..]),
        // It was cut off.
        format!("{begin}{json}"),
        format!("{begin}{json}\ngo"),
    ] {
        assert!(hears(Box::new(io::Cursor::new(words.clone()))).is_err(), "{words}");
    }
    // One that never ends its line would fill the memory.
    assert!(hears(Box::new(io::repeat(b'a'))).is_err());
    assert_eq!(setup.log(), Vec::<String>::new());
}
