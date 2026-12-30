//! The package managers themselves. Flatpak installs into the installation that has the remote: that of the user needs nobody's
//! leave, and for that of the machine Flatpak asks polkit itself. The distribution's packages are changed by a helper that
//! polkit gives the rights, and a package of the AUR is built as the user before that.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use fspec_gate::Unseen;

use crate::{
    BuiltPackage, Engine, Environment, Error, Job, Offer, OfferId, Phase, Progress, Question, Reach, Record, RemoteId,
    SourceId,
    environment::tail,
    helper::{self, Told},
    program::{self, End},
    sources::{
        alpm::{Alpm, is_name},
        aur::Aur,
        flatpak::{is_whole, is_word, option},
    },
    transaction::{Step, Thing},
    web,
};

/// The engine that changes the machine and writes nothing down.
pub struct Direct {
    pub(crate) environment: Arc<Environment>,
    pub(crate) alpm: Arc<Alpm>,
    pub(crate) aur: Arc<Aur>,
}

impl Direct {
    /// That of a machine.
    pub fn new(environment: Arc<Environment>, alpm: Arc<Alpm>, aur: Arc<Aur>) -> Self {
        Self { environment, alpm, aur }
    }

    /// Has the helper do something to the packages of the distribution.
    pub(crate) fn helper(&self, job: &Job, offer: Option<&OfferId>, verb: &str, things: &[&str]) -> Result<(), Error> {
        self.tell_helper(job, offer, verb, things, None)
    }

    /// Has it install packages that were built, once the user has said yes to what of them the gate asks about.
    pub(crate) fn install_built(
        &self,
        job: &Job,
        offer: Option<&OfferId>,
        files: &[&str],
        told: &Told,
    ) -> Result<(), Error> {
        let told = serde_json::to_string(told).map_err(|error| Error::failed("dwerg-store", error))?;
        self.tell_helper(job, offer, "install-files", files, Some(format!("{}{told}", helper::BUILT_FROM)))
    }

    fn tell_helper(
        &self,
        job: &Job,
        offer: Option<&OfferId>,
        verb: &str,
        things: &[&str],
        mut told: Option<String>,
    ) -> Result<(), Error> {
        let has_files = told.is_some();
        let mut refused = None;
        let mut command = match &self.environment.elevate {
            Some(elevate) => {
                let mut command = self.environment.command(elevate)?;
                // It would ask on a terminal that nobody looks at.
                command.arg("--disable-internal-agent").arg(&self.environment.helper);
                command
            }
            None => {
                let mut command = std::process::Command::new(&self.environment.helper);
                command.env("PATH", &self.environment.path);
                command
            }
        };
        command.arg(verb).args(things);
        let tell = |phase, done, item: Option<&str>, can_cancel| {
            let item = item.map(str::to_owned);
            job.tell(Progress { offer: offer.cloned(), phase, done, item, can_cancel });
        };
        // While the user is asked, saying no there is the way out: the agent can not be told.
        tell(Phase::Authorizing, None, None, false);
        let mut reading = Pacman::default();
        let status = program::run(job, "pacman", command, End::Word, self.environment.silence, |line| {
            // Once it changes something, a line can be one of a package that it installs.
            if let Some(unseen) = line.strip_prefix(helper::ASKS_ABOUT).filter(|_| has_files && !reading.commits) {
                return Some(agreed(job, unseen).unwrap_or_else(|error| {
                    refused = Some(error);
                    helper::CANCEL.to_owned()
                }));
            }
            if let Some((name, step)) = changed(line) {
                job.touches(Thing::Package(name.to_owned()), step, true);
            }
            if let Some((phase, done, item)) = reading.read(line) {
                let can_cancel = !reading.commits && matches!(phase, Phase::Preparing | Phase::Downloading);
                tell(phase, done, item.as_deref(), can_cancel);
            }
            told.take_if(|_| line == helper::READY)
        })?;
        match status.code() {
            Some(0) => Ok(()),
            _ if refused.is_some() => refused.map_or(Ok(()), Err),
            // Those of pkexec: no to the question, and nobody there who could ask it.
            Some(126 | 127) if !reading.began => Err(Error::Denied),
            _ => Err(reading.error()),
        }
    }

