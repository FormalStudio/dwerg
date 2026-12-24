//! The backend of `xdg-desktop-portal`: screenshots, screen casts, global shortcuts and settings for apps, started by
//! D-Bus and gone when idle. Must never draw anything itself; it asks the shell for its dialogs.
//!
//! The settings part is WP 2L, the rest is WP 3B.

fn main() -> std::process::ExitCode {
    eprintln!("dwerg-portal comes with WP 2L and WP 3B");
    std::process::ExitCode::FAILURE
}
