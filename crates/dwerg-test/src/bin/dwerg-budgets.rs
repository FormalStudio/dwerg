//! Prints every limit with what the tests measured last, and fails when one is over.

use std::{error::Error, fs, io::Write, process::ExitCode};

use dwerg_test::{budget, root};

fn main() -> Result<ExitCode, Box<dyn Error>> {
    let mut over = false;
    let mut packages: Vec<_> = fs::read_dir(root().join("budgets"))?.flatten().map(|file| file.path()).collect();
    packages.sort();
    for package in packages.iter().filter_map(|path| path.file_stem()?.to_str()) {
        for (name, limit) in budget::read(package)? {
            let budget::Budget { limit: most, unit, .. } = &limit;
            let name = format!("{package}.{name}");
            let measured = fs::read_to_string(root().join("artifacts/budgets").join(&name)).ok();
            let (shown, note) = match measured.map(|text| text.trim().parse::<f64>()).transpose()? {
                None => ("-".to_owned(), ""),
                Some(number) if limit.allows(number) => (format!("{number:.1}"), ""),
                Some(number) => {
                    over = true;
                    (format!("{number:.1}"), "  OVER")
                }
            };
            writeln!(std::io::stdout(), "{name:32} {shown:>8} of {most:<6} {unit}{note}")?;
        }
    }
    Ok(if over { ExitCode::FAILURE } else { ExitCode::SUCCESS })
}
