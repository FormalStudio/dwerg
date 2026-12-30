//! Packages of the AUR: what they need, their scripts for the user to read, and then the build, as the user.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, DirBuilder, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::DirBuilderExt,
    path::{Component, Path, PathBuf},
    time::SystemTime,
};

use crate::{
    BuildScript, Error, Job, OfferId, Phase, Progress, Question,
    archive::{self, Limits},
    engine::direct::{Direct, package_of, workshop},
    environment::tail,
    program::{self, End},
    sources::{
        alpm::{Package, Repositories, without_version},
        aur::Info,
    },
};

/// The largest file of a script that is shown whole.
const SHOWN: usize = 512 << 10;

/// What has to be done for some packages.
#[derive(Debug, Default)]
struct Plan {
    /// Packages of the repositories that have to be there first.
    needed: BTreeSet<String>,
    /// What is built, in this order.
    built: Vec<Info>,
}

/// How large a snapshot may be. It has scripts, patches and pictures, and no sources.
const LIMITS: Limits = Limits { bytes: 256 << 20, entries: 10_000, entry: 64 << 20 };

/// The folder of one transaction, which goes with it.
struct Workshop(PathBuf);

impl Workshop {
    fn new(all: &Path) -> io::Result<Self> {
        // Only one transaction runs at a time for a user, so whatever is there is from one that died.
        for left in all.join("work").read_dir().into_iter().flatten().flatten() {
            fs::remove_dir_all(left.path())?;
        }
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |since| since.as_nanos());
        let folder = all.join("work").join(format!("{}-{now}", std::process::id()));
        DirBuilder::new().recursive(true).mode(0o700).create(folder.parent().unwrap_or(all))?;
        DirBuilder::new().mode(0o700).create(&folder)?;
        Ok(Self(folder))
    }
}

impl Drop for Workshop {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Direct {
    /// Builds packages and installs them.
    pub(crate) fn build(&self, job: &Job, offers: &[&OfferId]) -> Result<(), Error> {
        if self.environment.is_root {
            // Whatever a stranger wrote into a script would be root as well.
            return Err(Error::Unsupported("packages of the AUR are never built as root".into()));
        }
        let only = offers.first().filter(|_| offers.len() == 1).copied();
        let tell = |phase, item: Option<&str>| {
            let item = item.map(str::to_owned);
            job.tell(Progress { offer: only.cloned(), phase, done: None, item, can_cancel: true });
        };
        tell(Phase::Preparing, None);
        let wanted: Vec<_> = offers.iter().map(|offer| &*offer.reference).collect();
        let (plan, local) = self.plan(job, &wanted)?;
        // Several packages can come from one script.
        let mut bases: Vec<(&str, Vec<&Info>)> = Vec::new();
        for info in &plan.built {
            match bases.iter_mut().find(|(base, _)| *base == info.package_base) {
                Some((_, infos)) => infos.push(info),
                None => bases.push((&info.package_base, vec![info])),
            }
        }
        let all = workshop(&self.environment);
        let workshop = Workshop::new(&all).map_err(|error| Error::failed("AUR", error))?;
        let mut scripts = Vec::new();
        for (base, _) in &bases {
            job.check()?;
            tell(Phase::Downloading, Some(base));
            scripts.push(unpack(&self.aur.snapshot(base)?, base, &workshop.0.join(base))?);
        }
        if let Some(refusal) = scripts.iter().find_map(BuildScript::refusal) {
            return Err(refusal);
        }
        job.ask(Question::Build(scripts))?;
        // Before any of them is there, as one that is there and not known to be of the AUR is never updated.
        self.aur.remember(plan.built.clone(), true)?;
        if !plan.needed.is_empty() {
            let needed: Vec<_> = plan.needed.iter().map(String::as_str).collect();
            self.helper(job, only, "install-needed", &needed)?;
            job.changed();
        }
        for (base, infos) in bases {
            job.check()?;
            tell(Phase::Building, Some(base));
            let files = self.make(job, base, &workshop.0.join(base), &all)?;
            let (mut asked, mut besides) = (Vec::new(), Vec::new());
            for info in infos {
                let file = made(&files, &info.name)?;
                // One that is there already keeps the reason that it is there for.
                let is_there = local.iter().any(|package| package.name == info.name);
                if is_there || wanted.contains(&&*info.name) { asked.push(file) } else { besides.push(file) }
            }
            job.check()?;
            if !besides.is_empty() {
                self.helper(job, only, "install-needed-files", &besides)?;
                job.changed();
            }
            if !asked.is_empty() {
                self.helper(job, only, "install-files", &asked)?;
                job.changed();
            }
        }
        Ok(())
    }

