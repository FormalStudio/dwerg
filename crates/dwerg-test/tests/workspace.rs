//! What the crates may depend on, held against `[workspace.metadata.dwerg]` in the root `Cargo.toml`.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    collections::{BTreeMap, BTreeSet},
    process::Command,
};

use serde_json::Value;

fn metadata() -> Value {
    let output = Command::new(env!("CARGO"))
        .args(["metadata", "--format-version=1", "--no-deps", "--locked", "--offline"])
        .current_dir(dwerg_test::root())
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).unwrap()
}

fn names(value: &Value) -> BTreeSet<&str> {
    value.as_array().unwrap().iter().filter_map(Value::as_str).collect()
}

#[test]
fn every_crate_depends_only_on_what_its_line_allows() {
    let metadata = metadata();
    let allowed = metadata["metadata"]["dwerg"]["deps"].as_object().unwrap();
    let mut wrong = Vec::new();
    let mut packages = BTreeMap::new();
    for package in metadata["packages"].as_array().unwrap() {
        let name = package["name"].as_str().unwrap();
        let used = package["dependencies"].as_array().unwrap();
        let used: BTreeSet<&str> =
            used.iter().filter(|dep| dep["kind"] != "dev").filter_map(|dep| dep["name"].as_str()).collect();
        packages.insert(name, used);
    }
    for (name, used) in &packages {
        let Some(allowed) = allowed.get(*name) else {
            wrong.push(format!("{name} has no line in [workspace.metadata.dwerg.deps]"));
            continue;
        };
        for dep in used.difference(&names(allowed)) {
            wrong.push(format!("{name} may not depend on {dep}"));
        }
    }
    wrong.extend(
        allowed.keys().filter(|name| !packages.contains_key(name.as_str())).map(|name| format!("{name} is no crate")),
    );
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn blocking_stays_at_the_version_that_lets_threads_sleep() {
    let lock = std::fs::read_to_string(dwerg_test::root().join("Cargo.lock")).unwrap();
    let lock: toml::Table = lock.parse().unwrap();
    let versions = lock["package"].as_array().unwrap().iter().filter(|p| p["name"].as_str() == Some("blocking"));
    for package in versions {
        // From 1.7.0 its idle threads wake twice a second.
        assert_eq!(package["version"].as_str(), Some("1.6.2"));
    }
}

#[test]
fn no_protocol_says_the_same_thing_twice() {
    for file in std::fs::read_dir(dwerg_test::root().join("protocol")).unwrap().flatten() {
        let text = std::fs::read_to_string(file.path()).unwrap();
        for interface in text.split("<interface ").skip(1) {
            let mut seen = BTreeSet::new();
            for line in interface.lines().map(str::trim) {
                let named =
                    ["<request name=\"", "<event name=\"", "<enum name=\""].iter().find(|tag| line.starts_with(**tag));
                if let Some(tag) = named {
                    let name = line[tag.len()..].split('"').next();
                    assert!(seen.insert((tag, name)), "{} is there twice in {:?}", line, file.file_name());
                }
            }
        }
    }
}
