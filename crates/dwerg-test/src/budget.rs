//! Limits, one file for each work package.
//!
//! ```toml
//! [compositor-memory]
//! limit = 45
//! unit = "MB, anonymous"
//! slack = 5              # percent; a count has none
//! only = "x86_64"        # the architecture it is judged on, all without it
//! waits-for = "1F"       # the package that will measure it, taken out when it does,
//!                        # or the command that measures it outside `just ci`, and then it stays
//! ```

use std::{collections::BTreeMap, fs};

use serde::Deserialize;

/// One limit.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Budget {
    /// The highest number that is fine.
    pub limit: f64,
    /// What is counted.
    pub unit: String,
    /// Percent over the limit that is let through, for what is not the same on every run.
    #[serde(default)]
    pub slack: f64,
    /// The architecture it is judged on.
    pub only: Option<String>,
    /// The package that will measure it, while nobody does, or the command that measures it outside `just ci`, and then it
    /// stays. Without this a limit nobody measured is a failure.
    pub waits_for: Option<String>,
}

impl Budget {
    /// Whether a number is within the limit, or not judged on this architecture.
    pub fn allows(&self, measured: f64) -> bool {
        let judged = self.only.as_deref().is_none_or(|only| only == std::env::consts::ARCH);
        !judged || measured <= self.limit * (1. + self.slack / 100.)
    }
}

/// Reads the limits of a package.
pub fn read(package: &str) -> Result<BTreeMap<String, Budget>, String> {
    let path = crate::root().join("budgets").join(format!("{package}.toml"));
    let text = fs::read_to_string(&path).map_err(|e| format!("budgets/{package}.toml: {e}"))?;
    toml::from_str(&text).map_err(|e| format!("budgets/{package}.toml: {e}"))
}

/// Holds a number against its limit, and writes it down. `budget!` calls this.
pub fn check(package: &str, name: &str, measured: f64) -> Result<(), String> {
    let budgets = read(package)?;
    let budget = budgets.get(name).ok_or_else(|| format!("budgets/{package}.toml has no [{name}]"))?;
    let dir = crate::root().join("artifacts/budgets");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    fs::write(dir.join(format!("{package}.{name}")), format!("{measured}\n")).map_err(|e| e.to_string())?;
    if !budget.allows(measured) {
        let Budget { limit, unit, slack, .. } = budget;
        return Err(format!("over budget: {package}/{name} is {measured}, the limit {limit} and {slack}% ({unit})"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_over_its_limit_fails() {
        // The last one written is what `just budgets` shows.
        assert!(check("core", "example", 106.).unwrap_err().contains("over budget"));
        assert!(check("core", "example", 105.).is_ok());
        assert!(check("core", "example", 100.).is_ok());
        assert!(check("core", "nothing", 0.).unwrap_err().contains("has no [nothing]"));
    }

    #[test]
    fn every_budget_file_can_be_read() {
        for file in fs::read_dir(crate::root().join("budgets")).unwrap().flatten() {
            let name = file.file_name().to_string_lossy().trim_end_matches(".toml").to_owned();
            read(&name).unwrap();
        }
    }
}
