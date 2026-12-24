//! What surrounds the compositor in a login session: its systemd units, what follows when it exits, autostart,
//! restoring windows, and `dwerg-session report`. Must never start or restart the shell, which only the compositor can.
//!
//! WP 2E writes it.

fn main() -> std::process::ExitCode {
    eprintln!("dwerg-session comes with WP 2E");
    std::process::ExitCode::FAILURE
}
