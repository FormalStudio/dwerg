//! Programs that a test makes up.

use std::{fs, io::ErrorKind, path::Path};

/// Puts a script there, or another one in its place.
///
/// The kernel starts no file that somebody has open to write, and a process that another test is just starting has all of
/// this one's files until it runs. So what is started is a link to a file that nobody writes, and that reads the text.
pub fn program(path: &Path, text: &str) {
    fs::write(path.with_added_extension("text"), text).unwrap();
    let starts = concat!(env!("CARGO_MANIFEST_DIR"), "/../../crates/dwerg-settings/tests/gnome/program.sh");
    match std::os::unix::fs::symlink(starts, path) {
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        made => made.unwrap(),
    }
}