    fn plan(&self, job: &Job, wanted: &[&str]) -> Result<(Plan, Vec<Package>), Error> {
        let repositories = self.alpm.repositories()?;
        let local = self.alpm.local()?;
        let is_there = |need: &str| local.iter().any(|package| package.satisfies(need));
        let mut known: BTreeMap<String, Info> = BTreeMap::new();
        let mut ask: BTreeSet<String> = wanted.iter().map(|&name| name.to_owned()).collect();
        while !ask.is_empty() {
            job.check()?;
            let names: Vec<_> = ask.iter().map(String::as_str).collect();
            let found = self.aur.info(&names)?;
            if let Some(missing) = names.iter().find(|name| !found.iter().any(|info| info.name == **name)) {
                return Err(Error::NotFound((*missing).to_owned()));
            }
            ask.clear();
            for info in &found {
                let needs = info.depends.iter().chain(&info.make_depends);
                let open = needs.filter(|need| !is_there(need) && repositories.providing(need).is_none());
                ask.extend(open.map(|need| without_version(need).to_owned()));
            }
            known.extend(found.into_iter().map(|info| (info.name.clone(), info)));
            ask.retain(|name| !known.contains_key(name));
        }
        let mut plan = order(wanted, &known, &local, &repositories)?;
        // It has what every script takes for granted.
        if !is_there("base-devel") && repositories.get("base-devel").is_some() {
            plan.needed.insert("base-devel".into());
        }
        Ok((plan, local))
    }

