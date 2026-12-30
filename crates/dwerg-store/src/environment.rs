//! Where everything is that the sources and engines read and run. A test has its own.

use std::{
    env,
    ffi::OsString,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use crate::{Error, program, web};

/// Where the package installs the helper that polkit lets change packages.
pub const HELPER: &str = "/usr/lib/dwerg/dwerg-store-helper";

/// The machine, as the store sees it.
#[derive(Clone, Debug)]
pub struct Environment {
    /// What is before each path of the system: `/`.
    pub root: PathBuf,
    /// The user's folder.
    pub home: PathBuf,
    /// The user's data: `~/.local/share`.
    pub data: PathBuf,
    /// The store's own folder for what can be fetched again.
    pub cache: PathBuf,
    /// The folder of the session, in which FormalSpec tells what it does.
    pub runtime: Option<PathBuf>,
    /// Where programs are.
    pub path: OsString,
    /// What the kernel calls the processor: `x86_64`.
    pub arch: String,
    /// The user's languages, the first one first: `es_ES`, `es`.
    pub languages: Vec<String>,
    /// Where the AUR is.
    pub aur: String,
    /// The spec of the machine, if it has one: its `spec.star`. One that `FSPEC_SPEC` names is here also when it is not
    /// there, as that is a mistake to tell of and no machine without a spec.
    pub spec: Option<PathBuf>,
    /// The program that changes packages.
    pub helper: PathBuf,
    /// What gives the helper its rights: `pkexec`. A test, and somebody who is root, needs nothing.
    pub elevate: Option<String>,
    /// Whether this process is root, which builds nothing.
    pub is_root: bool,
    /// How long a program has for an answer that it finds on this machine. That takes seconds at most.
    pub patience: Duration,
    /// How long a program that changes or fetches something may say nothing before nobody waits for it any more. One that
    /// builds has eight times that.
    pub silence: Duration,
}

impl Environment {
    /// That of this process.
    pub fn of_process() -> Self {
        let set = |name: &str| env::var_os(name).map(PathBuf::from).filter(|path| path.is_absolute());
        let home = set("HOME").unwrap_or_else(|| "/".into());
        let is_root = rustix::process::geteuid().is_root();
        Self {
            root: "/".into(),
            data: set("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share")),
            cache: set("XDG_CACHE_HOME").unwrap_or_else(|| home.join(".cache")).join("dwerg/store"),
            runtime: set("XDG_RUNTIME_DIR"),
            path: env::var_os("PATH").unwrap_or_else(|| "/usr/local/bin:/usr/bin".into()),
            arch: env::consts::ARCH.into(),
            languages: languages(|name| env::var(name).ok()),
            aur: "https://aur.archlinux.org".into(),
            spec: spec(env::var_os("FSPEC_SPEC").map(PathBuf::from), &home),
            helper: HELPER.into(),
            elevate: (!is_root).then(|| "pkexec".into()),
            is_root,
            patience: Duration::from_secs(30),
            silence: Duration::from_secs(30 * 60),
            home,
        }
    }

    /// A path of the system.
    pub fn system(&self, path: &str) -> PathBuf {
        self.root.join(path.trim_start_matches('/'))
    }

    /// How long one that builds may say nothing: a large program is put together in silence.
    pub(crate) fn silence_of_a_build(&self) -> Duration {
        self.silence * 8
    }

    /// Where a program is.
    pub fn program(&self, name: &str) -> Result<PathBuf, Error> {
        let is_program = |file: &PathBuf| {
            file.metadata().is_ok_and(|about| about.is_file() && about.permissions().mode() & 0o111 != 0)
        };
        let found = env::split_paths(&self.path).filter(|dir| dir.is_absolute()).map(|dir| dir.join(name));
        found.into_iter().find(is_program).ok_or_else(|| Error::Missing(name.into()))
    }

    /// A program, to be given arguments. What it says is read here, so it says it in English.
    pub fn command(&self, name: &str) -> Result<Command, Error> {
        let mut command = Command::new(self.program(name)?);
        command.env("PATH", &self.path).env("HOME", &self.home).env("LC_ALL", "C.UTF-8").env_remove("LANGUAGE");
        command.stdin(Stdio::null());
        Ok(command)
    }

    /// Runs a program that only has to answer, and returns what it says. It has [`Environment::patience`] for it, and is ended
    /// with all that it started if it takes longer.
    pub fn ask(&self, name: &str, arguments: &[&str]) -> Result<String, Error> {
        self.answer(name, arguments, self.patience)
    }

    /// The same for one that asks a server first, which can take long.
    pub(crate) fn fetch(&self, name: &str, arguments: &[&str]) -> Result<String, Error> {
        self.answer(name, arguments, self.silence)
    }

    fn answer(&self, name: &str, arguments: &[&str], patience: Duration) -> Result<String, Error> {
        let mut command = self.command(name)?;
        command.args(arguments);
        program::answer(None, name, command, patience)
    }

    /// A value of `/etc/os-release`.
    pub fn os(&self, key: &str) -> Option<String> {
        let text = std::fs::read_to_string(self.system("etc/os-release")).ok()?;
        let line = text.lines().find_map(|line| line.strip_prefix(key)?.strip_prefix('='))?;
        Some(line.trim_matches(['"', '\'']).to_owned())
    }

    /// Whether its packages are those of pacman.
    pub fn has_pacman(&self) -> bool {
        self.system("var/lib/pacman/local").is_dir()
    }
}