    fn flatpak(&self, job: &Job, offer: &OfferId, verb: &str, reach: Reach, things: &[&str]) -> Result<(), Error> {
        job.check()?;
        let mut command = self.environment.command("flatpak")?;
        command.args([verb, "-y", option(reach)]).args(things);
        let removes = verb == "uninstall";
        let step = match verb {
            "install" => Step::Comes,
            "uninstall" => Step::Goes,
            _ => Step::Moves,
        };
        let remote = things.iter().find(|thing| !is_whole(thing)).map(|remote| (*remote).to_owned());
        let of = |reference: String, remote| Thing::Flatpak { reach, remote, reference };
        let asked: Vec<_> =
            things.iter().filter(|thing| is_whole(thing)).map(|it| of((*it).into(), remote.clone())).collect();
        let tell = |phase, done| {
            let item = Some(offer.name().to_owned());
            // Flatpak changes a thing whole or not at all, so it can end at any time.
            job.tell(Progress { offer: Some(offer.clone()), phase, done, item, can_cancel: !removes });
        };
        tell(if removes { Phase::Removing } else { Phase::Preparing }, None);
        let (mut said, mut most, mut along) = (Vec::new(), -1., Vec::new());
        let status = program::run(job, "flatpak", command, End::Signal, self.environment.silence, |line| {
            match share(line) {
                // It finds out what there is to fetch while it does, and its number goes back then.
                Some(done) if done > most => {
                    most = done;
                    tell(if removes { Phase::Removing } else { Phase::Downloading }, Some(done));
                }
                Some(_) => {}
                None => {
                    if let Some(row) = row(line) {
                        let arch = row.arch.unwrap_or(&self.environment.arch);
                        let place = format!("{}/{arch}/{}", row.id, row.branch);
                        // Only what was asked for is an app. What comes or goes along is a runtime or an extension.
                        if !things.iter().any(|thing| thing.strip_prefix("app/") == Some(&*place)) {
                            along.push((of(format!("runtime/{place}"), row.remote.map(str::to_owned)), row.step));
                        }
                    }
                    said.push(line.to_owned());
                }
            }
            None
        });
        let result =
            status.and_then(
                |status| {
                    if status.success() { Ok(()) } else { Err(flatpak_error(&said.join("\n"), offer.name())) }
                },
            );
        // It says before what it is about to do. If it does not get to all of that, or finds a part of it done, then what is
        // there can be somebody else's work.
        let is_left_out = |line: &String| SKIPS.iter().any(|skips| line.contains(skips));
        let is_certain = result.is_ok() && !said.iter().any(is_left_out);
        for (thing, step) in along {
            job.touches(thing, step, is_certain);
        }
        if result != Err(Error::Denied) {
            asked.into_iter().for_each(|thing| job.touches(thing, step, is_certain));
        }
        result
    }

    /// Removes exactly what a transaction installed.
    fn take_back(&self, job: &Job, offer: &Offer, record: &Record) -> Result<(), Error> {
        let (flatpaks, packages): (Vec<_>, Vec<_>) = record.came().partition(|id| remote_of(id).is_some());
        if !packages.is_empty() {
            let names = packages.into_iter().map(checked).collect::<Result<Vec<_>, _>>()?;
            self.helper(job, Some(&offer.id), "take-back", &names)?;
        }
        let (apps, runtimes): (Vec<_>, Vec<_>) = flatpaks.into_iter().partition(|id| id.reference.starts_with("app/"));
        for id in apps {
            self.flatpak(job, id, "uninstall", id.source.reach(), &[checked(id)?])?;
        }
        for reach in [Reach::User, Reach::Machine] {
            let runtimes: Vec<_> = runtimes.iter().copied().filter(|id| id.source.reach() == reach).collect();
            let Some(first) = runtimes.first() else { continue };
            // Another app can have been installed since that runs in one of them.
            let used = self.environment.ask("flatpak", &["list", "--app", "--columns=runtime"])?;
            let is_used = |id: &&OfferId| used.lines().any(|used| id.reference.ends_with(&format!("/{}", used.trim())));
            if runtimes.iter().any(is_used) {
                continue;
            }
            let references = runtimes.iter().map(|id| checked(id)).collect::<Result<Vec<_>, _>>()?;
            self.flatpak(job, first, "uninstall", reach, &references)?;
        }
        Ok(())
    }

