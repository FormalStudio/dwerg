//! Does one thing with the store of this machine and prints what it tells, for a check in a container or by hand:
//!
//!   transact list | updates | search <words>
//!   transact install | remove | undo <source>:<reference>
//!   transact update <source>:<reference>...
//!
//! A source is `distro`, `aur`, `flatpak/<remote>` of the user or `flatpak-system/<remote>` of the machine, and a reference
//! of Flatpak is a whole one: `app/org.gnome.Boxes/x86_64/stable`. With `CANCEL_AT=Downloading`, or the
//! name of an item, or `Preparing Some(3)` for tenths, it is cancelled there.
//!
//! What it asks is shown whole and waits for a `yes` in the terminal, each time. Without a terminal it changes nothing. With
//! `FAKE=1` it is the made-up store, which has no machine to change, and there every answer is yes.

#![allow(clippy::print_stdout, reason = "it is what this is for")]

use std::{
    error::Error,
    io::{self, BufRead, IsTerminal, Write},
    time::Instant,
};

use dwerg_store::{Event, Offer, OfferId, Question, Reach, RemoteId, SourceId, Store, Transaction, fake};
use futures_lite::future::block_on;

fn main() -> Result<(), Box<dyn Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [verb, rest @ ..] = &arguments[..] else { return Err("nothing to do".into()) };
    let is_fake = std::env::var_os("FAKE").is_some_and(|it| it == "1");
    let is_read_only = matches!(&**verb, "list" | "updates" | "search");
    let is_attended = io::stdin().is_terminal() && io::stdout().is_terminal();
    let answers = Answers::of(is_fake, is_read_only || is_attended)?;
    let store = if is_fake { fake::store(fake::Behaviour::default()) } else { Store::open() };
    let began = Instant::now();
    let catalog = block_on(store.load());
    println!("{} entries in {:?}, by {:?}", catalog.apps().len(), began.elapsed(), store.engine());
    for (source, error) in &catalog.failed {
        println!("{source}: {error}");
    }
    let what = rest.join(" ");
    match &**verb {
        "list" => catalog.installed().flat_map(|app| &app.offers).filter(|it| it.installed.is_some()).for_each(print),
        "updates" => {
            let catalog = block_on(store.refresh());
            for (source, error) in &catalog.failed {
                println!("{source}: {error}");
            }
            let updates = store.updates();
            for update in &updates {
                let how = if update.together { "with the system" } else { "alone" };
                println!("{} {:?} to {:?}, {how}", update.offer, update.from, update.to);
            }
            let ids: Vec<_> = updates.into_iter().map(|update| update.offer).collect();
            for (id, why) in store.update_refusals(&ids) {
                println!("{id} is refused: {why}");
            }
        }
        "search" => {
            let (found, failed) = block_on(store.search(&what));
            println!("{failed:?}");
            for app in found.iter().take(8) {
                println!("{} ({}), {}", app.name, app.id, app.summary);
                app.offers.iter().for_each(print);
            }
        }
        _ => {
            let ids = rest.iter().map(|it| parse(it)).collect::<Option<Vec<_>>>().ok_or("no such source")?;
            let id = ids.first().ok_or("nothing named")?.clone();
            if let Some(why) = store.refusal(&id) {
                println!("refused beforehand: {why}");
            }
            // What the AUR has is not in the catalog.
            let found = if id.source == SourceId::Aur { block_on(store.search(&id.reference)).0 } else { Vec::new() };
            let listed = catalog.with_offer(&id).map(|(_, offer)| offer);
            let offer = listed.or_else(|| found.iter().flat_map(|app| &app.offers).find(|offer| offer.id == id));
            let offer = offer.ok_or("it is not listed")?;
            if verb == "install" {
                println!("an installation is {:?}", store.scope(&id));
            }
            if verb == "remove" {
                println!("a removal is {:?}", store.removal(offer));
            }
            let transaction = match verb.as_str() {
                "install" => store.install(offer),
                "remove" => store.remove(offer),
                "undo" => store.undo(offer),
                "update" => store.update(&ids),
                _ => return Err("there is no such verb".into()),
            };
            let result = follow(&transaction, answers);
            println!("{:?} did it: {result:?}, {:?}", transaction.engine(), transaction.outcome());
            println!("a commit waits to be pushed: {}", transaction.is_unpushed());
            let now = store.catalog();
            println!("on the machine: {:?}", now.with_offer(&id).and_then(|(_, offer)| offer.installed.as_ref()));
            result?;
        }
    }
    Ok(())
}

