//! Prints every limit with what the tests measured last. Fails when one is over, or was not measured and does not say
//! which package, or which command outside `just ci`, it waits for.

use std::{error::Error, fs, io::Write, process::ExitCode};

use dwerg_test::{budget, root};

fn main() -> Result<ExitCode, Box<dyn Error>> {
    let mut wrong = false;
    let mut packages: Vec<_> = fs::read_dir(root().join("budgets"))?.flatten().map(|file| file.path()).collect();
    packages.sort();
    for package in packages.iter().filter_map(|path| path.file_stem()?.to_str()) {
        for (name, limit) in budget::read(package)? {
            let budget::Budget { limit: most, unit, waits_for, .. } = &limit;
            let name = format!("{package}.{name}");
            let measured = fs::read_to_string(root().join("artifacts/budgets").join(&name)).ok();
            let (shown, note) = match measured.map(|text| text.trim().parse::<f64>()).transpose()? {
                None => ("-".to_owned(), if waits_for.is_some() { "" } else { "  NOT MEASURED" }),
                Some(number) if !limit.allows(number) => (format!("{number:.1}"), "  OVER"),
                Some(number) if waits_for.is_some() => (format!("{number:.1}"), "  MEASURED, take out waits-for"),
                Some(number) => (format!("{number:.1}"), ""),
            };
            wrong |= !note.is_empty();
            writeln!(std::io::stdout(), "{name:32} {shown:>8} of {most:<6} {unit}{note}")?;
        }
    }
    Ok(if wrong { ExitCode::FAILURE } else { ExitCode::SUCCESS })
}