    /// Installs exactly what a transaction removed, or nothing.
    fn bring_back(&self, job: &Job, offer: &Offer, record: &Record) -> Result<(), Error> {
        let gone = |id: &OfferId, was: Option<&str>| {
            let was = was.unwrap_or("that was there");
            Error::Unsupported(format!("{} can not be undone: version {was} can not be had any more", id.name()))
        };
        let own = self.alpm.own()?;
        let (mut needed, mut asked, mut built, mut flatpaks) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for (id, was) in record.went() {
            let reference = checked(id)?;
            match &id.source {
                SourceId::Distro => {
                    let there = own.get(reference).map(|package| &package.version);
                    if there.is_none() || there != was.version.as_ref() {
                        return Err(gone(id, was.version.as_deref()));
                    }
                    if was.needed { needed.push(reference) } else { asked.push(reference) }
                }
                SourceId::Aur => {
                    let there = self.aur.info(&[reference])?.into_iter().next().map(|info| info.version);
                    if there.is_none() || there != was.version {
                        return Err(gone(id, was.version.as_deref()));
                    }
                    built.push(id);
                }
                SourceId::Flatpak(remote) => {
                    // A list of Flatpak has the first part of a commit, and this all of it.
                    let arguments = ["remote-info", option(remote.reach), "--show-commit", &remote.name, reference];
                    let there = self.environment.fetch("flatpak", &arguments)?;
                    let was = was.commit.as_deref().filter(|was| there.trim().starts_with(was));
                    was.ok_or_else(|| gone(id, None))?;
                    flatpaks.push((id, remote));
                }
            }
        }
        if !needed.is_empty() {
            self.helper(job, Some(&offer.id), "install-needed", &needed)?;
        }
        if !asked.is_empty() {
            self.helper(job, Some(&offer.id), "install", &asked)?;
        }
        if !built.is_empty() {
            self.build(job, &built)?;
        }
        // What an app runs in comes before it.
        flatpaks.sort_by_key(|(id, _)| id.reference.starts_with("app/"));
        for (id, remote) in flatpaks {
            self.flatpak(job, id, "install", remote.reach, &[&remote.name, checked(id)?])?;
        }
        Ok(())
    }
}

/// What an offer is called in an argument, once it is sure that it is no option and no path.
pub(crate) fn checked(offer: &OfferId) -> Result<&str, Error> {
    let fits = match &offer.source {
        SourceId::Distro | SourceId::Aur => is_name(&offer.reference),
        SourceId::Flatpak(remote) => is_word(&remote.name) && is_whole(&offer.reference),
    };
    if fits { Ok(&offer.reference) } else { Err(Error::NotFound(offer.reference.clone())) }
}

fn remote_of(offer: &OfferId) -> Option<&RemoteId> {
    match &offer.source {
        SourceId::Flatpak(remote) => Some(remote),
        SourceId::Distro | SourceId::Aur => None,
    }
}

/// Shows the user what the gate asks about, and returns the word for a yes to exactly that.
fn agreed(job: &Job, unseen: &str) -> Result<String, Error> {
    let unseen: Vec<Unseen> = serde_json::from_str(unseen).map_err(|error| Error::failed("dwerg-store", error))?;
    job.ask(Question::Built(unseen.iter().map(BuiltPackage::of).collect()))?;
    let ids = unseen.iter().map(Unseen::id).collect::<Result<Vec<_>, _>>();
    let ids = ids.map_err(|error| Error::failed("dwerg-store", error))?;
    Ok(format!("{}{}", helper::YES_TO, ids.join(" ")))
}

impl Engine for Direct {
    fn tells_what_it_changes(&self) -> bool {
        true
    }

    fn install(&self, job: &Job, offer: &Offer) -> Result<(), Error> {
        let reference = checked(&offer.id)?;
        match &offer.id.source {
            SourceId::Distro => self.helper(job, Some(&offer.id), "install", &[reference]),
            SourceId::Flatpak(remote) => {
                self.flatpak(job, &offer.id, "install", remote.reach, &[&remote.name, reference])
            }
            SourceId::Aur => self.build(job, &[&offer.id]),
        }
    }

