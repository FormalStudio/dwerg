//! Manage local Dwerg plugins without running them.

use std::{
    env,
    io::{self, Write},
    path::Path,
    process::ExitCode,
};

use dwerg_plugin_api::{install, list, read, remove, root, set_enabled, update};

const USAGE: &str =
    "Usage: dwerg-plugin install DIRECTORY | update ID DIRECTORY | list | enable ID | disable ID | remove ID";

fn run() -> io::Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let mut out = io::stdout().lock();
    match args.as_slice() {
        [help] if help == "--help" || help == "-h" => writeln!(out, "{USAGE}"),
        [action, source] if action == "install" => {
            let plugin = install(&root()?, Path::new(source))?;
            writeln!(out, "Installed {}. Run dwerg-plugin enable {} to turn it on.", plugin.name, plugin.id)
        }
        [action, id, source] if action == "update" => {
            let id = id.to_str().ok_or_else(|| io::Error::other("invalid plugin ID"))?;
            let plugin = update(&root()?, id, Path::new(source))?;
            writeln!(out, "Updated {} to {}.", plugin.name, plugin.version)
        }
        [action] if action == "list" => {
            let root = root()?;
            for id in list(&root)? {
                match read(&root, &id) {
                    Ok(plugin) => {
                        let state = if plugin.enabled { "enabled" } else { "disabled" };
                        writeln!(out, "{id}\t{state}\t{}\t{}", plugin.manifest.version, plugin.manifest.name)?;
                    }
                    Err(error) => writeln!(out, "{id}\tinvalid\t{error}")?,
                }
            }
            Ok(())
        }
        [action, id] if matches!(action.to_str(), Some("enable" | "disable" | "remove")) => {
            let id = id.to_str().ok_or_else(|| io::Error::other("invalid plugin ID"))?;
            if action == "remove" { remove(&root()?, id) } else { set_enabled(&root()?, id, action == "enable") }
        }
        _ => Err(io::Error::other(USAGE)),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("dwerg-plugin: {error}");
            ExitCode::FAILURE
        }
    }
}