fn print(offer: &Offer) {
    println!("  {} {:?} {:?}", offer.id, offer.version, offer.installed);
}

fn parse(text: &str) -> Option<OfferId> {
    let (source, reference) = text.split_once(':')?;
    let source = match source.split_once('/') {
        Some(("flatpak", remote)) => SourceId::Flatpak(remote.into()),
        Some(("flatpak-system", remote)) => SourceId::Flatpak(RemoteId::new(remote, Reach::Machine)),
        None if source == "distro" => SourceId::Distro,
        None if source == "aur" => SourceId::Aur,
        _ => return None,
    };
    Some(OfferId { source, reference: reference.into() })
}

/// Who answers what a transaction asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answers {
    /// Nobody has to: nothing is real.
    Yes,
    /// Whoever sits at the terminal.
    Asked,
}

impl Answers {
    fn of(is_fake: bool, is_attended: bool) -> Result<Self, &'static str> {
        match (is_fake, is_attended) {
            (true, _) => Ok(Self::Yes),
            (false, true) => Ok(Self::Asked),
            (false, false) => Err("it changes this machine only from a terminal, where somebody reads what it asks"),
        }
    }

    fn to(self, question: &Question, said: &mut dyn BufRead, shown: &mut dyn Write) -> io::Result<bool> {
        show(question, shown)?;
        if self == Self::Yes {
            return Ok(true);
        }
        write!(shown, "Type yes to go on: ")?;
        shown.flush()?;
        let mut line = String::new();
        said.read_line(&mut line)?;
        Ok(line.trim() == "yes")
    }
}

/// Writes all that a question is about.
fn show(question: &Question, to: &mut dyn Write) -> io::Result<()> {
    match question {
        Question::Build(scripts) => {
            for script in scripts {
                for (name, text) in &script.files {
                    writeln!(to, "--- {}: {name}\n{text}", script.package)?;
                }
                for file in &script.not_text {
                    writeln!(to, "--- {}: {file}", script.package)?;
                }
                for name in &script.unreadable {
                    writeln!(to, "--- {}: {name} can not be shown", script.package)?;
                }
            }
        }
        Question::Built(packages) => {
            for package in packages {
                writeln!(to, "--- built: {} {}, {}, {}", package.package, package.version, package.file, package.hash)?;
                for item in &package.items {
                    writeln!(to, "--- {} ({})\nmode {}, owner {}", item.path, item.why, item.mode, item.owner)?;
                    writeln!(to, "{} bytes, SHA-256 {}", item.size, item.sha256)?;
                    if item.shown {
                        writeln!(to, "what is in it was shown before the build")?;
                    }
                    if let Some(files) = item.files {
                        writeln!(to, "{files} files")?;
                    }
                    if let Some(link) = &item.link {
                        writeln!(to, "a link to {link}")?;
                    }
                    if let Some(text) = &item.text {
                        writeln!(to, "{text}")?;
                    }
                }
            }
        }
    }
    Ok(())
}