    fn remove(&self, job: &Job, offer: &Offer) -> Result<(), Error> {
        let reference = checked(&offer.id)?;
        match &offer.id.source {
            SourceId::Distro | SourceId::Aur => self.helper(job, Some(&offer.id), "remove", &[reference]),
            SourceId::Flatpak(remote) => self.flatpak(job, &offer.id, "uninstall", remote.reach, &[reference]),
        }
    }

    fn undo(&self, job: &Job, offer: &Offer, record: &Record) -> Result<(), Error> {
        match (record.came().next(), record.went().next()) {
            (Some(_), None) => self.take_back(job, offer, record),
            (None, Some(_)) => self.bring_back(job, offer, record),
            _ => Err(Error::Unsupported(format!("{} can not be undone: it replaced something", offer.id.name()))),
        }
    }

    fn update(&self, job: &Job, offers: &[Offer]) -> Result<(), Error> {
        for offer in offers {
            checked(&offer.id)?;
        }
        if offers.iter().any(|offer| offer.id.source == SourceId::Distro) {
            job.moves_lists();
            self.helper(job, None, "upgrade", &[])?;
            job.changed();
        }
        for id in offers.iter().map(|offer| &offer.id).filter(|id| remote_of(id).is_some()) {
            self.flatpak(job, id, "update", id.source.reach(), &[&id.reference])?;
            job.changed();
        }
        let of_aur: Vec<_> = offers.iter().map(|offer| &offer.id).filter(|id| id.source == SourceId::Aur).collect();
        // After the others, as they are built against those.
        if of_aur.is_empty() { Ok(()) } else { self.build(job, &of_aur) }
    }
}

/// The package that a line of pacman is about, and what it does to it. One that it puts back as it was is not changed.
fn changed(line: &str) -> Option<(&str, Step)> {
    let verbs = [
        ("installing ", Step::Comes),
        ("upgrading ", Step::Moves),
        ("downgrading ", Step::Moves),
        ("removing ", Step::Goes),
    ];
    let line = line.strip_suffix("...")?;
    verbs.into_iter().find_map(|(verb, step)| Some((line.strip_prefix(verb)?, step)))
}

/// How far it is: what it does, how much of that is done, and to what.
type Reading = (Phase, Option<f64>, Option<String>);

/// What pacman has said until now.
#[derive(Default)]
struct Pacman {
    began: bool,
    /// Whether it is past the point of no return. What it says of downloads from there on is of its second look at them.
    commits: bool,
    said: Vec<String>,
    packages: usize,
    fetched: usize,
    changed: usize,
    /// What it does to the packages, which its hooks are still a part of.
    phase: Option<Phase>,
}

impl Pacman {
    /// What a line means for how far it is.
    fn read(&mut self, line: &str) -> Option<Reading> {
        self.said.push(web::hosts_only(line));
        let part = |number: usize, of: usize| (of > 0).then(|| (number as f64 / of as f64).min(1.));
        if line == helper::ASKS {
            self.commits = true;
            // It looks at what it fetched, and can not be ended any more.
            return Some((Phase::Preparing, None, None));
        }
        if line == helper::READY {
            self.began = true;
            return Some((Phase::Preparing, None, None));
        }
        if let Some(rest) = line.strip_prefix("Package (") {
            self.packages = rest.split(')').next()?.parse().ok()?;
            return None;
        }
        if let Some(name) = line.strip_suffix(" downloading...") {
            if self.commits {
                return None;
            }
            let name = name.trim();
            // The lists of the repositories come before anybody knows how many packages there are.
            let done = part(self.fetched, self.packages);
            self.fetched += usize::from(self.packages > 0);
            return Some((Phase::Downloading, done, Some(name.into())));
        }
        let verbs = [
            ("installing ", Phase::Installing),
            ("upgrading ", Phase::Installing),
            ("reinstalling ", Phase::Installing),
            ("downgrading ", Phase::Installing),
            ("removing ", Phase::Removing),
        ];
        for (verb, phase) in verbs {
            if let Some(name) = line.strip_prefix(verb).and_then(|line| line.strip_suffix("...")) {
                let done = part(self.changed, self.packages);
                self.changed += 1;
                self.phase = Some(phase);
                return Some((phase, done, Some(name.into())));
            }
        }
        line.starts_with(":: Running post-transaction hooks").then_some((self.phase?, Some(1.), None))
    }