    /// Runs a script, and returns the files of the packages that it made.
    fn make(&self, job: &Job, base: &str, folder: &Path, all: &Path) -> Result<Vec<String>, Error> {
        let failed = |error: io::Error| Error::failed("makepkg", error);
        let made = folder.join("made");
        fs::create_dir_all(&made).map_err(failed)?;
        fs::create_dir_all(folder.join("sources")).map_err(failed)?;
        // It is what is left of a build that failed.
        let log = all.join(format!("{base}.log"));
        let mut write = OpenOptions::new().create(true).write(true).truncate(true).open(&log).map_err(failed)?;
        let mut command = self.environment.command("makepkg")?;
        command.args(["--noconfirm", "--nocheck", "--nocolor", "--force"]).current_dir(script_folder(folder));
        command.env("PKGDEST", &made).env("SRCDEST", folder.join("sources")).env("BUILDDIR", folder.join("build"));
        command.env("SRCPKGDEST", &made).env("LOGDEST", folder).env("PKGEXT", ".pkg.tar.zst");
        let mut said = Vec::new();
        let status = program::run(job, "makepkg", command, End::Kill, self.environment.silence_of_a_build(), |line| {
            let _ = writeln!(write, "{line}");
            if line.starts_with("==> ERROR") {
                said.push(line.to_owned());
            }
        })?;
        if !status.success() {
            tracing::warn!("{base}: {}", tail(&said.join("\n")));
            return Err(Error::Build { package: base.into(), log });
        }
        let _ = fs::remove_file(&log);
        let files = made.read_dir().map_err(failed)?.flatten().map(|file| file.path());
        let files = files.filter(|file| package_of(file).is_some());
        Ok(files.filter_map(|file| file.into_os_string().into_string().ok()).collect())
    }
}

/// Unpacks a script into a new folder, and reads all of it.
fn unpack(snapshot: &[u8], base: &str, folder: &Path) -> Result<BuildScript, Error> {
    let failed = |error: io::Error| Error::failed("AUR", format!("{base}: {error}"));
    let mut script =
        BuildScript { package: base.into(), files: Vec::new(), not_text: Vec::new(), unreadable: Vec::new() };
    let place = script_folder(folder);
    let unpacked = archive::read(snapshot, LIMITS, |path, kind, content| {
        let Ok(path) = path.strip_prefix(base) else { return Ok(()) };
        if kind.is_dir() || kind.is_pax_global_extensions() || path.as_os_str().is_empty() {
            return Ok(());
        }
        if !path.components().all(|it| matches!(it, Component::Normal(_))) {
            return Err(io::Error::other("it has a file outside of its folder"));
        }
        let Some(name) = path.to_str().map(str::to_owned) else {
            return Err(io::Error::other(format!("the name of its file {path:?} is not text")));
        };
        // A link could show the user another file than the one that is run.
        if !kind.is_file() {
            script.unreadable.push(name);
            return Ok(());
        }
        let file = place.join(path);
        fs::create_dir_all(file.parent().unwrap_or(&place))?;
        // One of a name that is there already would be run in the place of the one that is shown.
        OpenOptions::new().write(true).create_new(true).open(file)?.write_all(&content)?;
        match String::from_utf8(content).ok().filter(|text| text.len() <= SHOWN && !text.contains('\0')) {
            Some(text) => script.files.push((name, text)),
            None => script.unreadable.push(name),
        }
        Ok(())
    });
    unpacked.map_err(failed)?;
    // What runs comes first, and the summary that nobody runs last.
    script.files.sort_by_key(|(name, _)| (name != "PKGBUILD", name.starts_with('.'), name.clone()));
    if !place.join("PKGBUILD").is_file() {
        return Err(Error::failed("AUR", format!("{base} has no PKGBUILD")));
    }
    Ok(script.spelled())
}

/// The file with a package, by its name and by what is in it.
fn made<'a>(files: &'a [String], name: &str) -> Result<&'a str, Error> {
    let wrong = |why: &str| Error::failed("makepkg", format!("{name}: {why}"));
    let mut fitting = files.iter().filter(|file| package_of(Path::new(file)) == Some(name));
    let file = fitting.next().ok_or_else(|| wrong("the script did not make it"))?;
    if fitting.next().is_some() {
        return Err(wrong("the script made it more than once"));
    }
    match named_inside(Path::new(file)) {
        Ok(Some(inside)) if inside == name => Ok(file),
        Ok(_) => Err(wrong("the file has another package in it")),
        Err(error) => Err(wrong(&error.to_string())),
    }
}

/// The name that a package gives itself. It is among the first files in it.
fn named_inside(file: &Path) -> io::Result<Option<String>> {
    let mut archive = tar::Archive::new(archive::unpacked(io::BufReader::new(fs::File::open(file)?))?);
    for entry in archive.entries()?.take(16) {
        let entry = entry?;
        if &*entry.path_bytes() == b".PKGINFO" {
            let mut text = String::new();
            entry.take(1 << 20).read_to_string(&mut text)?;
            return Ok(text.lines().find_map(|line| line.strip_prefix("pkgname = ")).map(str::to_owned));
        }
    }
    Ok(None)
}

/// Where the files of a script are, apart from what is made with them.
fn script_folder(folder: &Path) -> PathBuf {
    folder.join("script")
}

