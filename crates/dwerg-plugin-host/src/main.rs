//! One process for one plugin: QuickJS in a sandbox without network, files or bus. Must never know GPUI or Wayland; it
//! speaks `dwerg-plugin-api` to the shell over the socket it was started with.

fn main() -> std::process::ExitCode {
    eprintln!("dwerg-plugin-host comes with WP 4A");
    std::process::ExitCode::FAILURE
}