    fn error(&self) -> Error {
        let has = |text: &str| self.said.iter().any(|line| line.contains(text));
        let lines = |keep: &dyn Fn(&str) -> bool| {
            let lines = self.said.iter().map(|line| line.trim_start_matches(":: ")).filter(|line| keep(line));
            lines.take(6).collect::<Vec<_>>().join("\n")
        };
        if let Some(why) =
            self.said.iter().find_map(|line| line.strip_prefix(helper::REFUSED)).filter(|_| !self.commits)
        {
            return Error::Unsupported(why.to_owned());
        }
        if has("unable to lock database") {
            return Error::Busy;
        }
        if let Some(name) = self.said.iter().find_map(|line| line.split_once("target not found: ")) {
            return Error::NotFound(name.1.trim().into());
        }
        if has("failed to retrieve some files") || has("failed to synchronize all databases") {
            // The mirror answers, and has a newer one by now.
            let is_gone = self.said.iter().any(|line| line.contains("failed retrieving file") && line.contains("404"));
            let first = self.said.iter().find(|line| line.contains("failed retrieving file"));
            return if is_gone { Error::Stale } else { Error::Offline(first.cloned().unwrap_or_default()) };
        }
        if has("could not satisfy dependencies") {
            return Error::Conflict(lines(&|line| {
                line.contains(" breaks dependency ") || line.contains("unable to satisfy")
            }));
        }
        if has("conflicting packages detected") || has("are in conflict") {
            return Error::Conflict(lines(&|line| line.contains("are in conflict")));
        }
        if has("exists in filesystem") {
            return Error::Conflict(lines(&|line| line.contains("exists in filesystem")));
        }
        if has("not enough free disk space") || has("No space left on device") {
            return Error::NoSpace;
        }
        Error::failed("pacman", tail(&self.said.join("\n")))
    }
}

/// How much of all is there, by a line like `Installing 2/3… ████  43%  1.2 MB/s`.
fn share(line: &str) -> Option<f64> {
    let rest = ["Installing", "Updating", "Uninstalling"].iter().find_map(|verb| line.strip_prefix(verb))?;
    let (number, of) = match rest.strip_prefix(' ') {
        Some(counted) => {
            let (number, rest) = counted.split_once('/')?;
            let of = rest.split(|c: char| !c.is_ascii_digit()).next()?;
            (number.parse::<u32>().ok()?, of.parse::<u32>().ok()?)
        }
        None if rest.starts_with('…') => (1, 1),
        None => return None,
    };
    let percent = line.split_whitespace().rev().find_map(|word| word.strip_suffix('%')?.parse::<u32>().ok());
    let done = f64::from(percent.unwrap_or(0).min(100)) / 100.;
    (number >= 1 && of >= number).then(|| (f64::from(number - 1) + done) / f64::from(of))
}

/// What Flatpak says when it leaves something as it is.
const SKIPS: [&str; 4] = ["already installed", "was skipped", "Skipping: ", "Nothing to do"];

/// A row of the table of what Flatpak is about to do.
#[derive(Debug, PartialEq)]
struct Row<'a> {
    id: &'a str,
    /// Without it, it is that of the machine.
    arch: Option<&'a str>,
    branch: &'a str,
    step: Step,
    /// A removal has none.
    remote: Option<&'a str>,
}

/// Reads one: a number, an id, an architecture if one of the rows has another than the machine, a branch, a letter for what
/// it does, and a remote.
fn row(line: &str) -> Option<Row<'_>> {
    let mut cells = line.split('\t').map(str::trim).filter(|cell| !cell.is_empty());
    cells.next()?.strip_suffix('.')?.parse::<u32>().ok()?;
    let cells: Vec<_> = cells.skip_while(|cell| !cell.contains('.')).collect();
    let step = |at: usize| match *cells.get(at)? {
        "i" => Some(Step::Comes),
        "u" => Some(Step::Moves),
        "r" => Some(Step::Goes),
        _ => None,
    };
    // Where a branch or a remote has the name of such a letter, nobody can say which it is.
    let (arch, at, step) = match (step(2), step(3)) {
        (Some(step), None) => (None, 2, step),
        (None, Some(step)) => (Some(cells[1]), 3, step),
        _ => return None,
    };
    let (id, branch, remote) = (cells[0], cells[at - 1], cells.get(at + 1).copied());
    let fits = [Some(id), arch, Some(branch), remote].into_iter().flatten().all(is_word);
    fits.then_some(Row { id, arch, branch, step, remote })
}