/// The spec that `FSPEC_SPEC` names, or else the one in its usual place. As fspec has it, a folder stands for its
/// `spec.star`.
fn spec(named: Option<PathBuf>, home: &Path) -> Option<PathBuf> {
    let named = named.filter(|path| !path.as_os_str().is_empty());
    let file = |path: PathBuf| if path.is_dir() { path.join("spec.star") } else { path };
    match named {
        Some(path) => Some(file(std::path::absolute(&path).unwrap_or(path))),
        None => Some(home.join(".config/formalspec/spec.star")).filter(|spec| spec.is_file()),
    }
}

/// The languages that `LANGUAGE`, or else the locale of messages, asks for.
fn languages(variable: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let set = |name| variable(name).filter(|value| !value.is_empty());
    let locale = set("LC_ALL").or_else(|| set("LC_MESSAGES")).or_else(|| set("LANG")).unwrap_or_default();
    let wanted = set("LANGUAGE").filter(|_| locale != "C").unwrap_or(locale);
    let mut languages = Vec::new();
    for wanted in wanted.split(':') {
        let name = wanted.split('.').next().unwrap_or_default();
        let plain = name.split('@').next().unwrap_or_default();
        for name in [name, plain, plain.split('_').next().unwrap_or_default()] {
            if !["", "C", "POSIX"].contains(&name) && !languages.iter().any(|there| there == name) {
                languages.push(name.to_owned());
            }
        }
    }
    languages
}

/// What a program said went wrong, for the user: its errors, or its last lines when it names none. Of an address it has the
/// host.
pub(crate) fn tail(said: &str) -> String {
    let all: Vec<_> = said.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    let errors: Vec<_> = all.iter().copied().filter(|line| line.starts_with("error: ")).collect();
    let lines = if errors.is_empty() { all } else { errors };
    web::hosts_only(&lines[lines.len().saturating_sub(4)..].join("\n"))
}

/// Writes a file whole or not at all.
pub(crate) fn write(file: &Path, text: &[u8]) -> std::io::Result<()> {
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut name = file.file_name().unwrap_or_default().to_owned();
    name.push(format!(".{}.new", std::process::id()));
    let new = file.with_file_name(name);
    std::fs::write(&new, text)?;
    std::fs::rename(new, file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spec_can_be_named_by_its_folder_and_one_that_is_gone_is_still_named() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = |name: &str| dir.path().join(name);
        let of = |named: Option<&str>| spec(named.map(path), &path("home"));
        assert_eq!((of(None), of(Some("gone.star"))), (None, Some(path("gone.star"))));
        assert_eq!(of(Some("")), Some(path("spec.star")), "a folder without one is a mistake as well");
        write(&path("home/.config/formalspec/spec.star"), b"")?;
        assert_eq!(of(None), Some(path("home/.config/formalspec/spec.star")));
        Ok(())
    }

    #[test]
    fn what_a_program_says_of_an_address_is_its_host() {
        let said = "warning: a\nerror: While fetching https://user:hunter2@host.example/repo?token=x9y: no\n";
        assert_eq!(tail(said), "error: While fetching host.example: no");
    }

    #[test]
    fn the_languages_come_from_the_locale_with_their_general_forms() {
        let of = |set: &[(&str, &str)]| {
            languages(|name| set.iter().find(|(key, _)| *key == name).map(|(_, value)| (*value).to_owned()))
        };
        assert_eq!(of(&[("LANG", "es_ES.UTF-8")]), ["es_ES", "es"]);
        assert_eq!(of(&[("LANG", "ca_ES.UTF-8@valencia")]), ["ca_ES", "ca"]);
        assert_eq!(of(&[("LANG", "en_GB.UTF-8"), ("LANGUAGE", "nl_BE:fr")]), ["nl_BE", "nl", "fr"]);
        assert_eq!(of(&[("LANG", "C.UTF-8")]), Vec::<String>::new());
    }
}
