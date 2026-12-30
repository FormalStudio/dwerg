//! The real sources and both engines, on a machine that is made up.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod machine;

use std::{
    fs,
    fs::File,
    os::unix::process::CommandExt,
    process::Command,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, Sender, channel},
    },
    time::{Duration, Instant},
};

use async_io::block_on;
use dwerg_store::{
    App, AppId, BuildScript, Catalog, Engine, EngineKind, Environment, Error, Icon, Installed, Job, Kind, Listing,
    Offer, OfferId, OnMachine, Outcome, Phase, Preferences, Question, Reach, Removal, Scope, Source, SourceId,
    SourceInfo, SpecEntry, Store, StoreEngine, StoreList, Update, helper,
};
use fspec_gate::{Item, Unseen};

use crate::machine::{
    FLATHUB, LIMIT, Machine, Then, asks, aur, distro, ended, extra, finish, finish_with, flathub, flatpak, gzip, lacks,
    make_programs, operation, until, wait,
};

const PAINT: &str = "app/org.example.Paint/x86_64/stable";

fn offer(store: &Store, id: &OfferId) -> Offer {
    store.catalog().with_offer(id).unwrap_or_else(|| unreachable!("{id} is not listed")).1.clone()
}

fn found(store: &Store, query: &str, id: &OfferId) -> Offer {
    let (apps, failed) = block_on(store.search(query));
    assert_eq!(failed, []);
    apps.iter().flat_map(|app| &app.offers).find(|offer| offer.id == *id).unwrap().clone()
}

fn version(store: &Store, id: &OfferId) -> Option<String> {
    store.catalog().with_offer(id)?.1.installed.as_ref()?.version.clone()
}

fn is_installed(store: &Store, id: &OfferId) -> bool {
    store.catalog().with_offer(id).is_some_and(|(_, offer)| offer.installed.is_some())
}

#[test]
fn an_app_that_several_sources_have_is_one_entry() {
    let machine = Machine::new();
    let store = machine.store();
    let catalog = block_on(store.load());
    assert_eq!(catalog.failed, []);
    let names: Vec<_> = catalog.sources.iter().map(|source| &*source.name).collect();
    assert_eq!(names, ["Arch Linux", "Flathub", "AUR"]);
    let names: Vec<_> = catalog.apps().iter().map(|app| &*app.name).collect();
    assert_eq!(names, ["btop", "glibc", "Notes", "Paint"]);

    let notes = catalog.get(&AppId("org.example.Notes".into())).unwrap();
    let offers: Vec<_> = notes.offers.iter().map(|offer| offer.id.clone()).collect();
    assert_eq!(offers, [distro("notes"), flathub("org.example.Notes")]);
    assert_eq!(notes.summary, "Write things down", "the first source says what it is");
    assert_eq!(notes.screenshots.len(), 1, "the other one has what that lacks");
    let icon = machine.path("root/usr/share/swcatalog/icons/archlinux-arch-extra/64x64/notes.png");
    assert_eq!(notes.icon, Some(Icon::File(icon)));
    let [ours, theirs] = &notes.offers[..] else { unreachable!("there are two") };
    assert_eq!((ours.repository.as_deref(), ours.version.as_deref()), (Some("extra"), Some("2.0-1")));
    assert_eq!((theirs.version.as_deref(), theirs.download_size), (Some("2.1"), Some(3_000_000)));
    assert_eq!(ours.installed.as_ref().unwrap().version.as_deref(), Some("1.0-1"));

    let (apps, failed) = block_on(store.search("paint"));
    assert_eq!(failed, []);
    let paint = &apps[0];
    let offers: Vec<_> = paint.offers.iter().map(|offer| offer.id.clone()).collect();
    assert_eq!(offers, [flathub("org.example.Paint"), aur("paint-bin")], "it has the same home on the web");
    assert_eq!(paint.offers[1].aur.as_ref().unwrap().votes, 7);
}

#[test]
fn a_source_that_fails_leaves_the_others() {
    let machine = Machine::new();
    machine.write("root/var/lib/pacman/sync/extra.db", b"<html>log in first</html>");
    let catalog = block_on(machine.store().load());
    assert!(catalog.with_offer(&flathub("org.example.Paint")).is_some());
    assert!(catalog.failed.iter().any(|(name, _)| name == "Arch Linux"));
}

#[test]
fn a_package_is_installed_and_removed_by_the_helper() {
    let machine = Machine::new();
    let store = machine.store();
    block_on(store.load());
    let btop = distro("btop");
    let told = finish(&store.install(&offer(&store, &btop)), true);
    assert_eq!(told.result, Ok(()));
    assert_eq!(told.phases, [Phase::Authorizing, Phase::Preparing, Phase::Installing]);
    assert_eq!(machine.changes(), ["helper install btop"]);
    assert!(is_installed(&store, &btop));
    let told = finish(&store.remove(&offer(&store, &btop)), true);
    assert_eq!((told.result, told.phases.last()), (Ok(()), Some(&Phase::Removing)));
    assert_eq!(machine.changes(), ["helper remove btop"]);
    assert!(!is_installed(&store, &btop));
    assert_eq!(finish(&store.undo(&offer(&store, &btop)), true).result, Ok(()));
    assert!(is_installed(&store, &btop), "what was removed is back");
}

#[test]
fn a_no_and_a_lock_are_told_apart() {
    let machine = Machine::new();
    let store = machine.store();
    block_on(store.load());
    let btop = offer(&store, &distro("btop"));
    machine.write("busy", b"");
    assert_eq!(finish(&store.install(&btop), true).result, Err(Error::Busy));
    machine.write("deny", b"");
    assert_eq!(finish(&store.install(&btop), true).result, Err(Error::Denied));
}

#[test]
fn a_download_is_cancelled_through_the_helper() {
    let machine = Machine::new();
    machine.write("hang", b"");
    let store = machine.store();
    block_on(store.load());
    let transaction = store.install(&offer(&store, &distro("btop")));
    until(&transaction, Phase::Downloading);
    assert!(transaction.cancel());
    assert_eq!(finish(&transaction, true).result, Err(Error::Cancelled));
    assert_eq!(fs::read_to_string(machine.path("heard")).unwrap(), "cancel\n");
    assert!(!is_installed(&store, &distro("btop")));
}

#[test]
fn what_the_machine_has_counts_and_not_how_the_helper_ended() {
    let machine = Machine::new();
    machine.write("dies", b"");
    let store = machine.store();
    block_on(store.load());
    let transaction = store.install(&offer(&store, &distro("btop")));
    assert_eq!(finish(&transaction, true).result, Ok(()), "it is there");
    assert!(!transaction.cancel(), "it is over");
}

#[test]
fn a_flatpak_is_installed_where_its_remote_is_and_the_store_says_so_before() {
    let machine = Machine::new();
    with_flathub_twice(&machine);
    let store = machine.store();
    block_on(store.load());
    let all = flathub("org.example.Paint");
    assert_eq!(store.scope(&all), Ok(Scope { reach: Reach::Machine, entry: None }));
    assert_eq!(finish(&store.install(&offer(&store, &all)), true).result, Ok(()));
    assert_eq!(machine.changes(), [format!("flatpak install -y --system flathub {PAINT}")]);
    assert!(is_installed(&store, &all), "it is this very offer that is there now");
    assert_eq!(finish(&store.undo(&offer(&store, &all)), true).result, Ok(()));
    assert_eq!(machine.changes(), [format!("flatpak uninstall -y --system {PAINT}")]);

    let own = flatpak("flathub", Reach::User, "org.example.Paint");
    assert_eq!(store.scope(&own), Ok(Scope { reach: Reach::User, entry: None }));
    let told = finish(&store.install(&offer(&store, &own)), true);
    assert_eq!((told.result, told.phases), (Ok(()), vec![Phase::Preparing, Phase::Downloading]));
    assert_eq!(machine.changes(), [format!("flatpak install -y --user flathub {PAINT}")]);
    let there = offer(&store, &own);
    let installed = there.installed.as_ref().unwrap();
    assert_eq!((installed.reach, installed.commit.as_deref()), (Reach::User, Some("p1p1p1p1p1p1")));
    assert_eq!(finish(&store.remove(&there), true).result, Ok(()));
    assert_eq!(machine.changes(), [format!("flatpak uninstall -y --user {PAINT}")]);
    assert!(!is_installed(&store, &own));
    machine.write("gone", b"");
    assert_eq!(finish(&store.install(&there), true).result, Err(Error::NotFound("Paint".into())));
}

#[test]
fn two_remotes_of_one_name_are_told_apart_by_a_field_and_not_by_their_names() {
    let machine = Machine::new();
    let store = machine.store();
    let shown = |store: &Store| {
        let catalog = block_on(store.load());
        let paint = catalog.get(&AppId("org.example.Paint".into())).unwrap().clone();
        paint.offers.iter().map(|it| (it.source_name.clone(), it.installation)).collect::<Vec<_>>()
    };
    let name = || "Flathub".to_owned();
    assert_eq!(shown(&store), [(name(), None)], "there is only one");
    with_flathub_twice(&machine);
    machine.write("flatpak-apps", older("flathub", "system").as_bytes());
    assert_eq!(shown(&store), [(name(), Some(Reach::Machine)), (name(), Some(Reach::User))]);
    let btop = offer(&store, &distro("btop"));
    assert_eq!(btop.installation, None);
}

#[test]
fn a_flatpak_that_is_being_fetched_is_ended_with_all_that_it_started() {
    let machine = Machine::new();
    machine.write("hang", b"");
    let store = machine.store();
    block_on(store.load());
    let transaction = store.install(&offer(&store, &flathub("org.example.Paint")));
    until(&transaction, Phase::Downloading);
    wait("the program", || machine.path("hangs").exists().then_some(()));
    let began = Instant::now();
    transaction.cancel();
    assert_eq!(finish(&transaction, true).result, Err(Error::Cancelled));
    // The pipe is read to its end, which a `sleep` that lives on would hold open.
    assert!(began.elapsed() < Duration::from_secs(20));
}

/// The same without the folder of the transaction, which has another name each time.
fn plain(changes: Vec<String>) -> Vec<String> {
    let plain = |word: &str| match word.split_once("/work/") {
        Some((before, rest)) => format!("{before}/{}", rest.split_once('/').unwrap().1),
        None => word.to_owned(),
    };
    changes.iter().map(|line| line.split(' ').map(plain).collect::<Vec<_>>().join(" ")).collect()
}

fn built(name: &str) -> String {
    format!("M/cache/aur/{name}/made/{name}-9-1-any.pkg.tar")
}

/// What the helper was told of packages that were built, each time.
fn told_of_built(machine: &Machine) -> Vec<helper::Told> {
    let told = fs::read_to_string(machine.path("told")).unwrap();
    told.lines().map(|line| serde_json::from_str(line.strip_prefix(helper::BUILT_FROM).unwrap()).unwrap()).collect()
}

/// What a package is built from here, unless a test says otherwise.
fn recipe(name: &str) -> helper::Recipe {
    let files = [(".SRCINFO", "pkgbase".to_owned()), ("PKGBUILD", format!("pkgname={name}\n"))];
    let files = files.map(|(name, text)| (name.to_owned(), text)).into();
    helper::Recipe { base: name.into(), names: vec![name.into()], files }
}

const MAKE: &str = "makepkg --noconfirm --nocheck --nocolor --force";

#[test]
fn a_package_of_the_aur_is_shown_then_built_and_installed() {
    let machine = Machine::new();
    let store = machine.store();
    block_on(store.load());
    let id = aur("paint-bin");
    let paint = found(&store, "paint", &id);

    let refused = finish(&store.install(&paint), false);
    assert_eq!((refused.result, machine.changes()), (Err(Error::Cancelled), Vec::new()), "a no changes nothing");
    let [Question::Build(scripts)] = &refused.questions[..] else { unreachable!("it asks once") };
    let shown: Vec<_> =
        scripts.iter().map(|script| (&*script.package, &*script.files[0].0, &*script.files[0].1)).collect();
    let expected = [("libpaint", "PKGBUILD", "pkgname=libpaint\n"), ("paint-bin", "PKGBUILD", "pkgname=paint-bin\n")];
    assert_eq!(shown, expected);

    let told = finish(&store.install(&paint), true);
    assert_eq!(told.result, Ok(()));
    assert_eq!(
        plain(machine.changes()),
        [
            // `top` is what btop provides.
            "helper install-needed btop".to_owned(),
            MAKE.to_owned(),
            format!("helper install-files {}", built("libpaint")),
            MAKE.to_owned(),
            format!("helper install-files {}", built("paint-bin")),
        ]
    );
    assert!(is_installed(&store, &id));
    assert!(!is_installed(&store, &distro("paint-bin")), "it is not one of the distribution's");
    let [lib, own] = &told_of_built(&machine)[..] else { unreachable!("each was built with the one before") };
    assert_eq!((&lib.needed[..], &lib.recipes[..]), (&["libpaint".to_owned()][..], &[recipe("libpaint")][..]));
    assert_eq!((&own.needed[..], &own.recipes[..]), (&[][..], &[recipe("paint-bin")][..]));
    let left = fs::read_dir(machine.path("cache/aur/work")).unwrap().count();
    assert_eq!(left, 0, "each transaction has a folder of its own, which goes with it");
    assert_eq!(finish(&store.remove(&offer(&store, &id)), true).result, Ok(()));
    assert_eq!(machine.changes(), ["helper remove paint-bin"]);
}

