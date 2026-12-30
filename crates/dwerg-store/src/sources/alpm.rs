//! The databases of pacman, read as files: what the repositories have, and what is installed.

use std::{
    cmp::Ordering,
    collections::HashMap,
    fs::File,
    io::{self, BufReader, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, SystemTime},
};

use crate::{
    Environment, Error,
    archive::{self, Limits},
    environment, web,
};

/// Before that a list that was fetched is not fetched again.
const FRESH: Duration = Duration::from_secs(60 * 60);
/// Larger than any list there is, by far.
const LARGEST: u64 = 256 << 20;

/// The largest repository there is has fifteen thousand packages, and unpacks to a tenth of this.
const LIMITS: Limits = Limits { bytes: 1 << 30, entries: 500_000, entry: 4 << 20 };

/// A package, in a repository or on the machine.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Package {
    /// Its name.
    pub name: String,
    /// Its version, with the epoch and the release: `1:2.0-3`.
    pub version: String,
    /// What it is.
    pub description: String,
    /// The place of its project on the web.
    pub url: String,
    /// Its licences.
    pub licenses: Vec<String>,
    /// How large its file is.
    pub download_size: Option<u64>,
    /// How much room it takes.
    pub installed_size: Option<u64>,
    /// What else it stands for, with the version of that where it says one: `libfoo.so=2-64`.
    pub provides: Vec<String>,
    /// The repository that it is in.
    pub repository: Option<String>,
    /// Whether it was installed only because something else needs it.
    pub needed: bool,
}

impl Package {
    /// Whether it does for a dependency, `gtk3>=3.24`.
    pub fn satisfies(&self, dependency: &str) -> bool {
        let wanted = without_version(dependency);
        let bound = &dependency[wanted.len()..];
        if self.name == wanted && fits(&self.version, bound) {
            return true;
        }
        // One that stands for something without saying which version does for no version of it.
        self.provides.iter().any(|provided| match provided.split_once('=') {
            Some((name, version)) => name == wanted && fits(version, bound),
            None => provided == wanted && bound.is_empty(),
        })
    }
}

/// Whether a version is within `>=3.24`.
pub fn fits(version: &str, bound: &str) -> bool {
    let wanted = bound.trim_start_matches(['<', '>', '=']);
    let order = compare(version, wanted);
    match &bound[..bound.len() - wanted.len()] {
        "" => true,
        "=" => order.is_eq(),
        ">=" => order.is_ge(),
        "<=" => order.is_le(),
        ">" => order.is_gt(),
        "<" => order.is_lt(),
        _ => false,
    }
}

/// Every package of the repositories. Of several with a name it is the one that pacman installs: the first.
#[derive(Debug, Default)]
pub struct Repositories {
    packages: Vec<Package>,
    by_name: HashMap<String, usize>,
    provided: HashMap<String, Vec<usize>>,
}

impl Repositories {
    /// All of them.
    pub fn packages(&self) -> &[Package] {
        &self.packages
    }

    /// The one of this name.
    pub fn get(&self, name: &str) -> Option<&Package> {
        self.by_name.get(name).map(|at| &self.packages[*at])
    }

    /// The one that is or stands for this, in the version that it asks for.
    pub fn providing(&self, dependency: &str) -> Option<&Package> {
        let name = without_version(dependency);
        let provided = self.provided.get(name).into_iter().flatten().map(|at| &self.packages[*at]);
        self.get(name).into_iter().chain(provided).find(|package| package.satisfies(dependency))
    }

    fn add(&mut self, package: Package) {
        if self.by_name.contains_key(&package.name) {
            return;
        }
        let at = self.packages.len();
        for name in &package.provides {
            self.provided.entry(without_version(name).to_owned()).or_default().push(at);
        }
        self.by_name.insert(package.name.clone(), at);
        self.packages.push(package);
    }
}

type Stamp = Vec<(PathBuf, Option<SystemTime>)>;

/// pacman's side of the machine.
pub struct Alpm {
    environment: Arc<Environment>,
    read: Mutex<Option<(Stamp, Arc<Repositories>)>>,
}

impl Alpm {
    /// That of a machine.
    pub fn new(environment: Arc<Environment>) -> Self {
        Self { environment, read: Mutex::default() }
    }

    /// The names of the repositories, the first one first.
    fn names(&self) -> Result<Vec<String>, Error> {
        let said = self.environment.ask("pacman-conf", &["--repo-list"])?;
        // They become names of files.
        Ok(said.lines().map(str::trim).filter(|name| is_name(name)).map(str::to_owned).collect())
    }

    fn fetched(&self, repository: &str) -> PathBuf {
        self.environment.cache.join(format!("sync/{repository}.db"))
    }