fn flatpak_error(said: &str, reference: &str) -> Error {
    let has = |texts: &[&str]| texts.iter().any(|text| said.contains(text));
    if has(&["Nothing matches", "No remote refs found", "is not installed", "not found in remote"]) {
        Error::NotFound(reference.into())
    } else if has(&["not allowed for user", "Not authorized", "Permission denied"]) {
        Error::Denied
    } else if has(&["No space left", "enough disk space"]) {
        Error::NoSpace
    } else if has(&[
        "resolve host",
        "Could not connect",
        "Couldn't connect",
        "Timeout was reached",
        "Unable to load summary",
    ]) {
        Error::Offline(tail(said))
    } else {
        Error::failed("flatpak", tail(said))
    }
}

/// The package that a file of makepkg says it has, which is a tar that is not packed: the name before the version, the release
/// and the architecture. Whether it is that one the gate finds out.
pub(crate) fn package_of(file: &Path) -> Option<&str> {
    let mut parts = file.file_name()?.to_str()?.strip_suffix(".pkg.tar")?.rsplitn(4, '-');
    let (arch, release, version) = (parts.next()?, parts.next()?, parts.next()?);
    let is_plain = |text: &str, more: &[u8]| {
        !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || more.contains(&byte))
    };
    let fits = is_plain(arch, b"_") && is_plain(release, b".") && is_plain(version, b"._+:~^@");
    parts.next().filter(|name| fits && is_name(name))
}