/// Puts what is needed before what needs it.
fn order(
    wanted: &[&str],
    known: &BTreeMap<String, Info>,
    local: &[Package],
    repositories: &Repositories,
) -> Result<Plan, Error> {
    struct Walk<'a> {
        wanted: &'a [&'a str],
        known: &'a BTreeMap<String, Info>,
        local: &'a [Package],
        repositories: &'a Repositories,
        /// Those whose needs are being looked at.
        open: Vec<&'a str>,
        plan: Plan,
    }
    impl<'a> Walk<'a> {
        fn visit(&mut self, info: &'a Info) -> Result<(), Error> {
            if self.plan.built.iter().any(|built| built.name == info.name) {
                return Ok(());
            }
            if self.open.contains(&&*info.name) {
                let names = self.open.join(", ");
                return Err(Error::Conflict(format!("{names} need each other to be built")));
            }
            self.open.push(&info.name);
            for need in info.depends.iter().chain(&info.make_depends) {
                let name = without_version(need);
                let of_aur = self.known.get(name);
                // One that is updated as well comes before what is built against it.
                let is_updated = self.wanted.contains(&name);
                if !is_updated && self.local.iter().any(|package| package.satisfies(need)) {
                    continue;
                }
                if let Some(package) = self.repositories.providing(need).filter(|_| !is_updated) {
                    if self.local.iter().any(|there| there.name == package.name) {
                        // A newer one of it alone is an update of a part of the system.
                        return Err(Error::Stale);
                    }
                    self.plan.needed.insert(package.name.clone());
                } else if let Some(other) = of_aur {
                    if !other.package().satisfies(need) {
                        let (one, version) = (&info.name, &other.version);
                        return Err(Error::Conflict(format!("{one} needs {need}, and the AUR has {version}")));
                    }
                    self.visit(other)?;
                }
            }
            self.open.pop();
            self.plan.built.push(info.clone());
            Ok(())
        }
    }
    let mut walk = Walk { wanted, known, local, repositories, open: Vec::new(), plan: Plan::default() };
    for info in wanted.iter().filter_map(|name| known.get(*name)) {
        walk.visit(info)?;
    }
    Ok(walk.plan)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

    use super::*;
    use crate::archive::tests::{gzip, tar};

    fn known(all: &[(&str, &[&str])]) -> BTreeMap<String, Info> {
        let info = |(name, needs): &(&str, &[&str])| Info {
            name: (*name).into(),
            package_base: (*name).into(),
            version: "2-1".into(),
            depends: needs.iter().map(|&need| need.into()).collect(),
            ..Info::default()
        };
        all.iter().map(|one| (one.0.to_owned(), info(one))).collect()
    }

    fn local(all: &[(&str, &str)]) -> Vec<Package> {
        let one = |(name, version): &(&str, &str)| Package {
            name: (*name).into(),
            version: (*version).into(),
            ..Package::default()
        };
        all.iter().map(one).collect()
    }

    fn built(plan: &Plan) -> Vec<&str> {
        plan.built.iter().map(|info| &*info.name).collect()
    }

    #[test]
    fn what_is_needed_is_built_first_and_a_circle_is_an_error() {
        let there = local(&[("glibc", "2.40-1")]);
        let nothing = Repositories::default();
        let all = known(&[("app", &["lib>=2", "glibc"]), ("lib", &["base-lib"]), ("base-lib", &[])]);
        assert_eq!(built(&order(&["app"], &all, &there, &nothing).unwrap()), ["base-lib", "lib", "app"]);
        let all = known(&[("a", &["b"]), ("b", &["a"])]);
        assert!(matches!(order(&["a"], &all, &there, &nothing), Err(Error::Conflict(_))));
    }

    #[test]
    fn an_update_keeps_the_versions_that_it_asks_for() {
        let nothing = Repositories::default();
        let all = known(&[("app", &["lib>=2"]), ("lib", &[])]);
        let plan = |lib: &str| order(&["app"], &all, &local(&[("app", "1-1"), ("lib", lib)]), &nothing);
        assert_eq!(built(&plan("2-1").unwrap()), ["app"]);
        assert_eq!(built(&plan("1-1").unwrap()), ["lib", "app"], "the one that is there is too old");
        let both = order(&["app", "lib"], &all, &local(&[("app", "1-1"), ("lib", "2-0")]), &nothing);
        assert_eq!(built(&both.unwrap()), ["lib", "app"], "what is updated too comes first");
        let all = known(&[("app", &["lib>=3"]), ("lib", &[])]);
        assert!(matches!(order(&["app"], &all, &[], &nothing), Err(Error::Conflict(_))));
    }

    fn script(files: &[(&str, &[u8])]) -> Result<BuildScript, Error> {
        let dir = tempfile::tempdir().unwrap();
        unpack(&gzip(&tar(files)), "app", &dir.path().join("app"))
    }

    #[test]
    fn a_file_that_can_not_be_shown_is_named() {
        let long = vec![b'a'; SHOWN + 1];
        let shown =
            script(&[("app/PKGBUILD", b"a"), ("app/logo.png", b"\xff\xfe"), ("app/long.patch", &long)]).unwrap();
        assert_eq!(shown.files, [("PKGBUILD".to_owned(), "a".to_owned())]);
        assert_eq!(
            (shown.unreadable.as_slice(), shown.is_shown()),
            (&["logo.png".into(), "long.patch".into()][..], false)
        );
        for hidden in [&b"a\0b"[..], b"\xff", &long] {
            assert!(!script(&[("app/PKGBUILD", hidden)]).unwrap().is_shown());
            assert!(!script(&[("app/PKGBUILD", b"install=logo.png"), ("app/logo.png", hidden)]).unwrap().is_shown());
        }
    }

    #[test]
    fn a_character_that_hides_what_a_script_does_is_spelled_out() {
        let text = "a\r\n\t# \u{202e}b\u{200b}".as_bytes();
        let shown = script(&[("app/PKGBUILD", text), ("app/c\u{202e}", b"")]).unwrap();
        let files = [("PKGBUILD", "a\\u{d}\n\t# \\u{202e}b\\u{200b}"), ("c\\u{202e}", "")];
        assert_eq!(shown.files, files.map(|(name, text)| (name.to_owned(), text.to_owned())));
    }

    #[test]
    fn a_file_whose_name_is_not_text_is_refused() {
        // Both would be shown as the same name.
        for name in [&b"app/a\xff"[..], b"app/a\xfe"] {
            let mut files = tar(&[("app/PKGBUILD", b"a"), ("app/aX", b"b")]);
            let at = files.windows(6).position(|some| some == b"app/aX").unwrap();
            files[at..at + 6].copy_from_slice(name);
            // The header is summed up with its own sum as spaces.
            files[at + 148..at + 156].fill(b' ');
            let sum: u32 = files[at..at + 512].iter().map(|byte| u32::from(*byte)).sum();
            files[at + 148..at + 156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
            let dir = tempfile::tempdir().unwrap();
            let refused = unpack(&gzip(&files), "app", &dir.path().join("app")).unwrap_err().to_string();
            assert!(refused.contains("is not text"), "{refused}");
        }
    }

    #[test]
    fn a_script_is_whole_and_stays_in_its_folder() {
        assert!(script(&[("app/logo.png", b"")]).is_err(), "it has no PKGBUILD");
        assert!(script(&[("app/PKGBUILD", b"shown"), ("app/PKGBUILD", b"run")]).is_err());
        let dir = tempfile::tempdir().unwrap();
        let whole = gzip(&tar(&[("app/PKGBUILD", b"a")]));
        assert!(unpack(&whole[..whole.len() - 9], "app", &dir.path().join("app")).is_err());
    }

    #[test]
    fn the_package_is_the_one_that_it_says_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let write = |file: &str, name: &str| {
            let about = format!("# made by makepkg\npkgname = {name}\npkgver = 1-1\n");
            let file = dir.path().join(file);
            fs::write(&file, gzip(&tar(&[(".BUILDINFO", b""), (".PKGINFO", about.as_bytes())]))).unwrap();
            file.to_str().unwrap().to_owned()
        };
        // The signature comes first, as it can in a folder.
        let signature = write("app-1-1-any.pkg.tar.zst.sig", "app");
        let app = write("app-1-1-any.pkg.tar.zst", "app");
        let debug = write("app-debug-1-1-any.pkg.tar.zst", "app-debug");
        let files = [signature, debug, app.clone()];
        assert_eq!(made(&files, "app"), Ok(&*app));
        assert!(made(&files, "other").is_err());
        let other = [write("lib-1-1-any.pkg.tar.zst", "app")];
        assert!(made(&other, "lib").is_err());
        let twice = [app, write("app-2-1-any.pkg.tar.zst", "app")];
        assert!(made(&twice, "app").is_err());
    }

    #[test]
    fn two_transactions_never_build_in_one_folder() {
        let dir = tempfile::tempdir().unwrap();
        let first = Workshop::new(dir.path()).unwrap();
        fs::write(first.0.join("a"), "").unwrap();
        let place = first.0.clone();
        std::mem::forget(first);
        let second = Workshop::new(dir.path()).unwrap();
        assert!(second.0 != place && !place.exists(), "what one that died left is gone");
        let place = second.0.clone();
        drop(second);
        assert!(!place.exists());
    }
}