    /// The packages of pacman's own lists, which are the ones that it installs.
    pub fn own(&self) -> Result<Repositories, Error> {
        let mut repositories = Repositories::default();
        for name in self.names()? {
            let file = self.environment.system(&format!("var/lib/pacman/sync/{name}.db"));
            if file.is_file() {
                self.packages(&file, &name)?.into_iter().for_each(|package| repositories.add(package));
            }
        }
        Ok(repositories)
    }

    fn packages(&self, file: &Path, repository: &str) -> Result<Vec<Package>, Error> {
        let packages = File::open(file).and_then(|file| database(BufReader::with_capacity(1 << 16, file), repository));
        packages.map_err(|error| Error::failed("pacman", format!("{repository}: {error}")))
    }

    /// Every package that the repositories have. It is read again only when a file has changed.
    pub fn repositories(&self) -> Result<Arc<Repositories>, Error> {
        let files: Vec<_> = self
            .names()?
            .into_iter()
            .map(|name| {
                // pacman's own list, unless a newer one was fetched to see what can be updated.
                let own = self.environment.system(&format!("var/lib/pacman/sync/{name}.db"));
                let fetched = self.fetched(&name);
                let file = if changed(&fetched) > changed(&own) { fetched } else { own };
                (name, changed(&file), file)
            })
            .collect();
        let stamp: Stamp = files.iter().map(|(_, changed, file)| (file.clone(), *changed)).collect();
        let mut read = self.read.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, repositories)) = read.as_ref().filter(|(before, _)| *before == stamp) {
            return Ok(repositories.clone());
        }
        let mut repositories = Repositories::default();
        for (name, _, file) in files.iter().filter(|(_, changed, _)| changed.is_some()) {
            let packages = self.packages(file, name).or_else(|error| {
                // pacman's own is older, and still better than none.
                let own = self.environment.system(&format!("var/lib/pacman/sync/{name}.db"));
                if *file == own { Err(error) } else { self.packages(&own, name).map_err(|_| error) }
            })?;
            packages.into_iter().for_each(|package| repositories.add(package));
        }
        let repositories = Arc::new(repositories);
        *read = Some((stamp, repositories.clone()));
        Ok(repositories)
    }

    /// What is installed.
    pub fn local(&self) -> Result<Vec<Package>, Error> {
        let folder = self.environment.system("var/lib/pacman/local");
        let failed = |error: io::Error| Error::failed("pacman", error);
        let mut packages = Vec::new();
        for entry in folder.read_dir().map_err(failed)? {
            let entry = entry.map_err(failed)?;
            // As pacman has it, whatever has another name than a package and its version is no record: `ALPM_DB_VERSION`.
            let is_record =
                entry.file_name().to_string_lossy().rsplitn(3, '-').filter(|part| !part.is_empty()).count() == 3;
            if !is_record {
                continue;
            }
            let of = |error: &dyn std::fmt::Display| {
                Error::failed("pacman", format!("{}: {error}", entry.file_name().to_string_lossy()))
            };
            let package = match std::fs::read(entry.path().join("desc")) {
                Ok(text) => package(&String::from_utf8_lossy(&text)),
                Err(error) if error.kind() == io::ErrorKind::NotADirectory => continue,
                // It was removed since the folder was listed.
                Err(_) if matches!(entry.path().try_exists(), Ok(false)) => continue,
                Err(error) => return Err(of(&error)),
            };
            if package.name.is_empty() {
                return Err(of(&"its record has no name"));
            }
            packages.push(package);
        }
        Ok(packages)
    }

    /// The packages that the user has told pacman to leave as they are.
    pub fn held(&self) -> Vec<String> {
        let said = self.environment.ask("pacman-conf", &["IgnorePkg"]).unwrap_or_default();
        said.lines().map(|line| line.trim().to_owned()).collect()
    }

    /// Fetches the lists of the repositories to a place of the store's own. pacman's are left alone, as a machine whose
    /// lists are newer than its packages breaks with the next one that is installed.
    pub fn refresh(&self) -> Result<(), Error> {
        let mut failure = None;
        for name in self.names()? {
            let file = self.fetched(&name);
            let age = file.metadata().and_then(|about| about.modified()).ok().and_then(|time| time.elapsed().ok());
            if age.is_some_and(|age| age < FRESH) {
                continue;
            }
            if let Err(error) = self.fetch(&name, &file) {
                failure = Some(error);
            }
        }
        failure.map_or(Ok(()), Err)
    }

    fn fetch(&self, name: &str, file: &Path) -> Result<(), Error> {
        let servers = self.environment.ask("pacman-conf", &["--repo", name, "Server"])?;
        let mut failure = Error::NotFound(name.into());
        // A mirror can be away. That all of the first ones are means that there is no network.
        for server in servers.lines().map(str::trim).filter(|line| !line.is_empty()).take(4) {
            let address = format!("{}/{name}.db", server.trim_end_matches('/'));
            let fetched = match address.strip_prefix("file://") {
                Some(path) => std::fs::read(path).map_err(|error| Error::failed("pacman", error)),
                None => web::get(&address, LARGEST),
            };
            // A page with which a network asks for a login is no list, and half of one is worse than the one from before.
            let fetched = fetched.and_then(|bytes| {
                database(&bytes[..], name).map_err(|error| Error::failed(web::host(server), error))?;
                Ok(bytes)
            });
            match fetched {
                Ok(bytes) => {
                    return environment::write(file, &bytes).map_err(|error| Error::failed("dwerg-store", error));
                }
                Err(error) => failure = error,
            }
        }
        Err(failure)
    }
}