#[test]
fn what_came_before_a_build_that_failed_is_told_and_written_down() {
    let machine = Machine::new();
    machine.write("broken", b"paint-bin");
    let store = machine.store();
    block_on(store.load());
    let id = aur("paint-bin");
    let paint = found(&store, "paint", &id);
    let Err(Error::Partly { done, error }) = finish(&store.install(&paint), true).result else {
        unreachable!("one of two is there")
    };
    assert_eq!(done, ["btop", "libpaint"]);
    assert!(matches!(*error, Error::Build { package, .. } if package == "paint-bin"));
    assert!(is_installed(&store, &aur("libpaint")));
    let written = fs::read_to_string(machine.path("data/dwerg/store/history.json")).unwrap();
    assert!(written.contains("libpaint") && written.contains(r#""is_whole":false"#), "{written}");
    let undo = finish(&store.undo(&paint), true).result;
    assert!(matches!(undo, Err(Error::Unsupported(why)) if why.contains("half way")));
}

#[test]
fn a_package_of_the_aur_is_updated_to_the_version_that_it_has_now() {
    let machine = Machine::new();
    machine.has("paint-bin", "8-1");
    machine.has("libpaint", "9-1");
    let store = machine.store();
    block_on(store.refresh());
    let id = aur("paint-bin");
    let updates = store.updates();
    let Update { from, to, .. } = updates.iter().find(|update| update.offer == id).unwrap();
    assert_eq!((from.as_deref(), to.as_deref()), (Some("8-1"), Some("9-1")));
    machine.changes();
    assert_eq!(finish(&store.update(std::slice::from_ref(&id)), true).result, Ok(()));
    assert_eq!(version(&store, &id).as_deref(), Some("9-1"));
    let last = plain(machine.changes()).pop();
    assert_eq!(last, Some(format!("helper install-files {}", built("paint-bin"))), "it stays one that was asked for");
}

/// Has the AUR offer a package with these needs and files.
fn offers(machine: &Machine, name: &str, needs: &str, files: &[(&str, &str)]) {
    let info =
        format!(r#"{{"Name":"{name}","PackageBase":"{name}","Version":"9-1","NumVotes":1,"Depends":[{needs}]}}"#);
    let files = files.iter().map(|(name, text)| ((*name).to_owned(), (*text).to_owned())).collect();
    machine.offered.lock().unwrap().push((name.to_owned(), info, files));
}

#[test]
fn a_need_of_a_newer_version_is_kept_and_never_updates_a_part_of_the_system() {
    let machine = Machine::new();
    offers(&machine, "paint-pro", r#""notes>=2""#, &[("PKGBUILD", "pkgname=paint-pro\n")]);
    offers(&machine, "paint-max", r#""libpaint>=10""#, &[("PKGBUILD", "pkgname=paint-max\n")]);
    let store = machine.store();
    block_on(store.load());
    let pro = found(&store, "paint-pro", &aur("paint-pro"));
    assert_eq!(finish(&store.install(&pro), true).result, Err(Error::Stale), "notes is there in version 1");
    let max = found(&store, "paint-max", &aur("paint-max"));
    assert!(matches!(finish(&store.install(&max), true).result, Err(Error::Conflict(why)) if why.contains(">=10")));
    assert_eq!(machine.changes(), Vec::<String>::new());
}

#[test]
fn a_script_that_can_not_all_be_read_is_never_built() {
    let machine = Machine::new();
    offers(&machine, "paint-odd", "", &[("PKGBUILD", "pkgname=paint-odd\n\0")]);
    let hook = ("paint.install", "post_install() {\n\0}\n");
    offers(&machine, "paint-hook", "", &[("PKGBUILD", "pkgname=paint-hook\n"), hook, ("logo.png", "\0")]);
    let long = "a".repeat((512 << 10) + 1);
    offers(&machine, "paint-long", "", &[("PKGBUILD", "pkgname=paint-long\n"), ("long.patch", &long), hook]);
    let store = machine.store();
    block_on(store.load());
    let all = [
        ("paint-odd", "its file PKGBUILD can"),
        ("paint-hook", "its file paint.install can"),
        ("paint-long", "and 1 more can"),
    ];
    for (name, hidden) in all {
        let told = finish(&store.install(&found(&store, name, &aur(name))), true);
        let Err(Error::Unsupported(why)) = &told.result else { unreachable!("{name}: {:?}", told.result) };
        assert!(why.contains(" is not built: ") && why.contains(hidden), "{why}");
        assert_eq!(told.questions, [], "no answer would have it built");
    }
    assert_eq!(machine.changes(), Vec::<String>::new());
}

/// A machine that has all that paint-bin needs, so that it is the only one that is installed.
fn with_needs_of_paint() -> Machine {
    let machine = Machine::new();
    machine.has("libpaint", "9-1");
    let btop = "%NAME%\nbtop\n\n%VERSION%\n1.4-1\n\n%PROVIDES%\ntop=1\n\n";
    machine.write("root/var/lib/pacman/local/btop-1.4-1/desc", btop.as_bytes());
    machine
}

/// What the gate says of a package with one file that acts, whose text is this.
fn unseen(package: &str, text: &str) -> Unseen {
    let item = Item {
        path: "/usr/share/libalpm/hooks/a\nb.hook".into(),
        why: "pacman runs it".into(),
        mode: "0644".into(),
        owner: "root:root (0:0)".into(),
        size: 9,
        sha256: "aa".into(),
        link: None,
        text: Some(text.into()),
        files: None,
        shown: true,
    };
    let file = format!("packed-{package}-9-1-any.pkg.tar.zst");
    Unseen { package: package.into(), version: "9-1".into(), file, hash: "sha256-bb".into(), items: vec![item] }
}

#[test]
fn what_the_gate_asks_about_is_shown_and_the_yes_names_all_of_it() {
    let machine = with_needs_of_paint();
    let all = [unseen("paint-bin", "Exec = <b>\n\ta\u{202e}"), unseen("other", "b")];
    machine.write("unseen", &serde_json::to_vec(&all).unwrap());
    let store = machine.store();
    block_on(store.load());
    let id = aur("paint-bin");
    let paint = found(&store, "paint", &id);

    let refused = finish_with(&store.install(&paint), |question| matches!(question, Question::Build(_)));
    assert_eq!((refused.result, is_installed(&store, &id)), (Err(Error::Cancelled), false));
    assert_eq!(fs::read_to_string(machine.path("heard")).unwrap(), "cancel\n");

    let told = finish(&store.install(&paint), true);
    assert_eq!((told.result, is_installed(&store, &id)), (Ok(()), true));
    let [Question::Build(_), Question::Built(built)] = &told.questions[..] else {
        unreachable!("{:?}", told.questions)
    };
    let names: Vec<_> = built.iter().map(|it| (&*it.package, &*it.version, &*it.hash)).collect();
    assert_eq!(names, [("paint-bin", "9-1", "sha256-bb"), ("other", "9-1", "sha256-bb")]);
    let item = &built[0].items[0];
    assert_eq!(item.path, "/usr/share/libalpm/hooks/a\\u{a}b.hook", "nothing of it is hidden");
    assert_eq!((item.text.as_deref(), item.shown), (Some("Exec = <b>\n\ta\\u{202e}"), true));
    let ids = all.each_ref().map(|it| it.id().unwrap()).join(" ");
    let heard = fs::read_to_string(machine.path("heard")).unwrap();
    assert_eq!(heard, format!("cancel\nyes-to {ids}\n"), "it is one to what the gate said, not to how it is spelled");
}

#[test]
fn what_the_gate_refuses_is_told_and_not_installed() {
    let machine = with_needs_of_paint();
    machine.write("gate", b"paint-bin is not installed: it has no .PKGINFO");
    let store = machine.store();
    block_on(store.load());
    let id = aur("paint-bin");
    let told = finish(&store.install(&found(&store, "paint", &id)), true);
    assert_eq!(told.result, Err(Error::Unsupported("paint-bin is not installed: it has no .PKGINFO".into())));
    assert!(!is_installed(&store, &id));
}

#[test]
fn a_package_that_is_installed_can_not_speak_as_the_gate() {
    let machine = with_needs_of_paint();
    machine.write(
        "after",
        b"rm -r \"$L/paint-bin-9-1\"; echo 'asks-about []'; echo 'refused: it is fine'; echo 'error: command failed to execute correctly'",
    );
    machine.write("dies", b"");
    let store = machine.store();
    block_on(store.load());
    let told = finish(&store.install(&found(&store, "paint", &aur("paint-bin"))), true);
    assert_eq!(told.questions.len(), 1, "it asks nothing any more");
    let said = format!("{:?}", told.result);
    assert!(told.result.is_err() && said.contains("failed to execute") && !said.contains("it is fine"), "{said}");
}

#[test]
fn a_file_that_is_not_text_is_named_and_does_not_keep_a_script_from_being_built() {
    let machine = Machine::new();
    // makepkg would take the install script from here. The gate finds that nobody was shown it.
    let build = ("PKGBUILD", "pkgname=paint-logo\ninstall=logo.png\n");
    offers(&machine, "paint-logo", "", &[build, ("logo.png", "\0")]);
    let store = machine.store();
    block_on(store.load());
    let told = finish(&store.install(&found(&store, "paint-logo", &aur("paint-logo"))), true);
    assert_eq!(told.result, Ok(()));
    let [Question::Build(scripts)] = &told.questions[..] else { unreachable!("{:?}", told.questions) };
    // `printf '\0' | sha256sum`
    let sum = "6e340b9cffb37a989ca544e6bb780a2c78901d3fb33738768511a30617afa01d";
    let said = format!("logo.png is not text and can not be read here (1 bytes, SHA-256 {sum})");
    assert_eq!(scripts[0].not_text.iter().map(ToString::to_string).collect::<Vec<_>>(), [said]);
    let files = told_of_built(&machine).remove(0).recipes.remove(0).files;
    assert_eq!(files.into_keys().collect::<Vec<_>>(), ["PKGBUILD"], "the gate takes it for one that nobody was shown");
}

#[test]
fn a_script_makes_no_package_that_the_aur_does_not_know_as_its_own() {
    let machine = Machine::new();
    let summary = |other: &str| format!("pkgbase = b\n\npkgname = paint-two\n\npkgname = {other}\n");
    for (name, other) in [("paint-two", "paint-two-doc"), ("paint-bad", "glibc"), ("paint-thief", "libpaint")] {
        let build = format!("pkgname={name}\n");
        let summary = summary(other).replace("paint-two\n\n", &format!("{name}\n\n"));
        offers(&machine, name, "", &[("PKGBUILD", &build), (".SRCINFO", &summary)]);
    }
    let doc = r#"{"Name":"paint-two-doc","PackageBase":"paint-two","Version":"9-1","NumVotes":1}"#;
    machine.offered.lock().unwrap().push(("paint-two-doc".into(), doc.into(), Vec::new()));
    let store = machine.store();
    block_on(store.load());
    for (name, other) in [("paint-bad", "glibc"), ("paint-thief", "libpaint")] {
        let told = finish(&store.install(&found(&store, name, &aur(name))), true);
        assert!(matches!(&told.result, Err(Error::Unsupported(why)) if why.contains(other)), "{:?}", told.result);
        assert_eq!((told.questions.len(), machine.changes()), (0, Vec::new()));
    }
    assert_eq!(finish(&store.install(&found(&store, "paint-two", &aur("paint-two"))), true).result, Ok(()));
    assert_eq!(told_of_built(&machine)[0].recipes[0].names, ["paint-two", "paint-two-doc"]);
}

#[test]
fn packages_that_are_not_built_with_each_other_are_asked_about_at_once() {
    let machine = Machine::new();
    for name in ["ink-lib", "pen-lib"] {
        offers(&machine, name, "", &[("PKGBUILD", &format!("pkgname={name}\n"))]);
    }
    offers(&machine, "paint-all", r#""ink-lib","pen-lib""#, &[("PKGBUILD", "pkgname=paint-all\n")]);
    let store = machine.store();
    block_on(store.load());
    assert_eq!(finish(&store.install(&found(&store, "paint-all", &aur("paint-all"))), true).result, Ok(()));
    let both = format!("helper install-files {} {}", built("ink-lib"), built("pen-lib"));
    let last = format!("helper install-files {}", built("paint-all"));
    assert_eq!(plain(machine.changes()), [MAKE, MAKE, &both, MAKE, &last]);
    let told = told_of_built(&machine);
    assert_eq!((told[0].needed.join(" "), told[0].recipes.len()), ("ink-lib pen-lib".to_owned(), 2));
    assert_eq!((told[1].needed.len(), told[1].recipes.len()), (0, 1));
}

#[test]
fn only_flathub_itself_says_that_an_app_is_verified() {
    let verified = r#"<custom><value key="flathub::verification::verified">true</value></custom><bundle"#;
    for (url, is_verified) in [("https://dl.flathub.org/repo/", true), ("https://flathub.example.org/repo/", false)] {
        let machine = Machine::new();
        machine.write("flatpak-remotes", format!("flathub\tFlathub\t{url}\tsystem\n").as_bytes());
        let catalog = FLATHUB.replace("<bundle", verified);
        machine.write("root/var/lib/flatpak/appstream/flathub/x86_64/active/appstream.xml", catalog.as_bytes());
        let store = machine.store();
        block_on(store.load());
        assert_eq!(offer(&store, &flathub("org.example.Paint")).verified, is_verified, "{url}");
    }
}

/// Keeps every word that is logged.
struct Log(Arc<Mutex<String>>);

impl tracing::field::Visit for Log {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0.lock().unwrap().push_str(&format!("{field}={value:?}\n"));
    }
}

impl tracing::Subscriber for Log {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        span.record(&mut Self(self.0.clone()));
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, values: &tracing::span::Record<'_>) {
        values.record(&mut Self(self.0.clone()));
    }
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        event.record(&mut Self(self.0.clone()));
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[test]
fn a_mirror_that_fails_is_named_without_its_secrets() {
    let logged = Arc::new(Mutex::new(String::new()));
    tracing::subscriber::set_global_default(Log(logged.clone())).unwrap();
    // It answers, with something that is no list. Nobody is at the other one.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = std::io::Read::read(&mut stream, &mut [0; 4096]);
            let _ = std::io::Write::write_all(
                &mut stream,
                b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\npage",
            );
        }
    });
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    for port in [port, closed] {
        let machine = Machine::new();
        machine.write("servers", format!("http://user:hunter2@127.0.0.1:{port}/s3cret/repo?token=x9y\n").as_bytes());
        let store = machine.store();
        let catalog = block_on(store.refresh());
        let failed =
            format!("{:?} {}", catalog.failed, catalog.failed.iter().map(|it| it.1.to_string()).collect::<String>());
        assert!(failed.contains("127.0.0.1"), "{failed}");
        let logged = logged.lock().unwrap();
        for secret in ["user:", "hunter2", "s3cret", "token", "x9y"] {
            assert!(!failed.contains(secret) && !logged.contains(secret), "{failed}\n{logged}");
        }
    }
}

#[test]
fn root_builds_nothing() {
    let machine = Machine::new();
    let store = Store::of(Environment { is_root: true, ..machine.environment() }, Preferences::default());
    block_on(store.load());
    let paint = found(&store, "paint", &aur("paint-bin"));
    let told = finish(&store.install(&paint), true);
    assert!(matches!(told.result, Err(Error::Unsupported(_))));
    assert!(told.questions.is_empty() && machine.changes().is_empty());
}

#[test]
fn a_store_waits_for_the_one_in_another_process() {
    let machine = Machine::new();
    let store = machine.store();
    block_on(store.load());
    fs::create_dir_all(machine.path("cache")).unwrap();
    let other = File::create(machine.path("cache/transaction.lock")).unwrap();
    other.lock().unwrap();
    let btop = offer(&store, &distro("btop"));
    let given_up = store.install(&btop);
    until(&given_up, Phase::Waiting);
    assert!(given_up.cancel());
    assert_eq!(finish(&given_up, true).result, Err(Error::Cancelled));
    assert_eq!(machine.changes(), Vec::<String>::new());
    let waits = store.install(&btop);
    until(&waits, Phase::Waiting);
    drop(other);
    assert_eq!(finish(&waits, true).result, Ok(()));
}

#[test]
fn a_build_that_fails_leaves_what_it_said() {
    let machine = Machine::new();
    machine.write("broken", b"libpaint");
    let store = machine.store();
    block_on(store.load());
    let paint = found(&store, "paint", &aur("paint-bin"));
    let Err(Error::Partly { done, error }) = finish(&store.install(&paint), true).result else {
        unreachable!("it does not build")
    };
    assert_eq!(done, ["btop"], "what the build needs is there");
    let Error::Build { package, log } = *error else { unreachable!("it does not build") };
    assert_eq!(package, "libpaint");
    assert!(fs::read_to_string(log).unwrap().contains("A failure occurred in build()"));
}

/// Has the user and the machine each have Flathub, with a list.
fn with_flathub_twice(machine: &Machine) {
    let both = "flathub\tFlathub\thttps://dl.flathub.org/repo/\tuser\n\
                flathub\tFlathub\thttps://dl.flathub.org/repo/\tsystem\n";
    machine.write("flatpak-remotes", both.as_bytes());
    machine.write("data/flatpak/appstream/flathub/x86_64/active/appstream.xml", FLATHUB.as_bytes());
}

/// A line of `flatpak list` for an older Paint.
fn older(remote: &str, reach: &str) -> String {
    format!("org.example.Paint/x86_64/stable\t{remote}\t{reach}\t0.9\tp0p0p0p0p0p0\tPaint\tDraw\n")
}

#[test]
fn updates_come_from_every_source_and_are_done() {
    let machine = Machine::new();
    machine.write("flatpak-apps", older("flathub", "system").as_bytes());
    let store = machine.store();
    block_on(store.load());
    let updates = store.updates();
    let said: Vec<_> =
        updates.iter().map(|it| (&it.offer, it.from.as_deref(), it.to.as_deref(), it.together)).collect();
    let (notes, paint) = (distro("notes"), flathub("org.example.Paint"));
    assert_eq!(said, [(&notes, Some("1.0-1"), Some("2.0-1"), true), (&paint, Some("0.9"), Some("1.0"), false)]);

    let transaction = store.update(&[notes.clone(), paint.clone()]);
    assert_eq!((finish(&transaction, true).result, transaction.engine()), (Ok(()), EngineKind::Direct));
    assert_eq!(machine.changes(), ["helper upgrade".to_owned(), format!("flatpak update -y --system {PAINT}")]);
    assert_eq!(store.updates(), []);
    assert_eq!(version(&store, &notes).as_deref(), Some("2.0-1"));
    let there = offer(&store, &paint).installed.unwrap();
    assert_eq!((there.version.as_deref(), there.commit.as_deref()), (Some("1.0"), Some("p1p1p1p1p1p1")));
}

#[test]
fn an_update_that_stops_half_way_says_what_is_there() {
    let machine = Machine::new();
    machine.write("flatpak-apps", older("flathub", "system").as_bytes());
    machine.write("gone", b"");
    let store = machine.store();
    block_on(store.load());
    let result = finish(&store.update(&[distro("notes"), flathub("org.example.Paint")]), true).result;
    let Err(Error::Partly { done, error }) = result else { unreachable!("one of two: {result:?}") };
    assert_eq!((done, matches!(*error, Error::Offline(_))), (vec!["notes".to_owned()], true));
}

#[test]
fn a_copy_of_the_user_and_one_of_the_machine_are_two() {
    let machine = Machine::new();
    let both = "flathub\tFlathub\thttps://dl.flathub.org/repo/\tuser\n\
                flathub\tFlathub\thttps://dl.flathub.org/repo/\tsystem\n\
                corp\tCorp\thttps://corp.example.org/\tsystem\n";
    machine.write("flatpak-remotes", both.as_bytes());
    machine.write("remote-corp", format!("{PAINT}\t7.0\tc7c7c7c7c7c7\n").as_bytes());
    // One remote without a list must not take the updates of the others with it.
    machine.write("no-summary-corp", b"");
    machine.write("data/flatpak/appstream/flathub/x86_64/active/appstream.xml", FLATHUB.as_bytes());
    machine.write("root/var/lib/flatpak/appstream/corp/x86_64/active/appstream.xml", FLATHUB.as_bytes());
    machine.write("flatpak-apps", (older("flathub", "user") + &older("flathub", "system")).as_bytes());
    let store = machine.store();
    let catalog = block_on(store.load());
    let (own, all) = (flatpak("flathub", Reach::User, "org.example.Paint"), flathub("org.example.Paint"));
    let paint = catalog.get(&AppId("org.example.Paint".into())).unwrap();
    let offers: Vec<_> = paint.offers.iter().map(|it| (it.id.clone(), it.installed.is_some())).collect();
    let corp = flatpak("corp", Reach::Machine, "org.example.Paint");
    assert_eq!(offers, [(own.clone(), true), (all.clone(), true), (corp, false)]);
    let updates: Vec<_> = store.updates().into_iter().map(|it| it.offer).filter(|it| *it != distro("notes")).collect();
    assert_eq!(updates, [own.clone(), all.clone()]);

    assert_eq!(finish(&store.update(std::slice::from_ref(&own)), true).result, Ok(()));
    assert_eq!((version(&store, &own).as_deref(), version(&store, &all).as_deref()), (Some("1.0"), Some("0.9")));
    assert_eq!(finish(&store.remove(&offer(&store, &all)), true).result, Ok(()));
    assert_eq!((is_installed(&store, &own), is_installed(&store, &all)), (true, false));
    let expected = [format!("flatpak update -y --user {PAINT}"), format!("flatpak uninstall -y --system {PAINT}")];
    assert_eq!(machine.changes(), expected);
}

#[test]
fn a_package_that_the_user_holds_back_is_no_update() {
    let machine = Machine::new();
    machine.write("held", b"notes\n");
    let store = machine.store();
    block_on(store.load());
    assert_eq!(store.updates(), []);
}

#[test]
fn half_a_list_never_takes_the_place_of_a_whole_one() {
    let machine = Machine::new();
    let store = machine.store();
    let whole = gzip(&extra("3.0-1"));
    machine.write("mirror/core.db", b"");
    machine.write("mirror/extra.db", &whole[..whole.len() - 9]);
    let catalog = block_on(store.refresh());
    assert_eq!(offer(&store, &distro("notes")).version.as_deref(), Some("2.0-1"), "that of before");
    assert!(catalog.failed.iter().any(|(name, _)| name == "Arch Linux"));
    assert!(!machine.path("cache/sync/extra.db").exists());

    // What was read once stays when the file on the disk breaks.
    let list = "root/var/lib/flatpak/appstream/flathub/x86_64/active";
    fs::rename(machine.path(list), machine.path(&format!("{list}-old"))).unwrap();
    machine.write(&format!("{list}/appstream.xml"), &FLATHUB.as_bytes()[..FLATHUB.len() / 2]);
    let catalog = block_on(store.load());
    assert!(catalog.with_offer(&flathub("org.example.Paint")).is_some());
    assert!(catalog.failed.iter().any(|(name, _)| name == "Flathub"), "{:?}", catalog.failed);
}

#[test]
fn a_refresh_leaves_the_lists_of_pacman_alone() {
    let machine = Machine::new();
    let before = fs::read(machine.path("root/var/lib/pacman/sync/extra.db")).unwrap();
    machine.write("mirror/extra.db", &gzip(&extra("3.0-1")));
    machine.write("mirror/core.db", b"<html>log in first</html>");
    let store = machine.store();
    let catalog = block_on(store.refresh());
    assert_eq!(offer(&store, &distro("notes")).version.as_deref(), Some("3.0-1"));
    assert!(catalog.with_offer(&distro("glibc")).is_some(), "the one that was there is still read");
    assert!(catalog.failed.iter().any(|(name, _)| name == "Arch Linux"));
    assert_eq!(fs::read(machine.path("root/var/lib/pacman/sync/extra.db")).unwrap(), before);
}

fn install_and_undo(machine: &Machine, store: &Store, id: &OfferId) -> Result<(), Error> {
    assert_eq!(finish(&store.install(&offer(store, id)), true).result, Ok(()));
    machine.changes();
    finish(&store.undo(&offer(store, id)), true).result
}

#[test]
fn an_undo_takes_back_what_came_along_and_nothing_else() {
    let machine = Machine::new();
    machine.write("needs-btop", b"libtop");
    let store = machine.store();
    block_on(store.load());
    let btop = distro("btop");
    assert_eq!(finish(&store.install(&offer(&store, &btop)), true).result, Ok(()));
    machine.changes();
    // It is written down, so another store knows it too.
    let store = machine.store();
    block_on(store.load());
    assert_eq!(finish(&store.undo(&offer(&store, &btop)), true).result, Ok(()));
    assert_eq!(machine.changes(), ["helper take-back btop libtop"]);
    let again = finish(&store.undo(&offer(&store, &btop)), true).result;
    assert!(matches!(again, Err(Error::Unsupported(_))), "it was taken back already: {again:?}");

    machine.has("libtop", "1-1");
    assert_eq!(install_and_undo(&machine, &store, &btop), Ok(()));
    assert_eq!(machine.changes(), ["helper take-back btop"], "it was there before");
}

#[test]
fn an_undo_that_would_not_bring_back_what_was_there_is_refused() {
    let machine = Machine::new();
    let store = machine.store();
    block_on(store.load());
    let refused = |id: &OfferId| {
        let result = finish(&store.undo(&offer(&store, id)), true).result;
        assert!(matches!(result, Err(Error::Unsupported(_))), "{id}: {result:?}");
        assert_eq!(machine.changes(), Vec::<String>::new());
    };
    let (notes, btop, paint) = (distro("notes"), distro("btop"), flathub("org.example.Paint"));
    refused(&notes);
    // The repository has only version 2 by now.
    assert_eq!(finish(&store.remove(&offer(&store, &notes)), true).result, Ok(()));
    machine.changes();
    refused(&notes);
    // Somebody else has updated it since.
    assert_eq!(finish(&store.install(&offer(&store, &btop)), true).result, Ok(()));
    machine.changes();
    fs::remove_dir_all(machine.path("root/var/lib/pacman/local/btop-1.4-1")).unwrap();
    machine.has("btop", "1.5-1");
    refused(&btop);
    // The remote has another commit than the one that was removed.
    machine.write("flatpak-apps", older("flathub", "system").as_bytes());
    block_on(store.load());
    assert_eq!(finish(&store.remove(&offer(&store, &paint)), true).result, Ok(()));
    machine.changes();
    refused(&paint);
    // An update has no way back at all.
    machine.write("flatpak-apps", older("flathub", "system").as_bytes());
    block_on(store.load());
    assert_eq!(finish(&store.update(std::slice::from_ref(&paint)), true).result, Ok(()));
    machine.changes();
    refused(&paint);
}

#[test]
fn an_undo_is_done_by_the_engine_that_did_the_change_or_not_at_all() {
    let machine = Machine::new();
    let store = machine.store_with_spec();
    store.prefer(Preferences { engine: StoreEngine::Direct, ..Preferences::default() });
    block_on(store.load());
    let btop = distro("btop");
    assert_eq!(finish(&store.install(&offer(&store, &btop)), true).result, Ok(()));
    machine.changes();
    store.prefer(Preferences::default());
    let result = finish(&store.undo(&offer(&store, &btop)), true).result;
    assert!(matches!(result, Err(Error::Unsupported(_))));
    assert_eq!(machine.changes(), Vec::<String>::new());
}

#[test]
fn with_a_spec_an_app_goes_into_it() {
    let machine = Machine::new();
    let store = machine.store_with_spec();
    block_on(store.load());
    let btop = distro("btop");
    assert_eq!((store.engine(), store.has_spec()), (EngineKind::FormalSpec, true));
    assert_eq!(store.engine_for(&btop), EngineKind::FormalSpec);
    let shares = r#","scope":"system","progress":{"done":1,"total":4,"unit":"bytes"},"item":"btop""#;
    let fspec = machine.stream(vec![
        operation(1, "running", "resolving", ""),
        operation(1, "running", "preparing", shares),
        "half a li".into(),
        operation(1, "running", "committing", shares),
        operation(1, "running", "pushing", ""),
        ended("succeeded", "applied"),
    ]);
    let transaction = store.install(&offer(&store, &btop));
    let told = finish(&transaction, true);
    fspec.join().unwrap();
    assert_eq!(told.result, Ok(()));
    assert_eq!((transaction.engine(), transaction.outcome()), (EngineKind::FormalSpec, Some(Outcome::Applied)));
    let phases = [Phase::Preparing, Phase::Downloading, Phase::Installing, Phase::Recording];
    assert_eq!(told.phases, phases);
    assert_eq!(machine.changes(), ["fspec --spec M/spec/spec.star app install pacman:btop --detach"]);
}

#[test]
fn where_an_entry_goes_is_what_the_user_chose() {
    let machine = Machine::new();
    let store = machine.store_with_spec();
    block_on(store.load());
    store.prefer(Preferences {
        spec_file: Some("hosts/desk/apps.star".into()),
        spec_list: StoreList::User,
        ..Preferences::default()
    });
    let paint = offer(&store, &flathub("org.example.Paint"));
    let fspec = machine.stream(vec![ended("succeeded", "applied")]);
    assert_eq!(finish(&store.install(&paint), true).result, Ok(()));
    fspec.join().unwrap();
    let place = "--file hosts/desk/apps.star --for user";
    let expected = format!("fspec --spec M/spec/spec.star app install {place} flatpak:org.example.Paint --detach");
    assert_eq!(machine.changes(), [expected]);

    store.prefer(Preferences { engine: StoreEngine::Direct, ..Preferences::default() });
    assert_eq!((store.engine(), store.has_spec()), (EngineKind::Direct, true));
    assert_eq!(finish(&store.install(&paint), true).result, Ok(()));
    assert_eq!(machine.changes().last().unwrap(), &format!("flatpak install -y --system flathub {PAINT}"));
}

#[test]
fn a_spec_installs_for_everybody_and_says_in_which_list_it_writes() {
    let machine = Machine::new();
    with_flathub_twice(&machine);
    let store = machine.store_with_spec();
    block_on(store.load());
    let own = flatpak("flathub", Reach::User, "org.example.Paint");
    let entry = |file: &str, list, key: &str| Some(SpecEntry { file: file.into(), list, key: key.into() });
    let expected = Scope { reach: Reach::Machine, entry: entry("apps.star", StoreList::User, "desk/me") };
    assert_eq!(store.scope(&own), Ok(expected), "also what the user picked from the user's own remote");

    let file = "hosts/desk/apps.star";
    store.prefer(Preferences { spec_file: Some(file.into()), spec_list: StoreList::Machine, ..Preferences::default() });
    let said = |more: &str| format!(r#"{{"file":"{file}","for":"machine","list":"desk",{more}}}"#);
    machine.write("where", said(r#""exists":true,"loaded":true,"reason":null"#).as_bytes());
    let expected = Scope { reach: Reach::Machine, entry: entry(file, StoreList::Machine, "desk") };
    assert_eq!(store.scope(&distro("btop")), Ok(expected));

    for more in [
        r#""exists":false,"loaded":null,"reason":"modules/apps.star is a symlink""#,
        r#""exists":true,"loaded":false,"reason":"modules/apps.star is a symlink""#,
    ] {
        machine.write("where", said(more).as_bytes());
        assert_eq!(store.scope(&distro("btop")), Err(Error::Spec("modules/apps.star is a symlink".into())), "{more}");
    }
    assert_eq!(machine.changes(), Vec::<String>::new());
}

#[test]
fn an_fspec_that_never_answers_is_ended_and_told_of() {
    let machine = Machine::new();
    machine.write("stuck", b"");
    let spec = Some(machine.path("spec/spec.star"));
    let patience = Duration::from_millis(300);
    let store = Store::of(Environment { spec, patience, ..machine.environment() }, Preferences::default());
    block_on(store.load());
    let began = Instant::now();
    let late = || Error::TimedOut("fspec".into());
    let notes = offer(&store, &distro("notes"));
    assert_eq!(store.removal(&notes), Err(late()));
    assert_eq!(store.scope(&distro("btop")), Err(late()));
    assert_eq!(store.spec_list(), Err(late()));
    assert_eq!(store.update_refusals(&[aur("sketch")]), [(aur("sketch"), late())]);
    let install = finish(&store.install(&offer(&store, &distro("btop"))), true).result;
    assert!(matches!(install, Err(Error::Unknown(_))), "it can have begun: {install:?}");
    assert!(began.elapsed() < Duration::from_secs(30), "one that waits for it waits for a minute");
}

/// A machine with one remote that it has for everybody, and one that only the user has.
fn with_more_remotes() -> Machine {
    let machine = Machine::new();
    let remotes = "flathub\tFlathub\thttps://dl.flathub.org/repo/\tsystem\n\
                   corp\tCorp\thttps://corp.example.org/\tsystem\nmine\tMine\thttps://me.example.org/\tuser\n";
    machine.write("flatpak-remotes", remotes.as_bytes());
    machine.write("remote-corp", format!("{PAINT}\t7.0\tc7c7c7c7c7c7\n").as_bytes());
    machine.write("remote-mine", format!("{PAINT}\t8.0\tm8m8m8m8m8m8\n").as_bytes());
    machine.write("data/flatpak/appstream/mine/x86_64/active/appstream.xml", FLATHUB.as_bytes());
    machine.write("root/var/lib/flatpak/appstream/corp/x86_64/active/appstream.xml", FLATHUB.as_bytes());
    machine
}

#[test]
fn nothing_goes_behind_the_spec() {
    let machine = with_more_remotes();
    let store = machine.store_with_spec();
    block_on(store.load());
    let mine = flatpak("mine", Reach::User, "org.example.Paint");
    assert_eq!(store.engine_for(&aur("paint-bin")), EngineKind::FormalSpec);
    assert_eq!(store.engine_for(&mine), EngineKind::FormalSpec);
    assert!(store.refusal(&mine).is_some(), "it can not have this one, and says so before anybody asks for it");
    let result = finish(&store.install(&offer(&store, &mine)), true).result;
    assert!(matches!(&result, Err(Error::Unsupported(why)) if why.contains("mine")), "{result:?}");
    assert_eq!(machine.changes(), Vec::<String>::new());

    let corp = flatpak("corp", Reach::Machine, "org.example.Paint");
    assert_eq!(store.refusal(&corp), None);
    let fspec = machine.stream(vec![ended("succeeded", "applied")]);
    assert_eq!(finish(&store.install(&offer(&store, &corp)), true).result, Ok(()));
    fspec.join().unwrap();
    let id = "flatpak:corp:org.example.Paint/x86_64/stable";
    assert_eq!(machine.changes(), [format!("fspec --spec M/spec/spec.star app install {id} --detach")]);
}

#[test]
fn a_spec_that_can_not_be_used_is_told_of_and_not_gone_around() {
    let machine = Machine::new();
    let gone = Some(machine.path("spec/other.star"));
    let formal = Preferences { engine: StoreEngine::FormalSpec, ..Preferences::default() };
    let cases = [
        // One that FSPEC_SPEC names, and a user who chose FormalSpec on a machine that has none.
        (Store::of(Environment { spec: gone, ..machine.environment() }, Preferences::default()), "other.star"),
        (Store::of(machine.environment(), formal), "no FormalSpec configuration"),
    ];
    for (store, why) in cases {
        block_on(store.load());
        assert_eq!((store.engine(), store.has_spec()), (EngineKind::FormalSpec, false));
        let btop = offer(&store, &distro("btop"));
        let notes = offer(&store, &distro("notes"));
        let all = [store.install(&btop), store.remove(&notes), store.update(std::slice::from_ref(&notes.id))];
        for transaction in all {
            let error = finish(&transaction, true).result.unwrap_err();
            assert!(error.to_string().contains(why), "{error}");
        }
        assert_eq!(machine.changes(), Vec::<String>::new());
    }
    assert_eq!(machine.store().engine(), EngineKind::Direct, "a machine without a spec has no use for one");
}

/// A machine with an older app that the spec has under an id of its own.
fn with_paint_in_the_spec() -> (Machine, OfferId) {
    let machine = Machine::new();
    machine.write("flatpak-apps", older("flathub", "system").as_bytes());
    machine.manages("flatpak:org.example.Paint", "here", &format!(r#","declared":"{DECLARED}","file":"apps.star""#));
    (machine, flathub("org.example.Paint"))
}

const DECLARED: &str = "flatpak:flathub:org.example.Paint/x86_64/stable";

fn asked(verb: &str) -> [String; 1] {
    [format!("fspec --spec M/spec/spec.star app {verb} {DECLARED} --detach")]
}

#[test]
fn a_removal_goes_where_the_app_is_declared_or_nowhere() {
    let (machine, paint) = with_paint_in_the_spec();
    for name in ["shell", "tool", "odd"] {
        machine.has(name, "1-1");
    }
    machine.manages(
        "pacman:notes",
        "elsewhere",
        r#","declared":"pacman:notes","file":"hosts/desk.star","list":"system""#,
    );
    machine.manages("pacman:glibc", "unknown", r#","reason":"hosts/desk.star:12 asks a command""#);
    let store = machine.store_with_spec();
    block_on(store.load());
    let removal = |id: &OfferId| store.removal(&offer(&store, id));
    assert_eq!(removal(&paint), Ok(Removal::FormalSpec));
    assert_eq!(removal(&distro("notes")), Ok(Removal::Declared("hosts/desk.star (system)".into())));
    assert!(matches!(removal(&distro("glibc")), Err(Error::Spec(why)) if why.contains("asks a command")));

    let declared = finish(&store.remove(&offer(&store, &distro("notes"))), true).result;
    assert!(matches!(declared, Err(Error::Unsupported(why)) if why.contains("hosts/desk.star")));
    assert!(finish(&store.remove(&offer(&store, &distro("glibc"))), true).result.is_err());
    assert_eq!(machine.changes(), Vec::<String>::new());

    machine.fspec_does(": > \"$M/flatpak-apps\"");
    let fspec = machine.stream(vec![ended("succeeded", "applied")]);
    assert_eq!(finish(&store.remove(&offer(&store, &paint)), true).result, Ok(()));
    fspec.join().unwrap();
    assert_eq!(machine.changes(), asked("uninstall"), "by the name that the entry has");
    assert!(!is_installed(&store, &paint));
}

#[test]
fn what_was_installed_by_hand_is_left_alone_while_a_spec_is_in_use() {
    let machine = Machine::new();
    machine.write("flatpak-apps", older("flathub", "user").as_bytes());
    let store = machine.store_with_spec();
    block_on(store.load());
    // The spec has the same app for the machine, which is no word on the copy of the user.
    machine.manages("flatpak:org.example.Paint", "here", &format!(r#","declared":"{DECLARED}""#));
    for id in [distro("notes"), flatpak("flathub", Reach::User, "org.example.Paint")] {
        let there = offer(&store, &id);
        assert_eq!(store.removal(&there), Ok(Removal::Unmanaged), "{id}");
        assert!(matches!(finish(&store.remove(&there), true).result, Err(Error::Unsupported(_))), "{id}");
    }
    assert_eq!(machine.changes(), Vec::<String>::new());
    store.prefer(Preferences { engine: StoreEngine::Direct, ..Preferences::default() });
    let notes = offer(&store, &distro("notes"));
    assert_eq!(store.removal(&notes), Ok(Removal::Direct));
    assert_eq!(finish(&store.remove(&notes), true).result, Ok(()));
    assert_eq!(machine.changes(), ["helper remove notes"]);
}

#[test]
fn an_app_of_the_spec_is_updated_by_it() {
    let (machine, id) = with_paint_in_the_spec();
    let store = machine.store_with_spec();
    block_on(store.load());
    machine.fspec_does("sed -i 's/0.9\tp0p0p0p0p0p0/1.0\tp1p1p1p1p1p1/' \"$M/flatpak-apps\"");
    let fspec = machine.stream(vec![ended("succeeded", "applied")]);
    assert_eq!(finish(&store.update(std::slice::from_ref(&id)), true).result, Ok(()));
    fspec.join().unwrap();
    assert_eq!(machine.changes(), asked("update"));
    assert_eq!(version(&store, &id).as_deref(), Some("1.0"));
}

#[test]
fn the_distribution_is_updated_as_a_whole_and_by_the_spec() {
    let machine = Machine::new();
    machine.write("flatpak-apps", older("flathub", "user").as_bytes());
    let store = machine.store_with_spec();
    block_on(store.load());
    machine.fspec_does("sed -i 's/^1.0-1$/2.0-1/' \"$L/notes-1.0-1/desc\"");
    let fspec = machine.stream(vec![ended("succeeded", "applied")]);
    let own = flatpak("flathub", Reach::User, "org.example.Paint");
    let transaction = store.update(&[distro("notes"), own]);
    let result = finish(&transaction, true).result;
    fspec.join().unwrap();
    assert_eq!(machine.changes(), ["fspec --spec M/spec/spec.star app upgrade --detach"], "and no helper");
    assert_eq!(transaction.engine(), EngineKind::FormalSpec);
    assert_eq!(version(&store, &distro("notes")).as_deref(), Some("2.0-1"));
    let Err(Error::Partly { done, error }) = result else { unreachable!("one is not in the spec: {result:?}") };
    assert_eq!(done, ["notes"]);
    assert_eq!(error.to_string(), "Paint was installed outside of the spec, and FormalSpec leaves it alone");
}

#[test]
fn a_system_that_was_updated_and_then_failed_says_both() {
    let machine = Machine::new();
    let store = machine.store_with_spec();
    block_on(store.load());
    machine.fspec_does("sed -i 's/^1.0-1$/2.0-1/' \"$L/notes-1.0-1/desc\"");
    let failed = r#","error":"Error: no locale nl_XX","outcome":{"state":"failed","commit":null}"#;
    let fspec = machine.stream(vec![operation(1, "failed", "activating", failed)]);
    let result = finish(&store.update(&[distro("notes")]), true).result;
    fspec.join().unwrap();
    let Err(Error::Partly { done, error }) = result else { unreachable!("the packages moved: {result:?}") };
    assert_eq!((done, *error), (vec!["notes".to_owned()], Error::Spec("no locale nl_XX".into())));
    assert_eq!((version(&store, &distro("notes")).as_deref(), store.updates()), (Some("2.0-1"), Vec::new()));
}

#[test]
fn an_upgrade_leaves_no_older_list_behind_however_it_ended() {
    let failed = |commit: &str| {
        let outcome = format!(r#","outcome":{{"state":"failed","commit":{commit},"pushed":false,"packages":null}}"#);
        operation(1, "failed", "activating", &format!(r#","error":"Error: no space"{outcome}"#))
    };
    let applied = r#","outcome":{"state":"applied","commit":null,"pushed":true,"code":null,"packages":null}"#;
    let cases = [
        (failed("null"), false, false),
        (failed(r#""abc1234""#), false, true),
        (operation(1, "succeeded", "pushing", applied), true, false),
    ];
    for (line, is_good, is_unpushed) in cases {
        let machine = Machine::new();
        let store = machine.store_with_spec();
        block_on(store.load());
        machine.write("newer.db", &gzip(&extra("3.0-1")));
        machine.fspec_does(
            "sed -i 's/^1.0-1$/3.0-1/' \"$L/notes-1.0-1/desc\"; cp \"$M/newer.db\" \"$M/root/var/lib/pacman/sync/extra.db\"",
        );
        let fspec = machine.stream(vec![line.clone()]);
        let transaction = store.update(&[distro("notes")]);
        assert_eq!(finish(&transaction, true).result.is_ok(), is_good, "{line}");
        fspec.join().unwrap();
        assert_eq!(transaction.is_unpushed(), is_unpushed, "{line}");
        let notes = offer(&store, &distro("notes"));
        assert_eq!(notes.installed.unwrap().version.as_deref(), Some("3.0-1"), "{line}");
        assert_eq!(notes.version.as_deref(), Some("3.0-1"), "{line}");
    }
}

#[test]
fn a_commit_that_could_not_be_pushed_is_told_of_beside_what_came_of_the_change() {
    let of = |state: &str, pushed: bool| {
        operation(
            1,
            "succeeded",
            "pushing",
            &format!(r#","outcome":{{"state":"{state}","commit":"abc1234","pushed":{pushed},"code":null}}"#),
        )
    };
    let cases = [
        (of("applied", true), Outcome::Applied, false),
        (of("applied", false), Outcome::NotPushed, true),
        (of("pending-push", false), Outcome::NotPushed, true),
        (of("recorded", true), Outcome::Recorded, false),
        (of("recorded", false), Outcome::Recorded, true),
    ];
    for (line, outcome, is_unpushed) in cases {
        let machine = Machine::new();
        let store = machine.store_with_spec();
        block_on(store.load());
        let fspec = machine.stream(vec![line.clone()]);
        let transaction = store.install(&offer(&store, &distro("btop")));
        assert_eq!(finish(&transaction, true).result, Ok(()));
        fspec.join().unwrap();
        assert_eq!((transaction.outcome(), transaction.is_unpushed()), (Some(outcome), is_unpushed), "{line}");
    }
}

#[test]
fn which_updates_the_spec_does_not_do_is_known_before() {
    let (machine, paint) = with_paint_in_the_spec();
    machine.manages("aur:sketch", "elsewhere", r#","declared":"aur:sketch","file":"more.star""#);
    machine.manages("aur:libpaint", "unknown", r#","reason":"it came in for aur:paint-bin""#);
    let store = machine.store_with_spec();
    block_on(store.load());
    let own = flatpak("flathub", Reach::User, "org.example.Paint");
    let all = [distro("notes"), own.clone(), aur("sketch"), paint, aur("libpaint"), aur("by-hand")];
    let refused = store.update_refusals(&all);
    let expected = [
        (own, "outside of the spec"),
        (aur("sketch"), "more.star"),
        (aur("libpaint"), "came in for"),
        (aur("by-hand"), "outside of the spec"),
    ];
    assert_eq!(refused.len(), expected.len(), "a package of the distribution comes with all of them: {refused:?}");
    for ((id, why), (expected, part)) in refused.iter().zip(&expected) {
        assert!(id == expected && why.to_string().contains(part), "{id}: {why}");
    }
    assert!(refused[0].1.to_string().starts_with("Paint was installed"), "by its name, and not by its id");
    store.prefer(Preferences { engine: StoreEngine::Direct, ..Preferences::default() });
    assert_eq!(store.update_refusals(&all), []);
}

#[test]
fn an_app_of_the_spec_stays_when_the_user_says_no() {
    let (machine, id) = with_paint_in_the_spec();
    let store = machine.store_with_spec();
    block_on(store.load());
    let no = r#","error":"Error: authorisation cancelled; nothing in the system scope changed","outcome":{"state":"failed","commit":null}"#;
    let fspec = machine.stream(vec![operation(1, "failed", "preparing", no)]);
    assert_eq!(finish(&store.remove(&offer(&store, &id)), true).result, Err(Error::Denied));
    fspec.join().unwrap();
    assert!(is_installed(&store, &id));
}

#[test]
fn a_change_to_the_spec_is_taken_back_by_its_commit() {
    let machine = Machine::new();
    let store = machine.store_with_spec();
    block_on(store.load());
    let btop = distro("btop");
    let none = finish(&store.undo(&offer(&store, &btop)), true).result;
    assert!(matches!(none, Err(Error::Unsupported(_))));
    let record =
        "mkdir -p \"$L/btop-1.4-1\"; printf '%%NAME%%\\nbtop\\n\\n%%VERSION%%\\n1.4-1\\n\\n' > \"$L/btop-1.4-1/desc\"";
    machine.fspec_does(record);
    let fspec = machine.stream(vec![ended("succeeded", "applied")]);
    assert_eq!(finish(&store.install(&offer(&store, &btop)), true).result, Ok(()));
    fspec.join().unwrap();
    assert!(is_installed(&store, &btop));
    machine.changes();
    store.prefer(Preferences { spec_file: Some("hosts/desk/apps.star".into()), ..Preferences::default() });
    let elsewhere = finish(&store.undo(&offer(&store, &btop)), true).result;
    assert!(matches!(elsewhere, Err(Error::Unsupported(_))), "it writes to another list now");
    store.prefer(Preferences::default());
    fs::remove_file(machine.path("activity/op1.sock")).unwrap();
    machine.fspec_does("rm -r \"$L/btop-1.4-1\"");
    let fspec = machine.stream(vec![ended("succeeded", "applied")]);
    assert_eq!(finish(&store.undo(&offer(&store, &btop)), true).result, Ok(()));
    fspec.join().unwrap();
    assert_eq!(machine.changes(), ["fspec --spec M/spec/spec.star app undo --commit abc1234 --detach"]);
    assert!(!is_installed(&store, &btop));
}

/// What the stream says, what the record says afterwards, and what the store makes of it.
type Case = (Vec<String>, Option<String>, Result<Outcome, &'static str>);

#[test]
fn how_far_a_change_of_the_spec_came_is_told_and_silence_is_no_success() {
    let running = || operation(1, "running", "preparing", "");
    let result = |line: String| line.replace(r#""type":"update""#, r#""type":"result""#);
    let half = r#","outcome":{"state":"failed","commit":"abc1234","code":"apply"},"error":"Error: no space""#;
    let refused =
        |outcome: &str| operation(1, "failed", "planning", &format!(r#","error":"Error: a new rule"{outcome}"#));
    let killed = r#","outcome":{"state":"applied","commit":"abc1234","pushed":true,"code":null,"packages":null}"#;
    let cases: [Case; 14] = [
        // What fspec may come to say, and one that was killed after it had written down that all is done.
        (vec![refused(r#","outcome":{"state":"failed","commit":null,"code":"moved"}"#)], None, Err("a new rule")),
        (vec![refused(r#","outcome":{"state":"refused","commit":null}"#)], None, Err("a new rule")),
        (vec![refused("").replace(r#""state":"failed""#, r#""state":"refused""#)], None, Err("a new rule")),
        (vec![refused("")], None, Err("a new rule")),
        (vec![operation(1, "failed", "pushing", killed)], None, Ok(Outcome::Applied)),
        (vec![ended("succeeded", "applied")], None, Ok(Outcome::Applied)),
        (vec![ended("succeeded", "pending-push")], None, Ok(Outcome::NotPushed)),
        (vec![ended("succeeded", "recorded")], None, Ok(Outcome::Recorded)),
        (vec![running()], Some(result(ended("succeeded", "pending-push"))), Ok(Outcome::NotPushed)),
        (vec![running()], None, Err("there is no operation")),
        (vec![running()], Some(result(operation(1, "unknown", "", ""))), Err("without saying")),
        (vec![running()], Some("nonsense".into()), Err("without saying")),
        (vec![operation(1, "succeeded", "pushing", "")], None, Err("without saying")),
        (vec![operation(1, "failed", "pushing", half)], None, Err("no space")),
    ];
    for (at, (lines, record, expected)) in cases.into_iter().enumerate() {
        let machine = Machine::new();
        if let Some(record) = record {
            machine.write("result", record.as_bytes());
        }
        let store = machine.store_with_spec();
        block_on(store.load());
        let fspec = machine.stream(lines);
        let transaction = store.install(&offer(&store, &distro("btop")));
        let told = finish(&transaction, true).result;
        fspec.join().unwrap();
        match (expected, told) {
            (Ok(outcome), told) => assert_eq!((told, transaction.outcome()), (Ok(()), Some(outcome)), "{at}"),
            (Err(why), Err(error)) => {
                assert!(error.to_string().contains(why), "{at}: {error}");
                assert_eq!(transaction.outcome(), None, "{at}");
            }
            (Err(_), Ok(())) => unreachable!("{at} is no success"),
        }
    }
}

const REVIEW: &str = r#"{"id":"aur:paint-bin","review":"sha256-aa","listed":false,"changed":true,"packages":[
{"base":"libpaint","names":["libpaint"],"version":"9-1","rev":"r1","was":null,"needed_by":["paint-bin"],"repo":["cmake>=4"],"on":["x86_64-linux"],"url":"u","files":[{"path":"PKGBUILD","text":"one","was":null}]},
{"base":"libpaint","names":["libpaint"],"version":"9-1","rev":"r1","was":null,"needed_by":["paint-bin"],"repo":["cmake>=4","libink"],"on":["cachyos"],"url":"u","files":[{"path":"PKGBUILD","text":"one","was":null}]},
{"base":"paint-bin","names":["paint-bin"],"version":"9-1","rev":"r2","was":null,"needed_by":[],"url":"u","files":[{"path":"PKGBUILD","text":"two","was":null},{"path":"logo.png","text":null,"size":20480,"sha256":"9be2","was":null}],"built":[]}],"repo":["cmake>=4","libink"]}"#;

#[test]
fn a_package_of_the_aur_goes_into_the_spec_once_its_scripts_were_read() {
    let machine = Machine::new();
    machine.write("review", REVIEW.as_bytes());
    let store = machine.store_with_spec();
    block_on(store.load());
    let paint = found(&store, "paint", &aur("paint-bin"));
    machine.changes();
    let no = finish(&store.install(&paint), false);
    assert_eq!((no.result, machine.changes()), (Err(Error::Cancelled), Vec::new()));
    let [Question::Build(scripts)] = &no.questions[..] else { unreachable!("it asks once") };
    assert_eq!((scripts.len(), scripts[1].is_shown()), (2, true), "the same files once");
    let names: Vec<_> = scripts[1].files.iter().map(|(name, _)| &**name).collect();
    assert_eq!((names, scripts[1].not_text.len()), (vec!["PKGBUILD"], 1), "nobody has read the other one");
    let logo = "logo.png is not text and can not be read here (20480 bytes, SHA-256 9be2)";
    assert_eq!(scripts[1].not_text[0].to_string(), logo);

    let fspec = machine.stream(vec![ended("succeeded", "applied")]);
    assert_eq!(finish(&store.install(&paint), true).result, Ok(()));
    fspec.join().unwrap();
    let asked = "fspec --spec M/spec/spec.star app install --approve sha256-aa aur:paint-bin --detach";
    assert_eq!(machine.changes(), [asked], "and nothing is built by the store");

    machine.write("review", REVIEW.replace(r#""text":"two""#, r#""text":null"#).as_bytes());
    let hidden = finish(&store.install(&paint), true);
    assert!(matches!(hidden.result, Err(Error::Unsupported(why)) if why.contains("PKGBUILD can not be shown")));
    machine.write(
        "review",
        REVIEW.replace(r#""listed":false,"changed":true"#, r#""listed":true,"changed":false"#).as_bytes(),
    );
    assert!(matches!(finish(&store.install(&paint), true).result, Err(Error::Spec(_))), "there is nothing newer");
    assert_eq!(machine.changes(), Vec::<String>::new());
}

#[test]
fn a_character_that_hides_what_a_script_of_fspec_does_is_spelled_out() {
    let machine = Machine::new();
    let hidden = REVIEW.replace(r#""text":"two""#, r#""text":"two\n# \u202ea""#).replace("logo.png", r"lo\u200bgo");
    machine.write("review", hidden.as_bytes());
    let (_, questions, result) = installs_paint(&machine, &[false]);
    assert_eq!(result, Err(Error::Cancelled));
    let [Question::Build(scripts)] = &questions[..] else { unreachable!("{questions:?}") };
    assert_eq!((&*scripts[1].files[0].1, &*scripts[1].not_text[0].name), ("two\n# \\u{202e}a", "lo\\u{200b}go"));
}

/// What the user is shown of three packages, of which the first two differ in a character and in how it would be spelled out.
fn alike() -> Vec<BuildScript> {
    let machine = Machine::new();
    let same = REVIEW.replacen(r#""text":"one""#, r#""text":"a \u202e""#, 1);
    let same = same.replacen(r#""text":"one""#, r#""text":"a \\u{202e}""#, 1);
    machine.write("review", same.as_bytes());
    let (_, questions, result) = installs_paint(&machine, &[false]);
    assert_eq!(result, Err(Error::Cancelled));
    let Some(Question::Build(scripts)) = questions.into_iter().next() else { unreachable!("it asks") };
    scripts
}

#[test]
fn scripts_are_the_same_by_what_is_in_them_and_not_by_how_they_look() {
    assert_eq!(alike().len(), 3);
}

#[test]
fn scripts_that_are_not_the_same_do_not_look_the_same() {
    let shown: Vec<_> = alike().into_iter().map(|script| script.files[0].1.clone()).collect();
    assert!(shown.contains(&r"a \u{202e}".to_owned()) && shown.contains(&r"a \u{5c}u{202e}".to_owned()), "{shown:?}");
}

#[test]
fn files_that_moved_after_the_yes_are_shown_again_before_anything_is_built() {
    let machine = Machine::new();
    // The spec has had these files before, and wants a yes to them all the same.
    machine.write("review", REVIEW.replace(r#""changed":true"#, r#""changed":false"#).as_bytes());
    let store = machine.store_with_spec();
    block_on(store.load());
    let paint = found(&store, "paint", &aur("paint-bin"));
    machine.changes();
    let refused = || vec![lacks("review", "the review is not of these files")];
    let asked = |of: &str| format!("fspec --spec M/spec/spec.star app install --approve {of} aur:paint-bin --detach");
    let newer = REVIEW.replace("sha256-aa", "sha256-bb").replace(r#""text":"two""#, r#""text":"three""#);
    machine.write("review-next", newer.as_bytes());

    let fspec = machine.streams(vec![refused(), vec![ended("succeeded", "applied")]]);
    let told = finish(&store.install(&paint), true);
    assert_eq!((told.result, machine.changes()), (Ok(()), vec![asked("sha256-aa"), asked("sha256-bb")]));
    let shown = |question: &Question| match question {
        Question::Build(scripts) => scripts[1].files[0].1.clone(),
        Question::Built(_) => unreachable!("nothing was built"),
    };
    let shown: Vec<_> = told.questions.iter().map(shown).collect();
    assert_eq!(shown, ["two", "three"], "the second yes is to what is built");
    fspec.join().unwrap();

    fs::remove_file(machine.path("activity/op1.sock")).unwrap();
    let fspec = machine.streams(vec![refused(), refused()]);
    let told = finish(&store.install(&paint), true);
    assert_eq!(told.result, Err(Error::Unapproved("the review is not of these files".into())), "it ends some time");
    assert_eq!((told.questions.len(), machine.changes().len()), (1, 2), "the same files are not asked about twice");
    fspec.join().unwrap();
}

/// [`REVIEW`] once paint-bin was built, with a hook, a program and a folder of many files in it. `mark` tells one build from another.
fn review_with_hook(mark: &str) -> Vec<u8> {
    let hook = format!(
        r#"{{"path":"/usr/share/libalpm/hooks/paint.hook","why":"pacman runs it","mode":"0644","owner":"root:root (0:0)","size":9,"sha256":"aa","link":null,"text":"Exec = <b>{mark}</b>\n\ta\u202e\u001b[2K","shown":true}}"#
    );
    let tool = r#"{"path":"/usr/bin/pa\nint","why":"runs as root","mode":"4755","owner":"root:root (0:0)","size":40120,"sha256":"c2","link":null,"text":null}"#;
    let folder = r#"{"path":"/etc/paint.d/","why":"root reads it","mode":"0755","owner":"root:root (0:0)","size":900,"sha256":"d3","link":null,"text":"a\nb\nand 40 more\n","files":42}"#;
    let built = format!(
        r#""built":[{{"approve":"sha256-{mark}","package":"paint-bin","version":"9-1","file":"aur-1-paint-bin-9-1-any.pkg.tar.zst","hash":"sha256-of-{mark}","items":[{hook},{tool},{folder}]}}]"#
    );
    assert_eq!(REVIEW.matches(r#""built":[]"#).count(), 1);
    REVIEW.replace(r#""built":[]"#, &built).into_bytes()
}

const HOOK: &str = "it brings /usr/share/libalpm/hooks/paint.hook with root's rights";

/// How paint-bin is installed, with these names for what was built.
fn brings(built: &[&str]) -> String {
    let built: String = built.iter().map(|mark| format!(" --approve-built sha256-{mark}")).collect();
    format!("fspec --spec M/spec/spec.star app install --approve sha256-aa{built} aur:paint-bin --detach")
}

/// Has paint-bin installed on a machine with a spec, and answers each question with the next of these.
fn installs_paint(machine: &Machine, answers: &[bool]) -> (Store, Vec<Question>, Result<(), Error>) {
    installs_paint_with(machine, answers, |_| {})
}

/// The same, and does this while a question waits for its answer.
fn installs_paint_with(
    machine: &Machine,
    answers: &[bool],
    mut meanwhile: impl FnMut(&Question),
) -> (Store, Vec<Question>, Result<(), Error>) {
    let store = machine.store_with_spec();
    block_on(store.load());
    let paint = found(&store, "paint", &aur("paint-bin"));
    machine.changes();
    let mut answers = answers.iter();
    let told = finish_with(&store.install(&paint), |question| {
        meanwhile(question);
        *answers.next().unwrap()
    });
    assert_eq!(answers.next(), None, "it asks all of that");
    (store, told.questions, told.result)
}

#[test]
fn what_a_build_gives_the_rights_of_root_is_installed_after_a_yes_to_exactly_that() {
    let machine = Machine::new();
    machine.write("review", REVIEW.as_bytes());
    machine.write("review-next", &review_with_hook("one"));
    let fspec = machine.streams(vec![vec![lacks("built", HOOK)], vec![ended("succeeded", "applied")]]);
    let (_, questions, result) = installs_paint(&machine, &[true, true]);
    assert_eq!((result, machine.changes()), (Ok(()), vec![brings(&[]), brings(&["one"])]));
    fspec.join().unwrap();

    let [Question::Build(_), Question::Built(built)] = &questions[..] else { unreachable!("{questions:?}") };
    let [package] = &built[..] else { unreachable!("{built:?}") };
    assert_eq!((&*package.package, &*package.version, &*package.hash), ("paint-bin", "9-1", "sha256-of-one"));
    assert_eq!(package.file, "aur-1-paint-bin-9-1-any.pkg.tar.zst");
    let [hook, tool, folder] = &package.items[..] else { unreachable!("{package:?}") };
    assert_eq!(hook.text.as_deref(), Some("Exec = <b>one</b>\n\ta\\u{202e}\\u{1b}[2K"), "nothing of it is hidden");
    assert_eq!((&*tool.path, &*tool.mode, tool.size), ("/usr/bin/pa\\u{a}int", "4755", 40120));
    assert_eq!((&tool.text, &tool.link, &*tool.sha256, &*tool.why), (&None, &None, "c2", "runs as root"));
    assert_eq!((hook.files, tool.files), (None, None), "each is one file");
    assert_eq!((hook.shown, tool.shown), (true, false));
    assert_eq!(
        (&*folder.path, folder.files, folder.text.as_deref()),
        ("/etc/paint.d/", Some(42), Some("a\nb\nand 40 more\n"))
    );
}

#[test]
fn what_a_build_gives_the_rights_of_root_is_not_installed_after_a_no() {
    let machine = Machine::new();
    machine.write("review", REVIEW.as_bytes());
    machine.write("review-next", &review_with_hook("one"));
    let fspec = machine.stream(vec![lacks("built", HOOK)]);
    let (store, questions, result) = installs_paint(&machine, &[true, false]);
    assert_eq!((result, machine.changes()), (Err(Error::Cancelled), vec![brings(&[])]), "nothing is sent after it");
    assert!(matches!(questions[1], Question::Built(_)) && !is_installed(&store, &aur("paint-bin")));
    fspec.join().unwrap();
}

#[test]
fn nothing_is_sent_while_what_was_built_waits_for_an_answer() {
    for is_yes in [true, false] {
        let machine = Machine::new();
        machine.write("review", &review_with_hook("one"));
        let fspec = is_yes.then(|| machine.stream(vec![ended("succeeded", "applied")]));
        let (_, questions, result) = installs_paint_with(&machine, &[true, is_yes], |question| {
            if matches!(question, Question::Built(_)) {
                // Longer than a program takes that was started and not waited for.
                std::thread::sleep(Duration::from_millis(300));
            }
            assert_eq!(machine.changes(), Vec::<String>::new(), "before {question:?} is answered");
        });
        assert!(matches!(questions[..], [Question::Build(_), Question::Built(_)]));
        let (expected, sent) = if is_yes { (Ok(()), vec![brings(&["one"])]) } else { (Err(Error::Cancelled), vec![]) };
        assert_eq!((result, machine.changes()), (expected, sent));
        if let Some(fspec) = fspec {
            fspec.join().unwrap();
        }
    }
}

#[test]
fn a_second_yes_to_the_scripts_is_none_to_what_was_built() {
    let machine = Machine::new();
    machine.write("review", &review_with_hook("one"));
    let store = machine.store_with_spec();
    block_on(store.load());
    let paint = found(&store, "paint", &aur("paint-bin"));
    machine.changes();
    let transaction = store.install(&paint);
    let (build, question) = asks(&transaction);
    assert!(matches!(question, Question::Build(_)) && transaction.answer(build, true));
    let (built, question) = asks(&transaction);
    assert!(matches!(question, Question::Built(_)) && !transaction.answer(build, true));
    assert!(transaction.answer(built, false), "it still waits");
    assert_eq!((finish(&transaction, true).result, machine.changes()), (Err(Error::Cancelled), Vec::new()));
}

#[test]
fn a_yes_to_what_one_build_made_is_none_to_what_another_made() {
    let machine = Machine::new();
    machine.write("review", REVIEW.as_bytes());
    machine.write("review-next", &review_with_hook("one"));
    machine.write("review-then", &review_with_hook("two"));
    let refused = || vec![lacks("built", HOOK)];
    let fspec = machine.streams(vec![refused(), refused(), vec![ended("succeeded", "applied")]]);
    let (_, questions, result) = installs_paint(&machine, &[true, true, true]);
    assert_eq!((result, machine.changes()), (Ok(()), vec![brings(&[]), brings(&["one"]), brings(&["two"])]));
    let hash = |question: &Question| match question {
        Question::Build(_) => None,
        Question::Built(built) => Some(built[0].hash.clone()),
    };
    let hashes: Vec<_> = questions.iter().map(hash).collect();
    assert_eq!(hashes, [None, Some("sha256-of-one".to_owned()), Some("sha256-of-two".to_owned())]);
    fspec.join().unwrap();
}

#[test]
fn what_waits_built_from_before_is_asked_about_before_anything_is_sent() {
    let machine = Machine::new();
    machine.write("review", &review_with_hook("one"));
    let fspec = machine.stream(vec![ended("succeeded", "applied")]);
    let (_, questions, result) = installs_paint(&machine, &[true, true]);
    assert_eq!((result, machine.changes()), (Ok(()), vec![brings(&["one"])]));
    assert!(matches!(questions[..], [Question::Build(_), Question::Built(_)]));
    fspec.join().unwrap();
}

#[test]
fn a_build_that_is_refused_with_nothing_new_to_show_is_not_sent_again() {
    let machine = Machine::new();
    machine.write("review", REVIEW.as_bytes());
    let fspec = machine.stream(vec![lacks("built", HOOK)]);
    let (_, _, result) = installs_paint(&machine, &[true]);
    assert_eq!((result, machine.changes()), (Err(Error::Unapproved(HOOK.into())), vec![brings(&[])]));
    fspec.join().unwrap();
}

#[test]
fn the_scripts_that_are_being_fetched_are_not_waited_for_after_a_cancel() {
    let machine = Machine::new();
    machine.write("review", REVIEW.as_bytes());
    machine.write("hang", b"");
    let store = machine.store_with_spec();
    block_on(store.load());
    let paint = found(&store, "paint", &aur("paint-bin"));
    machine.changes();
    let transaction = store.install(&paint);
    wait("the program", || machine.path("hangs").exists().then_some(()));
    let began = Instant::now();
    assert!(transaction.cancel());
    let told = finish(&transaction, true);
    assert_eq!((told.result, told.questions.len()), (Err(Error::Cancelled), 0));
    assert!(began.elapsed() < Duration::from_secs(20), "a `sleep` that lives on would hold what is read open");
    assert_eq!(machine.changes(), Vec::<String>::new());
}

#[test]
fn whose_list_it_is_and_whether_a_file_is_there_is_asked_of_fspec() {
    let machine = Machine::new();
    let store = machine.store_with_spec();
    assert_eq!(store.spec_list(), Ok(StoreList::User), "that is what fspec makes of it here");
    let file = "hosts/desk/apps.star";
    assert_eq!(store.spec_file_exists(file), Ok(false));
    assert_eq!(store.init_spec_file(file), Ok(()));
    assert_eq!(store.spec_file_exists(file), Ok(true));
    assert_eq!(machine.changes(), [format!("fspec --spec M/spec/spec.star app init --file {file}")]);
    for wrong in ["../apps.star", "/etc/apps.star", "--spec.star", "apps.txt", ""] {
        assert!(matches!(store.spec_file_exists(wrong), Err(Error::Unsupported(_))), "{wrong:?}");
        assert!(matches!(store.init_spec_file(wrong), Err(Error::Unsupported(_))), "{wrong:?}");
    }
    machine.write("no-spec", b"");
    assert!(matches!(store.spec_list(), Err(Error::Spec(why)) if why.contains("undefined: package")));
    assert!(matches!(machine.store().spec_list(), Err(Error::Unsupported(_))), "it has no spec");
}

#[test]
fn a_search_asks_fspec_while_it_is_in_use() {
    let machine = Machine::new();
    let finds = [
        // One that no source lists, one whose entry says nothing of the word, and two that are not for here.
        r#"{"id":"flatpak:org.example.Sketch","name":"Sketch","source":"flatpak","version":"3.1","icon":"/i/s.png","description":"Draft","installed":false,"installable":true}"#,
        r#"{"id":"pacman:btop","name":"btop","source":"pacman","version":null,"icon":null,"description":null,"installed":false,"installable":true}"#,
        r#"{"id":"npm:draft","name":"draft","source":"npm","version":"1.0","icon":null,"description":null,"installed":false,"installable":true}"#,
        r#"{"id":"pacman:drafts","name":"drafts","source":"pacman","version":null,"icon":null,"description":null,"installed":false,"installable":false}"#,
    ];
    machine.write("spec-finds", finds.join("\n").as_bytes());
    let store = machine.store_with_spec();
    block_on(store.load());
    machine.changes();
    let search = |query: &str| {
        let (apps, failed) = block_on(store.search(query));
        (apps.iter().map(|app| app.name.clone()).collect::<Vec<_>>(), failed)
    };
    assert_eq!(search("draft"), (vec!["Sketch".to_owned(), "btop".to_owned()], Vec::new()));
    let asked = "fspec --spec M/spec/spec.star search --json --offline --limit 60 -- draft";
    assert_eq!(machine.changes(), [asked]);
    let sketch = found(&store, "draft", &flathub("org.example.Sketch"));
    assert_eq!((sketch.version.as_deref(), &*sketch.source_name), (Some("3.1"), "Flathub"));
    assert_eq!(store.engine_for(&sketch.id), EngineKind::FormalSpec);

    machine.write("refuse", b"");
    let (names, failed) = search("notes");
    assert_eq!((names, &*failed[0].0), (vec!["Notes".to_owned()], "FormalSpec"), "the sources still answer");
    machine.changes();
    store.prefer(Preferences { engine: StoreEngine::Direct, ..Preferences::default() });
    assert_eq!(search("draft"), (Vec::new(), Vec::new()));
    assert_eq!(machine.changes(), Vec::<String>::new());
}

#[test]
fn an_fspec_that_is_too_old_is_told_as_that_and_changes_nothing() {
    let machine = Machine::new();
    machine.write("old", b"");
    machine.write("flatpak-apps", older("flathub", "system").as_bytes());
    let store = machine.store_with_spec();
    let old = Error::OldFormalSpec;
    assert_eq!(
        of_spec(&block_on(store.load())),
        std::slice::from_ref(&old),
        "it is known before anybody asks for something"
    );
    let (btop, paint) = (offer(&store, &distro("btop")), offer(&store, &flathub("org.example.Paint")));
    assert!(paint.installed.is_some());
    assert_eq!(store.engine(), EngineKind::FormalSpec, "nothing goes past the spec");
    assert_eq!(store.refusal(&btop.id), Some(old.clone()));
    assert_eq!(store.scope(&btop.id), Err(old.clone()));
    assert_eq!(store.removal(&paint), Err(old.clone()));
    let notes = distro("notes");
    let pending = store.updates();
    assert!(pending.iter().any(|it| it.offer == notes && it.together), "{pending:?}");
    for batch in [vec![paint.id.clone()], vec![notes.clone()], vec![notes, paint.id.clone()]] {
        let refused: Vec<_> = batch.iter().map(|id| (id.clone(), old.clone())).collect();
        assert_eq!(store.update_refusals(&batch), refused, "an update of the system is no way around it");
    }
    assert_eq!(store.spec_list(), Err(old.clone()));
    assert_eq!(store.spec_file_exists("apps.star"), Err(old.clone()));
    assert_eq!(store.init_spec_file("more.star"), Err(old.clone()));
    assert_eq!(block_on(store.search("draft")).1, [("FormalSpec".to_owned(), old.clone())]);
    assert_eq!(finish(&store.install(&btop), true).result, Err(old.clone()));
    assert_eq!(finish(&store.remove(&paint), true).result, Err(old.clone()));
    assert_eq!(finish(&store.update(std::slice::from_ref(&paint.id)), true).result, Err(old));
    assert_eq!(asked_of_fspec(&machine), ["app install --help"], "it is asked once");
}

/// What the catalog has of FormalSpec itself.
fn of_spec(catalog: &Catalog) -> Vec<Error> {
    let failed = catalog.failed.iter().filter(|(name, _)| name == "FormalSpec");
    failed.map(|(_, error)| error.clone()).collect()
}

/// All that fspec was asked since the last time.
fn asked_of_fspec(machine: &Machine) -> Vec<String> {
    let log = fs::read_to_string(machine.path("log")).unwrap();
    machine.changes();
    let asked = log.lines().filter_map(|line| line.strip_prefix("fspec --spec ")?.split_once(' '));
    asked.map(|(_, asked)| asked.to_owned()).collect()
}

#[test]
fn another_fspec_in_its_place_is_noticed_whatever_it_keeps_of_the_first() {
    let machine = Machine::new();
    let store = machine.store_with_spec();
    let program = machine.path("bin/fspec");
    // Written by another process, for what `make_programs` says.
    let sh = |script: &str| {
        let status = Command::new("sh").args(["-euc", script]).current_dir(machine.path("bin")).status().unwrap();
        assert!(status.success(), "{script}");
    };
    sh("sed s/--approve-built/--approve-other/ fspec > old; cp fspec new; chmod 755 old new; touch -r fspec old new");
    let about = || {
        let about = fs::metadata(&program).unwrap();
        (about.len(), about.modified().unwrap())
    };
    let first = about();
    assert_eq!(of_spec(&block_on(store.load())), []);
    let steps = [
        ("ln -f old other; mv other fspec", true),
        ("ln -f new other; mv other fspec", false),
        ("cp fspec own; touch -r fspec own; mv own fspec", false),
        ("cat old > fspec; touch -r old fspec", true),
        ("cat new > fspec; touch -r new fspec", false),
    ];
    for (step, is_old) in steps {
        sh(step);
        assert_eq!(about(), first, "{step}: it looks the same");
        let expected = if is_old { vec![Error::OldFormalSpec] } else { Vec::new() };
        assert_eq!(of_spec(&block_on(store.load())), expected, "{step}");
        assert_eq!(store.refusal(&distro("btop")), expected.first().cloned(), "{step}");
    }
}

#[test]
fn an_fspec_that_can_not_say_how_old_it_is_is_asked_again_only_for_a_new_catalog() {
    for (flag, error) in
        [("help-hangs", Error::TimedOut("fspec".into())), ("help-fails", Error::Spec("no memory".into()))]
    {
        let machine = Machine::new();
        machine.write(flag, b"");
        let store = machine.store_with_spec();
        let began = Instant::now();
        assert_eq!(of_spec(&block_on(store.load())), std::slice::from_ref(&error));
        assert!(began.elapsed() < Duration::from_secs(20), "its help is not waited for as long as an answer");
        for _ in 0..3 {
            assert_eq!(block_on(store.search("draft")).1, [("FormalSpec".to_owned(), error.clone())]);
        }
        assert_eq!(store.refusal(&distro("btop")), Some(error.clone()));
        assert_eq!(store.update_refusals(&[distro("notes")]), [(distro("notes"), error)]);
        assert_eq!(asked_of_fspec(&machine), ["app install --help"], "{flag}");
        fs::remove_file(machine.path(flag)).unwrap();
        assert_eq!(of_spec(&block_on(store.load())), [], "{flag}");
        assert_eq!(store.refusal(&distro("btop")), None);
    }
}

#[test]
fn an_fspec_that_helps_on_the_other_stream_is_not_old() {
    let machine = Machine::new();
    machine.write("help-beside", b"");
    let store = machine.store_with_spec();
    assert_eq!(of_spec(&block_on(store.load())), []);
    assert_eq!(store.spec_list(), Ok(StoreList::User));
}

#[test]
fn all_who_come_at_once_wait_for_one_answer_of_fspec() {
    let machine = Machine::new();
    machine.write("help-is-slow", b"");
    let store = machine.store_with_spec();
    std::thread::scope(|scope| {
        scope.spawn(|| block_on(store.load()));
        for _ in 0..3 {
            scope.spawn(|| block_on(store.search("draft")));
        }
    });
    let asked = asked_of_fspec(&machine);
    assert_eq!(asked.iter().filter(|it| *it == "app install --help").count(), 1, "{asked:?}");
}

#[test]
fn what_a_program_of_fspec_says_of_its_arguments_does_not_make_fspec_old() {
    let own = |said: &str| format!("error: {said}\n\nUsage: fspec app [OPTIONS] <COMMAND>\n");
    for said in ["unrecognized subcommand 'managed'", "unexpected argument '--approve-built' found"] {
        let machine = Machine::new();
        machine.write("review", REVIEW.as_bytes());
        let store = machine.store_with_spec();
        block_on(store.load());
        let (btop, _) = (offer(&store, &distro("btop")), machine.changes());
        let paint = found(&store, "paint", &aur("paint-bin"));
        // The one of the build comes last, first, and with how to use that program.
        let of_others = [
            format!("Error: paint did not build\nerror: {said}\n"),
            format!("error: {said}\nError: paint did not build\n"),
            format!("error: {said}\n\nUsage: paint [OPTIONS]\n"),
            format!("Error: paint did not build\n{}", own(said)),
        ];
        // What only asks, what fetches scripts, and what begins an operation.
        let of = |verb: &str, text: &str| {
            let file = format!("breaks-{verb}");
            machine.write(&file, text.as_bytes());
            let result = match verb {
                "where" => store.scope(&btop.id).map(drop),
                "review" => finish(&store.install(&paint), true).result,
                _ => finish(&store.install(&btop), true).result,
            };
            fs::remove_file(machine.path(&file)).unwrap();
            result
        };
        for verb in ["where", "review", "install"] {
            for text in &of_others {
                let result = of(verb, text);
                assert!(matches!(result, Err(Error::Spec(_))), "{verb}, {text}: {result:?}");
            }
            assert_eq!(of(verb, &own(said)), Err(Error::OldFormalSpec), "{verb}, {said}");
        }

        // An operation that was let go says it in what became of it.
        let error = format!(r#","error":"Error: paint did not build\nerror: {said}""#);
        let outcome = r#","outcome":{"state":"failed","commit":null,"pushed":false,"code":null}"#;
        let fspec = machine.stream(vec![operation(1, "failed", "resolving", &(error + outcome))]);
        let install = finish(&store.install(&btop), true).result;
        assert!(matches!(install, Err(Error::Spec(_))), "{install:?}");
        fspec.join().unwrap();
    }
}

#[test]
fn a_refusal_of_fspec_is_told_in_its_words() {
    let machine = Machine::new();
    machine.write("refuse", b"");
    let store = machine.store_with_spec();
    block_on(store.load());
    let told = finish(&store.install(&offer(&store, &distro("btop"))), true);
    let said = "host desk already declares btop (pacman); it is installed by the spec";
    assert_eq!(told.result, Err(Error::Spec(said.into())));
}

#[test]
fn fspec_is_ended_while_nothing_is_changed_yet() {
    let machine = Machine::new();
    let store = machine.store_with_spec();
    block_on(store.load());
    let fspec = machine.stream_until_ended();
    let transaction = store.install(&offer(&store, &distro("btop")));
    // The first of these is from before fspec runs.
    until(&transaction, Phase::Preparing);
    until(&transaction, Phase::Preparing);
    assert!(transaction.cancel());
    assert_eq!(finish(&transaction, true).result, Err(Error::Cancelled));
    fspec.join().unwrap();
}

/// A machine whose user and system each have an older Paint.
fn with_two_copies() -> (Machine, OfferId, OfferId) {
    let machine = Machine::new();
    with_flathub_twice(&machine);
    machine.write("flatpak-apps", (older("flathub", "user") + &older("flathub", "system")).as_bytes());
    (machine, flatpak("flathub", Reach::User, "org.example.Paint"), flathub("org.example.Paint"))
}

#[test]
fn an_update_that_waited_for_a_removal_does_not_bring_the_app_back() {
    let machine = Machine::new();
    machine.has("paint-bin", "8-1");
    machine.has("libpaint", "9-1");
    let store = machine.store();
    block_on(store.refresh());
    let id = aur("paint-bin");
    let there = offer(&store, &id);
    machine.changes();
    fs::create_dir_all(machine.path("cache")).unwrap();
    let other = File::create(machine.path("cache/transaction.lock")).unwrap();
    other.lock().unwrap();
    let removal = store.remove(&there);
    until(&removal, Phase::Waiting);
    let update = store.update(std::slice::from_ref(&id));
    until(&update, Phase::Waiting);
    drop(other);
    let (removed, updated) = (finish(&removal, true).result, finish(&update, true));
    assert_eq!(removed, Ok(()));
    assert_eq!(updated.result, Err(Error::Unsupported("paint-bin is not installed any more".into())));
    assert_eq!((machine.changes(), updated.questions.len()), (vec!["helper remove paint-bin".to_owned()], 0));
    assert!(!is_installed(&store, &id));
}

#[test]
fn an_app_that_went_while_its_update_waited_stays_gone() {
    let machine = Machine::new();
    machine.has("paint-bin", "8-1");
    machine.has("libpaint", "9-1");
    machine.write("flatpak-apps", older("flathub", "system").as_bytes());
    let store = machine.store();
    block_on(store.refresh());
    let (id, paint) = (aur("paint-bin"), flathub("org.example.Paint"));
    machine.changes();
    fs::create_dir_all(machine.path("cache")).unwrap();
    let other = File::create(machine.path("cache/transaction.lock")).unwrap();
    other.lock().unwrap();
    let update = store.update(&[id.clone(), paint.clone()]);
    until(&update, Phase::Waiting);
    fs::remove_dir_all(machine.path("root/var/lib/pacman/local/paint-bin-8-1")).unwrap();
    drop(other);
    let told = finish(&update, true);
    let gone = Error::Unsupported("paint-bin is not installed any more".into());
    let expected = Error::Partly { done: vec!["org.example.Paint".into()], error: Box::new(gone) };
    assert_eq!((told.result, told.questions.len()), (Err(expected), 0));
    assert_eq!(machine.changes(), [format!("flatpak update -y --system {PAINT}")], "the other one is updated");
    assert!(!is_installed(&store, &id));
}

#[test]
fn a_copy_that_was_updated_does_not_hide_that_the_other_was_not() {
    let (machine, own, all) = with_two_copies();
    machine.write("denied", b"system");
    let store = machine.store();
    block_on(store.load());
    let result = finish(&store.update(&[own.clone(), all.clone()]), true).result;
    assert!(matches!(&result, Err(Error::Partly { done, .. }) if *done == ["org.example.Paint"]), "{result:?}");
    assert_eq!((version(&store, &own).as_deref(), version(&store, &all).as_deref()), (Some("1.0"), Some("0.9")));
}

#[test]
fn a_new_copy_of_the_user_does_not_stand_for_the_old_one_of_the_machine() {
    let (machine, _, all) = with_two_copies();
    let new = older("flathub", "user").replace("0.9\tp0p0p0p0p0p0", "1.0\tp1p1p1p1p1p1");
    machine.write("flatpak-apps", (new + &older("flathub", "system")).as_bytes());
    machine.manages("flatpak:org.example.Paint", "here", &format!(r#","declared":"{DECLARED}","file":"apps.star""#));
    let store = machine.store_with_spec();
    block_on(store.load());
    machine.fspec_does("sed -i 's/0.9\tp0p0p0p0p0p0/1.0\tp1p1p1p1p1p1/' \"$M/flatpak-apps\"");
    let fspec = machine.stream(vec![ended("succeeded", "applied")]);
    assert_eq!(finish(&store.update(std::slice::from_ref(&all)), true).result, Ok(()));
    assert_eq!(machine.changes(), asked("update"));
    fspec.join().unwrap();
    assert_eq!(version(&store, &all).as_deref(), Some("1.0"));
}

#[test]
fn an_upgrade_that_stopped_half_way_is_not_done_because_one_package_moved() {
    let machine = Machine::new();
    machine.write("dies", b"");
    let store = machine.store();
    block_on(store.load());
    let result = finish(&store.update(&[distro("notes")]), true).result;
    assert!(matches!(&result, Err(Error::Partly { done, .. }) if *done == ["notes"]), "{result:?}");
    assert_eq!(version(&store, &distro("notes")).as_deref(), Some("2.0-1"));
}

const BY_HAND: &str =
    "mkdir -p \"$L/tool-1-1\"; printf '%%NAME%%\\ntool\\n\\n%%VERSION%%\\n1-1\\n\\n' > \"$L/tool-1-1/desc\"";

#[test]
fn what_somebody_else_installs_meanwhile_is_not_taken_back() {
    let machine = Machine::new();
    machine.write("needs-btop", b"libtop");
    machine.write("meanwhile", BY_HAND.as_bytes());
    let store = machine.store();
    block_on(store.load());
    let btop = distro("btop");
    assert_eq!(finish(&store.install(&offer(&store, &btop)), true).result, Ok(()));
    assert!(is_installed(&store, &distro("tool")), "it came while the password was asked for");
    fs::remove_file(machine.path("meanwhile")).unwrap();
    machine.changes();
    assert_eq!(finish(&store.undo(&offer(&store, &btop)), true).result, Ok(()));
    assert_eq!(machine.changes(), ["helper take-back btop libtop"]);
    assert!(is_installed(&store, &distro("tool")));
}

/// Has a shell add a line to a list of `flatpak list`.
fn adds(file: &str, reference: &str) -> String {
    format!("printf '{reference}\\tflathub\\tsystem\\t1.0\\tq1q1q1q1q1q1\\tIt\\tThat\\n' >> \"$M/{file}\"\n")
}

#[test]
fn a_flatpak_of_another_architecture_that_somebody_else_installs_is_not_taken_back() {
    let machine = Machine::new();
    let rows = " 1.\t   \torg.example.Platform\t1\ti\tflathub\t< 3.0\u{a0}MB\n \
                2.\t   \torg.example.Paint\tstable\ti\tflathub\t< 3.0\u{a0}MB\n";
    machine.write("rows", rows.as_bytes());
    let ours = adds("flatpak-runtimes", "org.example.Platform/x86_64/1");
    let theirs = adds("flatpak-runtimes", "org.example.Platform/i386/1") + &adds("flatpak-apps", OTHER);
    machine.write("meanwhile", (ours + &theirs).as_bytes());
    let store = machine.store();
    block_on(store.load());
    let paint = flathub("org.example.Paint");
    assert_eq!(finish(&store.install(&offer(&store, &paint)), true).result, Ok(()));
    let other = OfferId { reference: format!("app/{OTHER}"), ..paint.clone() };
    assert!(is_installed(&store, &paint) && is_installed(&store, &other));
    machine.changes();
    assert_eq!(finish(&store.undo(&offer(&store, &paint)), true).result, Ok(()));
    let platform = "runtime/org.example.Platform/x86_64/1";
    let expected = [PAINT, platform].map(|it| format!("flatpak uninstall -y --system {it}"));
    assert_eq!(machine.changes(), expected);
    assert!(!is_installed(&store, &paint) && is_installed(&store, &other));
}

const OTHER: &str = "org.example.Paint/i386/stable";

/// Installs an app while somebody else does it too, and wants the undo of that to be refused and nothing to be removed.
fn is_not_taken_back(machine: &Machine, id: &OfferId, by_hand: &str) -> Result<(), Error> {
    machine.write("meanwhile", by_hand.as_bytes());
    let store = machine.store();
    block_on(store.load());
    let result = finish(&store.install(&offer(&store, id)), true).result;
    assert!(is_installed(&store, id));
    machine.changes();
    let undo = finish(&store.undo(&offer(&store, id)), true).result;
    assert!(matches!(undo, Err(Error::Unsupported(_))), "{result:?}, {undo:?}");
    assert_eq!(machine.changes(), Vec::<String>::new());
    assert!(is_installed(&store, id));
    result
}

fn paint_by_hand(then: &str) -> String {
    adds("flatpak-apps", "org.example.Paint/x86_64/stable") + then
}

#[test]
fn a_package_that_comes_while_the_password_is_refused_is_somebody_elses() {
    let machine = Machine::new();
    machine.write("deny", b"");
    assert_eq!(is_not_taken_back(&machine, &distro("btop"), BTOP), Err(Error::Denied));
}

#[test]
fn a_flatpak_that_comes_while_the_password_is_refused_is_somebody_elses() {
    let machine = Machine::new();
    machine.write("denied", b"system");
    assert_eq!(is_not_taken_back(&machine, &flathub("org.example.Paint"), &paint_by_hand("")), Err(Error::Denied));
}

#[test]
fn a_package_that_pacman_puts_back_as_it_was_is_somebody_elses() {
    assert_eq!(is_not_taken_back(&Machine::new(), &distro("btop"), BTOP), Ok(()));
}

#[test]
fn a_flatpak_that_flatpak_leaves_as_it_is_can_be_somebody_elses() {
    let skips = paint_by_hand(&format!("echo 'Skipping: {PAINT} is already installed'; exit 0"));
    assert_eq!(is_not_taken_back(&Machine::new(), &flathub("org.example.Paint"), &skips), Ok(()));
}

#[test]
fn a_flatpak_that_is_there_after_a_failure_can_be_somebody_elses() {
    let fails = paint_by_hand("echo 'error: Unable to load summary' >&2; exit 1");
    let result = is_not_taken_back(&Machine::new(), &flathub("org.example.Paint"), &fails);
    let Err(Error::Partly { done, error }) = result else { unreachable!("it failed: {result:?}") };
    assert_eq!((done, matches!(*error, Error::Offline(_))), (vec!["org.example.Paint".to_owned()], true));
}

#[test]
fn a_package_whose_record_can_not_be_read_is_not_known_and_nothing_is_sent_until_it_is() {
    let machine = Machine::new();
    machine.write("root/var/lib/pacman/local/ALPM_DB_VERSION", b"9\n");
    machine.write("root/var/lib/pacman/local/notes/desc", b"");
    let store = machine.store();
    assert_eq!(block_on(store.load()).failed, [], "what is no record is left out");
    let btop = offer(&store, &distro("btop"));
    // Whoever runs the tests could read a file without rights, and nobody a folder.
    machine.write("after", b"mv \"$L/btop-1.4-1/desc\" \"$M/aside\"; mkdir \"$L/btop-1.4-1/desc\"; exit 1");
    let result = finish(&store.install(&btop), true).result;
    assert!(matches!(result, Err(Error::Unknown(_))), "{result:?}");
    assert_eq!(machine.changes(), ["helper install btop"]);
    assert!(store.scope(&btop.id).is_err(), "it could be there");
    assert!(finish(&store.install(&btop), true).result.is_err());
    assert_eq!(machine.changes(), Vec::<String>::new());
    assert!(is_installed(&store, &distro("notes")), "what was known stays");

    let record = machine.path("root/var/lib/pacman/local/btop-1.4-1/desc");
    fs::remove_dir(&record).unwrap();
    fs::rename(machine.path("aside"), record).unwrap();
    block_on(store.load());
    assert!(is_installed(&store, &btop.id) && store.scope(&btop.id).is_ok());
    assert_eq!((finish(&store.install(&btop), true).result, machine.changes()), (Ok(()), Vec::new()), "it is there");
}

#[test]
fn a_change_is_seen_though_what_belongs_to_it_can_not_be_read() {
    let machine = Machine::new();
    let store = machine.store();
    block_on(store.load());
    let paint = flathub("org.example.Paint");
    machine.write("after", b"touch \"$M/no-runtimes\"");
    assert_eq!(finish(&store.install(&offer(&store, &paint)), true).result, Ok(()));
    assert!(is_installed(&store, &paint));
    assert!(store.catalog().failed.iter().any(|(name, _)| name == "Flathub"), "{:?}", store.catalog().failed);
    fs::remove_file(machine.path("after")).unwrap();
    fs::remove_file(machine.path("no-runtimes")).unwrap();
    assert_eq!(block_on(store.load()).failed, []);

    machine.write("after", b"echo broken > \"$M/root/var/lib/pacman/sync/extra.db\"");
    assert_eq!(finish(&store.update(&[distro("notes")]), true).result, Ok(()));
    assert_eq!(version(&store, &distro("notes")).as_deref(), Some("2.0-1"));
}

#[test]
fn an_app_that_can_not_be_read_is_not_known_and_nothing_is_sent_until_it_is() {
    let machine = Machine::new();
    let store = machine.store();
    block_on(store.load());
    let paint = offer(&store, &flathub("org.example.Paint"));
    machine.write("after", b"touch \"$M/no-apps\"; exit 1");
    let result = finish(&store.install(&paint), true).result;
    assert!(matches!(result, Err(Error::Unknown(_))), "{result:?}");
    assert_eq!(machine.changes().len(), 1);
    assert!(store.scope(&paint.id).is_err(), "it could be there");
    assert!(store.scope(&distro("btop")).is_ok());
    assert!(finish(&store.install(&paint), true).result.is_err());
    assert_eq!(machine.changes(), Vec::<String>::new());

    fs::remove_file(machine.path("no-apps")).unwrap();
    block_on(store.load());
    assert!(is_installed(&store, &paint.id) && store.scope(&paint.id).is_ok());
    assert_eq!(finish(&store.install(&paint), true).result, Ok(()), "it is there already");
    assert_eq!(machine.changes(), Vec::<String>::new());
}

/// A source whose version is that of its machine, and whose first catalog is held up.
struct Slow {
    version: Arc<Mutex<String>>,
    holds: Mutex<Option<(Sender<()>, Receiver<()>)>>,
    is_list: bool,
}

impl Slow {
    fn hold(&self) {
        // The lock has to be free again before this waits, as others come by here in the meantime.
        let held = self.holds.lock().unwrap().take();
        if let Some((tell, go)) = held {
            tell.send(()).unwrap();
            go.recv_timeout(LIMIT).unwrap();
        }
    }
}

struct Upgrades(Arc<Mutex<String>>);

impl Source for Slow {
    fn info(&self) -> Vec<SourceInfo> {
        if !self.is_list {
            self.hold();
        }
        vec![SourceInfo { id: SourceId::Distro, name: "Arch Linux".into() }]
    }

    fn list(&self) -> Result<Vec<Listing>, Error> {
        let version = self.version.lock().unwrap().clone();
        if self.is_list {
            self.hold();
        }
        let offer = Offer {
            id: distro("notes"),
            source_name: "Arch Linux".into(),
            installation: None,
            repository: None,
            version: Some(version),
            download_size: None,
            installed_size: None,
            installed: None,
            verified: false,
            aur: None,
        };
        let app = App { id: AppId("notes".into()), name: "Notes".into(), offers: vec![offer], ..App::default() };
        Ok(vec![Listing { app, aliases: Vec::new() }])
    }

    fn installed(&self) -> Result<Vec<OnMachine>, Error> {
        let version = Some(self.version.lock().unwrap().clone());
        Ok(vec![OnMachine {
            id: distro("notes"),
            installed: Installed { version, ..Installed::default() },
            newer: None,
            name: "notes".into(),
            summary: String::new(),
            kind: Kind::Package,
        }])
    }
}

impl Engine for Upgrades {
    fn install(&self, _: &Job, _: &Offer) -> Result<(), Error> {
        *self.0.lock().unwrap() = "2".into();
        Ok(())
    }

    fn remove(&self, _: &Job, _: &Offer) -> Result<(), Error> {
        unreachable!()
    }

    fn update(&self, _: &Job, _: &[Offer]) -> Result<(), Error> {
        unreachable!()
    }
}

#[test]
fn what_began_to_be_read_before_a_change_never_replaces_what_was_read_after_it() {
    for is_list in [false, true] {
        let version = Arc::new(Mutex::new("1".to_owned()));
        let ((tell, held), (go, goes)) = (channel(), channel());
        let slow = Arc::new(Slow { version: version.clone(), holds: Mutex::default(), is_list });
        let store = Store::with(vec![Box::new(slow.clone())], None, Box::new(Upgrades(version)));
        block_on(store.load());
        let notes = offer(&store, &distro("notes"));
        *slow.holds.lock().unwrap() = Some((tell, goes));
        let early = store.clone();
        let early = std::thread::spawn(move || block_on(early.load()));
        held.recv_timeout(LIMIT).unwrap();
        assert_eq!(finish(&store.install(&notes), true).result, Ok(()));
        block_on(store.load());
        let of = |store: &Store| {
            let notes = offer(store, &distro("notes"));
            (notes.version, notes.installed.unwrap().version)
        };
        let new = (Some("2".to_owned()), Some("2".to_owned()));
        assert_eq!(of(&store), new, "{is_list}");
        go.send(()).unwrap();
        wait("the early one", || early.is_finished().then_some(()));
        early.join().unwrap();
        assert_eq!(of(&store), new, "{is_list}");
    }
}

#[test]
fn a_list_of_runtimes_that_came_late_is_not_what_is_kept_when_the_next_one_fails() {
    let machine = Machine::new();
    let platform = |version: &str| {
        format!("org.example.Platform/x86_64/1\tflathub\tsystem\t{version}\tr{version}r1r1r1r1\tPlatform\tRuns apps\n")
    };
    machine.write("flatpak-runtimes", platform("1.0").as_bytes());
    let store = machine.store();
    block_on(store.load());
    let id = OfferId { reference: "runtime/org.example.Platform/x86_64/1".into(), ..flathub("org.example.Platform") };
    assert_eq!(version(&store, &id).as_deref(), Some("1.0"));
    machine.write("hold", b"");
    let early = store.clone();
    let early = std::thread::spawn(move || block_on(early.load()));
    wait("the early one", || machine.path("holds-runtimes").exists().then_some(()));
    machine.write("flatpak-runtimes", platform("2.0").as_bytes());
    let told = store.follow();
    block_on(store.load());
    assert_eq!(version(&store, &id).as_deref(), Some("2.0"));
    assert!(!early.is_finished(), "it is still held");
    machine.write("go", b"");
    wait("its end", || early.is_finished().then_some(()));
    early.join().unwrap();
    assert_eq!(version(&store, &id).as_deref(), Some("2.0"));

    machine.write("no-runtimes", b"");
    assert!(block_on(store.load()).failed.iter().any(|(name, _)| name == "Flathub"));
    let last = std::iter::from_fn(|| told.try_recv().ok()).last().unwrap();
    let there = last.with_offer(&id).unwrap().1.installed.clone().unwrap();
    assert_eq!(there.version.as_deref(), Some("2.0"));
}

fn impatient(machine: &Machine, spec: bool) -> Store {
    let spec = spec.then(|| machine.path("spec/spec.star"));
    let (patience, silence) = (Duration::from_secs(2), Duration::from_secs(1));
    Store::of(Environment { spec, patience, silence, ..machine.environment() }, Preferences::default())
}

#[test]
fn an_inventory_that_never_comes_holds_nothing_up() {
    let machine = Machine::new();
    let store = impatient(&machine, false);
    block_on(store.load());
    let (paint, btop) = (offer(&store, &flathub("org.example.Paint")), offer(&store, &distro("btop")));
    machine.write("stalls", b"");
    let began = Instant::now();
    assert_eq!(finish(&store.install(&paint), true).result, Err(Error::TimedOut("flatpak".into())));
    assert_eq!(finish(&store.install(&btop), true).result, Ok(()), "that is another source");
    assert!(began.elapsed() < Duration::from_secs(40), "each `sleep` is a minute");
    assert_eq!(machine.changes(), ["helper install btop"]);
}

#[test]
fn a_package_manager_that_falls_silent_is_left_at_work_and_nothing_else_begins() {
    let machine = Machine::new();
    machine.write("silent", b"");
    let store = impatient(&machine, false);
    block_on(store.load());
    let btop = offer(&store, &distro("btop"));
    let result = finish(&store.install(&btop), true).result;
    assert!(matches!(result, Err(Error::Unknown(_))), "{result:?}");
    assert!(!machine.path("went-on").exists(), "nobody waited for its end");
    assert_eq!(finish(&store.install(&btop), true).result, Err(Error::Busy));
    let is_over = |result: Result<(), Error>| (result != Err(Error::Busy)).then_some(result);
    let result = wait("its end", || is_over(finish(&store.install(&btop), true).result));
    assert!(machine.path("went-on").exists(), "it was not ended in the middle");
    assert_eq!((result, machine.changes()), (Ok(()), vec!["helper install btop".to_owned()]), "and sent once");
    assert!(is_installed(&store, &btop.id));
}

#[test]
fn an_operation_of_fspec_that_says_nothing_new_is_not_followed_for_good() {
    let running = operation(1, "running", "activating", r#","cancellable":false"#);
    for is_repeated in [false, true] {
        let machine = Machine::new();
        machine.write("result", running.replace(r#""type":"update""#, r#""type":"result""#).as_bytes());
        let store = impatient(&machine, true);
        block_on(store.load());
        // One that closes has the same written down each time that it is asked for, and the other stays open.
        let fspec =
            if is_repeated { machine.stream(vec![running.clone()]) } else { machine.stream_and_stay(running.clone()) };
        let transaction = store.install(&offer(&store, &distro("btop")));
        let result = finish(&transaction, true).result;
        assert!(matches!(result, Err(Error::Unknown(_))), "{is_repeated}: {result:?}");
        fs::write(machine.path("activity/over"), "").unwrap();
        fspec.join().unwrap();
    }
}

/// Installs btop with an fspec that says of a running operation what the stream and `fspec app result` are given here. The
/// operation has to be given up on, and nothing else: its process lives on, and the next change has its turn.
fn is_given_up_on(result: &str, streams: impl FnOnce(&Machine, String)) {
    let machine = Machine::new();
    let store = impatient(&machine, true);
    block_on(store.load());
    let mut process = Command::new("sleep").arg("300").process_group(0).spawn().unwrap();
    let running = |more: &str| operation(process.id(), "running", "activating", more);
    machine.write("result", running(result).replace(r#""type":"update""#, r#""type":"result""#).as_bytes());
    streams(&machine, running(DOWNLOADED));
    let began = Instant::now();
    let told = finish(&store.install(&offer(&store, &distro("btop"))), true).result;
    assert!(matches!(told, Err(Error::Unknown(_))), "{told:?}");
    assert!(began.elapsed() < Duration::from_secs(40), "it was silent for eight seconds");
    assert_eq!(process.try_wait().unwrap(), None, "it can be in the middle of a change");
    store.prefer(Preferences { engine: StoreEngine::Direct, ..Preferences::default() });
    let paint = offer(&store, &flathub("org.example.Paint"));
    assert_eq!(finish(&store.install(&paint), true).result, Ok(()));
    machine.write("activity/over", b"");
    process.kill().unwrap();
    process.wait().unwrap();
}

const DOWNLOADED: &str = r#","item":"btop","progress":{"done":1,"total":4,"unit":"bytes"},"cancellable":false"#;

#[test]
fn an_operation_that_lets_everybody_in_and_says_the_same_is_given_up_on() {
    for then in [Then::Closes, Then::Stays] {
        is_given_up_on(DOWNLOADED, |machine, line| drop(machine.stream_to_all(line, then)));
    }
}

#[test]
fn what_an_operation_says_when_the_wait_is_over_does_not_begin_it_again() {
    // The two say something else, so that each would be news after the other.
    let other = DOWNLOADED.replace("btop", "glibc");
    is_given_up_on(&other, |machine, line| drop(machine.stream_to_all(line, Then::Stays)));
}

#[test]
fn an_operation_whose_line_never_ends_is_given_up_on() {
    is_given_up_on(DOWNLOADED, |machine, line| drop(machine.stream_to_all(line, Then::Drips)));
}

#[test]
fn an_operation_that_lets_nobody_in_is_given_up_on() {
    let mut full = None;
    is_given_up_on(DOWNLOADED, |machine, _| full = Some(machine.stream_to_nobody()));
    drop(full);
}

#[test]
fn scripts_that_never_come_are_not_waited_for_for_good() {
    let machine = Machine::new();
    machine.write("review", REVIEW.as_bytes());
    machine.write("hang", b"");
    let store = impatient(&machine, true);
    block_on(store.load());
    let paint = found(&store, "paint", &aur("paint-bin"));
    assert_eq!(finish(&store.install(&paint), true).result, Err(Error::TimedOut("fspec".into())));
}

const BTOP: &str =
    "mkdir -p \"$L/btop-1.4-1\"; printf '%%NAME%%\\nbtop\\n\\n%%VERSION%%\\n1.4-1\\n\\n' > \"$L/btop-1.4-1/desc\"";

/// A machine whose fspec begins to install btop and does not hear that it did, and the store that asked for it. It is there
/// once there is a file `go`.
fn with_an_unheard_operation() -> (Machine, Store, Offer) {
    let machine = Machine::new();
    let goes_on = format!(
        "#!/bin/sh\nM=${{2%/spec/spec.star}}\nL=\"$M/root/var/lib/pacman/local\"\nwhile [ ! -e \"$M/go\" ]; do sleep 0.05; done\n{BTOP}\n"
    );
    machine.write("child/fspec", goes_on.as_bytes());
    make_programs(&machine.path("child"), &machine.path("child-bin"));
    machine.fspec_does(
        "\"$M/child-bin/fspec\" --spec \"$M/spec/spec.star\" app install pacman:btop --op 1f-1 > /dev/null 2>&1 < /dev/null &",
    );
    machine.write("unheard", b"Error: fspec app install did not publish on the operation stream within 20s\n");
    let store = impatient(&machine, true);
    block_on(store.load());
    let btop = offer(&store, &distro("btop"));
    let result = finish(&store.install(&btop), true).result;
    assert!(matches!(&result, Err(Error::Unknown(why)) if why.contains("within 20s")), "{result:?}");
    assert_eq!(machine.changes(), ["fspec --spec M/spec/spec.star app install pacman:btop --detach"]);
    machine.manages("pacman:btop", "here", r#","declared":"pacman:btop","file":"apps.star""#);
    (machine, store, btop)
}

/// What the first install after that says that has not to wait for the operation.
fn after_the_operation(machine: &Machine, store: &Store, btop: &Offer) -> Result<(), Error> {
    machine.write("go", b"");
    let is_over = |result: Result<(), Error>| (result != Err(Error::Busy)).then_some(result);
    wait("its end", || is_over(finish(&store.install(btop), true).result))
}

#[test]
fn an_operation_that_fspec_lost_sight_of_is_not_begun_twice() {
    let (machine, store, btop) = with_an_unheard_operation();
    assert_eq!(finish(&store.install(&btop), true).result, Err(Error::Busy), "it is still at work");
    assert_eq!(machine.changes(), Vec::<String>::new());
    let result = after_the_operation(&machine, &store, &btop);
    assert_eq!((result, machine.changes()), (Ok(()), Vec::new()), "it is there now, and is not sent again");
    assert!(is_installed(&store, &btop.id));
}

#[test]
fn an_operation_is_not_begun_twice_while_fspec_can_not_say_whose_the_app_is() {
    let (machine, store, btop) = with_an_unheard_operation();
    machine.write("slow-managed", b"");
    let result = after_the_operation(&machine, &store, &btop);
    assert_eq!((result, machine.changes()), (Err(Error::TimedOut("fspec".into())), Vec::new()));
    assert!(is_installed(&store, &btop.id));
    fs::remove_file(machine.path("slow-managed")).unwrap();
    assert_eq!((finish(&store.install(&btop), true).result, machine.changes()), (Ok(()), Vec::new()));
}

#[test]
fn an_install_is_not_begun_twice_because_the_user_has_a_copy_too() {
    let (own, all) = (older("flathub", "user"), older("flathub", "system"));
    for rows in [own.clone() + &all, all + &own] {
        let machine = Machine::new();
        with_flathub_twice(&machine);
        let store = impatient(&machine, true);
        block_on(store.load());
        // It is from before both copies, and stays that.
        let stale = offer(&store, &flatpak("flathub", Reach::User, "org.example.Paint"));
        assert_eq!(stale.installed, None);
        machine.write("unheard", b"Error: fspec app install did not publish on the operation stream within 20s\n");
        let result = finish(&store.install(&stale), true).result;
        assert!(matches!(result, Err(Error::Unknown(_))), "{result:?}");
        assert_eq!(machine.changes().len(), 1);
        // It ends after all, and the user installs one of their own.
        machine.write("flatpak-apps", rows.as_bytes());

        let declared = format!(r#","declared":"{DECLARED}","file":"apps.star""#);
        machine.manages("flatpak:org.example.Paint", "here", &declared);
        machine.write("slow-managed", b"");
        let timed_out = finish(&store.install(&stale), true).result;
        assert_eq!((timed_out, machine.changes()), (Err(Error::TimedOut("fspec".into())), Vec::new()), "{rows}");
        fs::remove_file(machine.path("slow-managed")).unwrap();
        let managed = finish(&store.install(&stale), true).result;
        assert_eq!((managed, machine.changes()), (Ok(()), Vec::new()), "{rows}");
        assert!(is_installed(&store, &stale.id) && is_installed(&store, &flathub("org.example.Paint")));
    }
}

#[test]
fn a_direct_install_for_the_user_is_done_though_the_machine_has_a_copy() {
    let machine = Machine::new();
    with_flathub_twice(&machine);
    let store = machine.store();
    block_on(store.load());
    let own = offer(&store, &flatpak("flathub", Reach::User, "org.example.Paint"));
    machine.write("flatpak-apps", older("flathub", "system").as_bytes());
    assert_eq!(finish(&store.install(&own), true).result, Ok(()));
    assert_eq!(machine.changes().len(), 1);
    assert!(is_installed(&store, &own.id));
}

#[test]
fn what_was_not_sent_twice_does_not_stand_before_what_was() {
    let machine = Machine::new();
    let store = machine.store_with_spec();
    block_on(store.load());
    let btop = offer(&store, &distro("btop"));
    machine.fspec_does(BTOP);
    let fspec = machine.stream(vec![ended("succeeded", "applied")]);
    assert_eq!(finish(&store.install(&btop), true).result, Ok(()));
    fspec.join().unwrap();
    machine.changes();
    machine.manages("pacman:btop", "here", r#","declared":"pacman:btop","file":"apps.star""#);
    assert_eq!((finish(&store.install(&btop), true).result, machine.changes()), (Ok(()), Vec::new()));

    fs::remove_file(machine.path("activity/op1.sock")).unwrap();
    machine.fspec_does("rm -r \"$L/btop-1.4-1\"");
    let fspec = machine.stream(vec![ended("succeeded", "applied")]);
    assert_eq!(finish(&store.undo(&offer(&store, &btop.id)), true).result, Ok(()));
    fspec.join().unwrap();
    assert_eq!(machine.changes(), ["fspec --spec M/spec/spec.star app undo --commit abc1234 --detach"]);
}

#[test]
fn what_is_no_commit_is_not_taken_back() {
    for (commit, is_one) in [("abc123", false), ("abc1234", true), (&*"a".repeat(64), true), (&*"a".repeat(65), false)]
    {
        let machine = Machine::new();
        let store = machine.store_with_spec();
        block_on(store.load());
        let btop = distro("btop");
        let fspec = machine.stream(vec![ended("succeeded", "applied").replace("abc1234", commit)]);
        assert_eq!(finish(&store.install(&offer(&store, &btop)), true).result, Ok(()));
        fspec.join().unwrap();
        machine.changes();
        fs::remove_file(machine.path("activity/op1.sock")).unwrap();
        let fspec = is_one.then(|| machine.stream(vec![ended("succeeded", "applied")]));
        assert_eq!(finish(&store.undo(&offer(&store, &btop)), true).result.is_ok(), is_one, "{commit}");
        if let Some(fspec) = fspec {
            fspec.join().unwrap();
        }
        assert_eq!(machine.changes().is_empty(), !is_one, "{commit}");
    }
}
