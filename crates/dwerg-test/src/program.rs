//! The programs that the tests start. Cargo builds those of other packages only when it is told to, so what lies in the
//! target directory may be older than the tests.

use std::{
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

/// The path of a program of the workspace, like `dwerg-shell` or `examples/fixture`. `just test` builds them first.
/// Ends the test when it is not built, or older than its sources.
pub fn program(name: &str) -> PathBuf {
    let test = std::env::current_exe().unwrap();
    // target/debug/deps/<test>, or target/debug/<name>.
    let found = test.ancestors().skip(1).take(2).map(|dir| dir.join(name)).find(|path| path.exists());
    let wrong = match &found {
        Some(path) => newer_source(path).map(|source| format!("is older than {}", source.display())),
        None => Some("is not built".to_owned()),
    };
    match (found, wrong) {
        (Some(path), None) => path,
        (_, wrong) => panic!("{name} {}: run `{}`, or `just build`", wrong.unwrap_or_default(), build(name)),
    }
}

/// A source that was written after the program was built. Cargo lists the sources beside the program and goes by the
/// same times. It builds again for one that is not there, so that says nothing about this program.
fn newer_source(program: &Path) -> Option<PathBuf> {
    let written = |path: &Path| -> Option<SystemTime> { fs::metadata(path).ok()?.modified().ok() };
    let built = written(program)?;
    let mut list = program.as_os_str().to_owned();
    list.push(".d");
    let list = fs::read_to_string(list).ok()?;
    let (_, sources) = list.lines().next()?.split_once(": ")?;
    // A space in a path has a backslash before it.
    let sources = sources.replace("\\ ", "\0");
    let mut sources = sources.split_whitespace().map(|path| PathBuf::from(path.replace('\0', " ")));
    sources.find(|source| written(source).is_some_and(|written| written > built))
}

/// The command that builds a program. The package need not have its name: `dwerg-settings` is a library, and the
/// program of that name is in `dwerg-settings-app`.
fn build(name: &str) -> String {
    let (kind, name) = name.strip_prefix("examples/").map_or(("bin", name), |name| ("example", name));
    let folders = ["apps", "crates"].iter().filter_map(|folder| fs::read_dir(crate::root().join(folder)).ok());
    let package = folders.flatten().flatten().find_map(|folder| package_with(&folder.path(), kind, name));
    let package = package.map_or_else(|| "--workspace".to_owned(), |package| format!("--package {package}"));
    format!("cargo build --locked {package} --{kind} {name}")
}

/// The name of the package in a folder, if the program is one of its own.
fn package_with(folder: &Path, kind: &str, name: &str) -> Option<String> {
    let manifest: toml::Table = fs::read_to_string(folder.join("Cargo.toml")).ok()?.parse().ok()?;
    let package = manifest.get("package")?.get("name")?.as_str()?;
    let listed = manifest.get(kind).and_then(toml::Value::as_array).into_iter().flatten();
    let is_listed = listed.filter_map(|target| target.get("name")?.as_str()).any(|listed| listed == name);
    let file = if kind == "bin" { format!("src/bin/{name}.rs") } else { format!("examples/{name}.rs") };
    let is_main = kind == "bin" && package == name && folder.join("src/main.rs").exists();
    (is_listed || is_main || folder.join(file).exists()).then(|| package.to_owned())
}

#[cfg(test)]
mod tests {
    use std::{fs::File, time::Duration};

    use super::*;

    #[test]
    fn a_program_is_older_than_a_source_that_was_written_since() {
        let folder = tempfile::tempdir().unwrap();
        let path = |name: &str| folder.path().join(name);
        let write = |name: &str, seconds: u64| {
            let file = File::create(path(name)).unwrap();
            file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)).unwrap();
        };
        write("program", 20);
        write("main.rs", 10);
        write("a part.rs", 10);
        assert_eq!(newer_source(&path("program")), None, "nothing says what it is made of");
        let list = ["program:", "main.rs", "gone.rs", "a\\ part.rs"].map(|name| match name {
            "program:" => format!("{}:", path("program").display()),
            name => path(name).display().to_string(),
        });
        fs::write(path("program.d"), list.join(" ") + "\n").unwrap();
        assert_eq!(newer_source(&path("program")), None);
        write("a part.rs", 30);
        assert_eq!(newer_source(&path("program")), Some(path("a part.rs")));
    }

    #[test]
    fn the_command_names_the_package_that_has_the_program() {
        for (name, command) in [
            ("dwerg-settings", "--package dwerg-settings-app --bin dwerg-settings"),
            ("dwerg-shell", "--package dwerg-shell --bin dwerg-shell"),
            ("dwerg-desk", "--package dwerg-test --bin dwerg-desk"),
            ("examples/maintenance", "--package dwerg-settings-app --example maintenance"),
        ] {
            assert_eq!(build(name), format!("cargo build --locked {command}"));
        }
    }

    #[test]
    #[should_panic(expected = "is not built: run `cargo build --locked --workspace --bin no-such-program`")]
    fn a_program_that_is_not_there_ends_the_test() {
        program("no-such-program");
    }
}