/// The folder in which packages of the AUR are built, each transaction in one of its own.
pub(crate) fn workshop(environment: &Environment) -> PathBuf {
    environment.cache.join("aur")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(said: &str) -> (Pacman, Vec<Reading>) {
        let mut pacman = Pacman::default();
        let told = said.lines().filter_map(|line| pacman.read(line)).collect();
        (pacman, told)
    }

    #[test]
    fn what_pacman_says_becomes_how_far_it_is() {
        let said = "ready\nresolving dependencies...\n\nPackage (2)   New Version\n\n:: Retrieving packages...\n \
                    tree-2.3.2-1-x86_64 downloading...\n cowsay-3.8.4-1-any downloading...\n:: Processing package changes...\n\
                    installing tree...\ninstalling cowsay...\n:: Running post-transaction hooks...";
        let told = read(said).1;
        let item = |name: &str| Some(name.to_owned());
        assert_eq!(
            told,
            [
                (Phase::Preparing, None, None),
                (Phase::Downloading, Some(0.), item("tree-2.3.2-1-x86_64")),
                (Phase::Downloading, Some(0.5), item("cowsay-3.8.4-1-any")),
                (Phase::Installing, Some(0.), item("tree")),
                (Phase::Installing, Some(0.5), item("cowsay")),
                (Phase::Installing, Some(1.), None),
            ]
        );
        let said = "ready\ncommit?\n core downloading...\nPackage (1)  New Version\ninstalling tree...";
        let phases: Vec<_> = read(said).1.into_iter().map(|step| step.0).collect();
        assert_eq!(phases, [Phase::Preparing, Phase::Preparing, Phase::Installing], "nothing is fetched twice");
        let said = "ready\nPackage (1)  Old Version\n:: Processing package changes...\nremoving tree...\n\
                    :: Running post-transaction hooks...";
        let removing = [
            (Phase::Preparing, None, None),
            (Phase::Removing, Some(0.), item("tree")),
            (Phase::Removing, Some(1.), None),
        ];
        assert_eq!(read(said).1, removing);
    }

    #[test]
    fn what_went_wrong_leaves_out_what_did_not() {
        let said = "9.\torg.gnome.Platform\t51\n10.\torg.a.B\tstable\nerror: Failed to install org.a.B: no\n";
        assert_eq!(tail(said), "error: Failed to install org.a.B: no");
        assert_eq!(tail("one\n\ntwo\n"), "one\ntwo");
    }

    #[test]
    fn what_pacman_says_becomes_a_kind_of_error() {
        let error = |said: &str| read(said).0.error();
        assert_eq!(error("error: failed to init transaction (unable to lock database)"), Error::Busy);
        assert_eq!(error("error: target not found: nosuchpkg"), Error::NotFound("nosuchpkg".into()));
        let file = "error: failed retrieving file 'a.pkg.tar.zst' from mirror :";
        let end = "error: failed to commit transaction (failed to retrieve some files)";
        assert_eq!(error(&format!("{file} The requested URL returned error: 404\n{end}")), Error::Stale);
        assert!(matches!(error(&format!("{file} Could not connect to server\n{end}")), Error::Offline(_)));
        let needed = ":: removing glibc breaks dependency 'glibc' required by zstd";
        let said = format!("error: failed to prepare transaction (could not satisfy dependencies)\n{needed}");
        assert_eq!(error(&said), Error::Conflict(needed[3..].into()));
        assert!(matches!(error("something else"), Error::Failed { .. }));
    }

    #[test]
    fn the_share_is_that_of_the_whole_download() {
        assert_eq!(share("Installing 1/10… ██▌                     50%  168.4 kB/s"), Some(0.05));
        assert_eq!(share("Installing 2/2…"), Some(0.5));
        assert_eq!(share("Updating… ████ 100%  2 MB/s"), Some(1.));
        assert_eq!((share("Installation complete."), share("Looking for matches…")), (None, None));
    }

    #[test]
    fn what_pacman_says_of_a_mirror_is_its_host() {
        let mut pacman = Pacman::default();
        pacman.read("error: failed retrieving file 'a.db' from https://user:hunter2@host.example/repo?token=x9y : 403");
        pacman.read("error: failed to synchronize all databases (no)");
        let error = pacman.error();
        let said = format!("{error} {error:?}");
        assert!(said.contains("host.example"), "{said}");
        assert!(!["user", "hunter2", "token", "x9y"].iter().any(|secret| said.contains(secret)), "{said}");
    }

    #[test]
    fn a_row_of_flatpak_says_what_comes() {
        let paint = Row { id: "org.a.B", arch: None, branch: "stable", step: Step::Comes, remote: Some("flathub") };
        assert_eq!(row(" 1.\t \torg.a.B\tstable\ti\tflathub\t< 3.0 MB"), Some(paint));
        let other = Row { id: "org.a.C", arch: Some("i386"), branch: "51", step: Step::Moves, remote: Some("corp") };
        assert_eq!(row("12.\t \torg.a.C\ti386\t51\tu\tcorp\t< 3.0 MB (partial)"), Some(other));
        let gone = Row { id: "org.a.C", arch: None, branch: "51", step: Step::Goes, remote: None };
        assert_eq!(row(" 2.\t \torg.a.C\t51\tr"), Some(gone));
        for none in [
            "",
            "Looking for matches…",
            "\tID\tBranch\tOp",
            "1. org.a.B stable",
            "9.\torg.a.B\tstable",
            "x.\torg.a.B\tstable\ti\tflathub",
            "1.\torg.a.B\tstable\ti\tu\t< 3.0 MB",
            "1.\torg.a.B\t--system\ti\tflathub",
        ] {
            assert_eq!(row(none), None, "{none:?}");
        }
    }

    #[test]
    fn a_file_of_makepkg_says_which_package_it_is() {
        let of = |name: &str| package_of(Path::new(name)).map(str::to_owned);
        assert_eq!(of("/a/yay-bin-12.5.0-1-x86_64.pkg.tar").as_deref(), Some("yay-bin"));
        assert_eq!(of("foo-debug-1:1-1-any.pkg.tar").as_deref(), Some("foo-debug"));
        assert_eq!(of("foo-1-1-any.pkg.tar").as_deref(), Some("foo"));
        for none in [
            "notes.txt",
            "-a-b-c.pkg.tar",
            "foo-1-1-any.pkg.tar.zst",
            "foo-1-1-any.pkg.tar.sig",
            "foo-1-1-any.pkg.tar.",
            "foo-1-1-any.pkg.tarzst",
            "foo-1\n-1-any.pkg.tar",
            "foo-1-1-a b.pkg.tar",
            "foo--1-any.pkg.tar",
        ] {
            assert_eq!(of(none), None, "{none:?}");
        }
    }
}