/// Whether this can be the name of a package or of a repository. It goes into arguments, paths and addresses.
pub fn is_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['-', '.'])
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"@._+-".contains(&byte))
}

/// When a file was written.
fn changed(file: &Path) -> Option<SystemTime> {
    file.metadata().and_then(|about| about.modified()).ok()
}

/// The packages in the list of a repository.
fn database(from: impl Read, repository: &str) -> io::Result<Vec<Package>> {
    let mut packages = Vec::new();
    archive::read(from, LIMITS, |path, _, content| {
        if !path.ends_with("desc") {
            return Ok(());
        }
        let text = String::from_utf8(content).map_err(io::Error::other)?;
        let package = Package { repository: Some(repository.into()), ..package(&text) };
        // Its name is given to a program that is root.
        if is_name(&package.name) {
            packages.push(package);
        }
        Ok(())
    })?;
    Ok(packages)
}

/// Reads a `desc`: names between `%`, each with its lines, and an empty one behind them.
fn package(text: &str) -> Package {
    let mut package = Package::default();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let Some(key) = line.strip_prefix('%').and_then(|line| line.strip_suffix('%')) else { continue };
        let values = lines.by_ref().take_while(|line| !line.is_empty());
        let mut values = values.map(str::to_owned);
        let mut one = || values.next().unwrap_or_default();
        match key {
            "NAME" => package.name = one(),
            "VERSION" => package.version = one(),
            "DESC" => package.description = one(),
            "URL" => package.url = one(),
            "CSIZE" => package.download_size = one().parse().ok(),
            "ISIZE" | "SIZE" => package.installed_size = one().parse().ok(),
            "REASON" => package.needed = one() == "1",
            "LICENSE" => package.licenses = values.collect(),
            "PROVIDES" => package.provides = values.collect(),
            _ => values.for_each(drop),
        }
    }
    package
}

/// A dependency without what version of it has to be there: `gtk3` of `gtk3>=3.24`.
pub fn without_version(dependency: &str) -> &str {
    dependency.split(['<', '>', '=']).next().unwrap_or_default()
}

/// Which of two versions is newer, as `vercmp(8)` has it.
pub fn compare(one: &str, other: &str) -> Ordering {
    fn split(version: &str) -> (&str, &str, Option<&str>) {
        let (epoch, rest) = match version.split_once(':') {
            Some((epoch, rest)) if epoch.bytes().all(|byte| byte.is_ascii_digit()) => (epoch, rest),
            _ => ("0", version),
        };
        let (version, release) = rest.rsplit_once('-').map_or((rest, None), |(it, release)| (it, Some(release)));
        (if epoch.is_empty() { "0" } else { epoch }, version, release)
    }
    let ((epoch, version, release), (epoch2, version2, release2)) = (split(one), split(other));
    let same = parts(epoch, epoch2).then_with(|| parts(version, version2));
    // One without a release is that version in any.
    same.then_with(|| release.zip(release2).map_or(Ordering::Equal, |(one, other)| parts(one, other)))
}