fn follow(transaction: &Transaction, answers: Answers) -> Result<(), Box<dyn Error>> {
    let (mut last, began) = (None, Instant::now());
    let mut stops = std::env::var("CANCEL_AT").ok();
    loop {
        match transaction.events().recv_blocking()? {
            Event::Progress(progress) => {
                let done = progress.done.map(|done| (done * 10.) as u8);
                let now = (progress.phase, done, progress.item, progress.can_cancel);
                if last.as_ref() != Some(&now) {
                    println!("{:.1} {now:?}", began.elapsed().as_secs_f32());
                }
                let is_there = |stop: &str| {
                    stop == format!("{:?}", now.0)
                        || Some(stop) == now.2.as_deref()
                        || stop == format!("{:?} {:?}", now.0, now.1)
                };
                if now.3 && stops.as_deref().is_some_and(is_there) {
                    stops = None;
                    println!("{:?}: cancel accepted: {}", began.elapsed(), transaction.cancel());
                }
                last = Some(now);
            }
            Event::Question(id, question) => {
                let yes = answers.to(&question, &mut io::stdin().lock(), &mut io::stdout())?;
                println!("answered {}: {}", if yes { "yes" } else { "no" }, transaction.answer(id, yes));
            }
            Event::Ended(result) => {
                println!("{:.1} ended", began.elapsed().as_secs_f32());
                return Ok(result?);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

    use dwerg_store::{BuildScript, BuiltItem, BuiltPackage, NotText};

    use super::*;

    fn questions() -> [Question; 2] {
        let script = |package: &str| BuildScript {
            package: package.into(),
            files: vec![("PKGBUILD".into(), format!("{package} is built")), ("a.install".into(), "echo hook".into())],
            not_text: vec![NotText { name: "logo.png".into(), size: 7, sha256: "9be2".into() }],
            unreadable: Vec::new(),
        };
        let item = |path: &str, text: Option<&str>, files| BuiltItem {
            path: path.into(),
            why: "runs as root".into(),
            mode: "4755".into(),
            owner: "root:root (0:0)".into(),
            size: 9,
            sha256: "c2".into(),
            link: None,
            text: text.map(str::to_owned),
            files,
            shown: files.is_none(),
        };
        let package = BuiltPackage {
            package: "paint".into(),
            version: "9-1".into(),
            file: "paint-9-1-any.pkg.tar.zst".into(),
            hash: "sha256-of-paint".into(),
            items: vec![item("/usr/bin/paint", None, None), item("/etc/paint.d/", Some("one\ntwo"), Some(42))],
        };
        [Question::Build(vec![script("lib"), script("app")]), Question::Built(vec![package])]
    }

    #[test]
    fn a_real_machine_is_changed_only_while_somebody_is_there() {
        assert_eq!(Answers::of(true, false), Ok(Answers::Yes));
        assert_eq!(Answers::of(false, true), Ok(Answers::Asked));
        assert!(Answers::of(false, false).is_err());
    }

    #[test]
    fn every_question_is_shown_whole_and_only_a_yes_to_it_is_one() {
        let [build, built] = questions();
        let whole = [
            (&build, &["lib is built", "app is built", "echo hook", "logo.png is not text", "9be2"][..]),
            (
                &built,
                &[
                    "paint-9-1-any",
                    "sha256-of-paint",
                    "/usr/bin/paint",
                    "was shown before",
                    "c2",
                    "/etc/paint.d/",
                    "42 files",
                    "two",
                ],
            ),
        ];
        for (question, parts) in whole {
            for (typed, expected) in [("yes\n", true), ("\n", false), ("y\n", false), ("no\n", false), ("", false)] {
                let mut shown = Vec::new();
                assert_eq!(
                    Answers::Asked.to(question, &mut typed.as_bytes(), &mut shown).unwrap(),
                    expected,
                    "{typed:?}"
                );
                let shown = String::from_utf8(shown).unwrap();
                assert!(parts.iter().all(|part| shown.contains(part)), "{shown}");
            }
        }
        // One line is the answer to one question.
        let mut typed = &b"yes\n"[..];
        assert!(Answers::Asked.to(&build, &mut typed, &mut Vec::new()).unwrap());
        assert!(!Answers::Asked.to(&built, &mut typed, &mut Vec::new()).unwrap());
    }
}
