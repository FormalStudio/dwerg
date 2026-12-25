//! Prints every setting as a table in Markdown: `cargo run -p dwerg-settings --example reference`.
#![allow(clippy::print_stdout, reason = "that is what it is for")]

fn main() {
    print!("{}", dwerg_settings::reference());
}