/// Compares versions by their numbers and words, each with the one at the same place.
fn parts(mut one: &str, mut other: &str) -> Ordering {
    fn cut<'a>(text: &mut &'a str, takes: impl Fn(&u8) -> bool) -> &'a str {
        let end = text.bytes().take_while(takes).count();
        let (taken, rest) = text.split_at_checked(end).unwrap_or((*text, ""));
        *text = rest;
        taken
    }
    let is_between = |byte: &u8| !byte.is_ascii_alphanumeric();
    while !one.is_empty() && !other.is_empty() {
        let (between, between2) = (cut(&mut one, is_between), cut(&mut other, is_between));
        if one.is_empty() || other.is_empty() {
            break;
        }
        if between.len() != between2.len() {
            return between.len().cmp(&between2.len());
        }
        let is_number = one.starts_with(|c: char| c.is_ascii_digit());
        let same = |byte: &u8| if is_number { byte.is_ascii_digit() } else { byte.is_ascii_alphabetic() };
        let (part, part2) = (cut(&mut one, same), cut(&mut other, same));
        if part2.is_empty() {
            // A number is newer than a word.
            return if is_number { Ordering::Greater } else { Ordering::Less };
        }
        let order = if is_number {
            let (part, part2) = (part.trim_start_matches('0'), part2.trim_start_matches('0'));
            part.len().cmp(&part2.len()).then_with(|| part.cmp(part2))
        } else {
            part.cmp(part2)
        };
        if order.is_ne() {
            return order;
        }
    }
    // What is left makes it newer, unless it is a word: 1.0 comes after 1.0rc.
    let is_word = |rest: &str| rest.starts_with(|c: char| c.is_ascii_alphabetic());
    match (one.is_empty(), other.is_empty()) {
        (true, true) => Ordering::Equal,
        (true, false) if is_word(other) => Ordering::Greater,
        (true, false) => Ordering::Less,
        _ if is_word(one) => Ordering::Less,
        _ => Ordering::Greater,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_in_the_order_of_vercmp() {
        // Each with what vercmp of pacman 7 said.
        for (one, other, said) in [
            ("1.0", "1.0a", 1),
            ("1.0a", "1.0b", -1),
            ("1.0", "1.0.1", -1),
            ("1:1", "2", 1),
            ("1.0-1", "1.0-2", -1),
            ("1.0", "1.0-1", 0),
            ("1.0.a", "1.0.1", -1),
            ("1..0", "1.0", 1),
            ("1.0_1", "1.0.1", 0),
            ("001", "1", 0),
            ("1.0rc", "1.0", -1),
            ("a", "1", -1),
            ("1.0.", "1.0", 1),
            ("1.0.0", "1.0.a", 1),
            ("1.0+1", "1.0", 1),
            ("1.0", "1.0.b", -1),
        ] {
            assert_eq!(compare(one, other) as i32, said, "{one} {other}");
            assert_eq!(compare(other, one) as i32, -said, "{other} {one}");
        }
    }

    #[test]
    fn a_package_is_read_with_the_lines_that_are_known() {
        let text = "%FILENAME%\na.pkg.tar.zst\n\n%NAME%\nbtop\n\n%VERSION%\n1.4-1\n\n%DESC%\nWatch\n\n%CSIZE%\n12\n\n\
                    %LICENSE%\nMIT\nApache-2.0\n\n%PROVIDES%\nlibb.so=1-64\ntop\n\n%XDATA%\npkgtype=pkg";
        let package = package(text);
        assert_eq!((&*package.name, &*package.version, package.download_size), ("btop", "1.4-1", Some(12)));
        assert_eq!((package.licenses.len(), package.provides), (2, vec!["libb.so=1-64".to_owned(), "top".to_owned()]));
    }

    #[test]
    fn a_dependency_keeps_the_version_that_it_asks_for() {
        let provides = vec!["top=2".to_owned(), "watch".to_owned()];
        let btop = || Package {
            name: "btop".into(),
            version: "1.4-1".into(),
            provides: provides.clone(),
            ..Package::default()
        };
        for does in ["btop", "btop=1.4", "btop>=1.4", "btop<1:1", "top>1", "top<=2", "watch"] {
            assert!(btop().satisfies(does), "{does}");
        }
        for not in ["btop>=1.5", "btop=1", "btop<1.4", "top>2", "watch>=1", "bto", "btop=>1"] {
            assert!(!btop().satisfies(not), "{not}");
        }
        let mut repositories = Repositories::default();
        let old = Package { name: "top-old".into(), version: "1-1".into(), provides: vec!["top=1".into()], ..btop() };
        [old, btop()].into_iter().for_each(|package| repositories.add(package));
        assert_eq!(repositories.providing("top>=2").map(|it| &*it.name), Some("btop"));
        assert_eq!(repositories.providing("top>=3"), None);
    }

    #[test]
    fn a_name_is_never_an_option_or_a_path() {
        assert!(is_name("gtk4") && is_name("libc++") && is_name("ttf-ms@win_10.1"));
        for name in ["", "-Rdd", "--config=x", ".", "../x", "a/b", "a b", "a;b", "ñ", "a\nb"] {
            assert!(!is_name(name), "{name:?}");
        }
    }
}
