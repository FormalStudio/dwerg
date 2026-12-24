//! The end of `just bless`: takes the pictures that the chosen tests drew as the golden ones, once all of them have passed.

use std::io::Write;

use dwerg_test::{golden, root};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut out = std::io::stdout();
    let said = golden::take_blessed(root()).map_err(|e| format!("these tests have no golden image: {e}"))?;
    if said.is_empty() {
        writeln!(out, "every picture is as it was")?;
    }
    for line in said {
        writeln!(out, "{line}")?;
    }
    Ok(())
}
