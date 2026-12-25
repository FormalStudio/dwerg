//! What is said of single displays and single workspaces, each a table in a list, and which one is for which monitor.

use std::path::Path;

use toml::{Table, Value};

use crate::{
    record::{Plugin, table},
    sections::TilingLayout,
    write::{NotWritten, write},
};

table! {
    /// What differs for one display: `[[display]]`. It is for the monitor that is all it says of maker, model, serial
    /// number and connector, and for none when it says nothing of them.
    pub struct Display {
        /// The maker of the monitor.
        pub make: Option<String> = None => Displays / File: "Maker",
        /// Its model.
        pub model: Option<String> = None => Displays / File: "Model",
        /// Its serial number, where it has one.
        pub serial: Option<String> = None => Displays / File: "Serial Number",
        /// Where it is connected, like `DP-1`. It decides between monitors that are alike.
        pub connector: Option<String> = None => Displays / File: "Connector",
        /// How windows share its workspaces. Without it, as everywhere.
        pub layout: Option<TilingLayout> = None => Windows / Shown: "Layout" { words: "tiling", plugin: Plugin::Read },
        /// Whether it is an OLED, which wears out where a picture stands still. Without an answer it is none.
        pub oled: Option<bool> = None => Displays / Shown: "OLED" { words: "burn-in screensaver" },
    }

    /// The layout of one workspace: `[[workspaces.layout]]`. It does nothing without either.
    pub struct WorkspaceLayout {
        /// The number of the workspace, from 1 on.
        pub workspace: Option<u32> = None => Workspaces / Shown: "Workspace" { range: Some((1., 36.)) },
        /// How windows share it.
        pub layout: Option<TilingLayout> = None => Workspaces / Shown: "Layout",
    }
}

/// What a monitor says it is, and where it is connected. A text is empty where there is nothing to say.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Monitor {
    /// Its maker.
    pub make: String,
    /// Its model.
    pub model: String,
    /// Its serial number.
    pub serial: String,
    /// Its connector.
    pub connector: String,
}

impl Display {
    /// Whether it says which monitor it is for, and not only which connector.
    fn names_a_monitor(&self) -> bool {
        self.make.is_some() || self.model.is_some() || self.serial.is_some()
    }

    fn is_like(&self, monitor: &Monitor) -> bool {
        let same = |said: &Option<String>, is: &str| said.as_ref().is_none_or(|said| said == is);
        self.names_a_monitor()
            && same(&self.make, &monitor.make)
            && same(&self.model, &monitor.model)
            && same(&self.serial, &monitor.serial)
    }

    fn is_at(&self, monitor: &Monitor) -> bool {
        self.connector.as_ref() == Some(&monitor.connector)
    }
}

/// For each monitor the one of `said` that is for it, by its place there.
///
/// Maker, model and serial number decide, whatever the connector. That counts between two that are alike: the one in its
/// place has its own, and what is left over is for the others. One with a connector alone is for whatever nothing else
/// is said of.
pub fn of_monitors(said: &[Display], monitors: &[Monitor]) -> Vec<Option<usize>> {
    let mut found = vec![None; monitors.len()];
    let mut find = |once: bool, fits: &dyn Fn(&Display, &Monitor) -> bool| {
        for at in 0..monitors.len() {
            let is_free = |one: &usize| !once || !found.contains(&Some(*one));
            if found[at].is_none() {
                found[at] = (0..said.len()).filter(is_free).find(|one| fits(&said[*one], &monitors[at]));
            }
        }
    };
    find(false, &|one, monitor| one.is_like(monitor) && one.is_at(monitor));
    find(false, &|one, monitor| one.is_like(monitor) && one.connector.is_none());
    find(true, &|one, monitor| one.is_like(monitor));
    find(false, &|one, monitor| !one.names_a_monitor() && one.is_at(monitor));
    found
}

/// Writes the layout of a display into the user's file, or with none that it has none of its own. `at` is its place
/// among the `monitors` that are there. All else that is said of it stays.
pub fn write_display_layout(
    file: &Path,
    monitors: &[Monitor],
    at: usize,
    layout: Option<TilingLayout>,
) -> Result<(), NotWritten> {
    let Some(monitor) = monitors.get(at) else { return Err(NotWritten::Wrong("there is no such display".into())) };
    let layout = value(layout)?;
    change(file, "display", |tables| {
        let said: Vec<_> = tables.iter().map(|table| table.clone().try_into().unwrap_or_default()).collect();
        match (of_monitors(&said, monitors)[at], &layout) {
            (Some(one), Some(layout)) => drop(tables[one].insert(LAYOUT.into(), layout.clone())),
            // The table stays, also when nothing else is seen in it: it can have keys that this version does not know.
            (Some(one), None) => drop(tables[one].remove(LAYOUT)),
            (None, Some(layout)) => {
                let Monitor { make, model, serial, connector } = monitor;
                let all = [("make", make), ("model", model), ("serial", serial), ("connector", connector)];
                let said = all.into_iter().filter(|(_, is)| !is.is_empty());
                let said = said.map(|(name, is)| (name.to_owned(), Value::from(is.clone())));
                tables.push(said.chain([(LAYOUT.to_owned(), layout.clone())]).collect());
            }
            (None, None) => {}
        }
    })
}

/// The same for the workspace with a number.
pub fn write_workspace_layout(file: &Path, workspace: u32, layout: Option<TilingLayout>) -> Result<(), NotWritten> {
    let (number, layout) = (Value::from(workspace), value(layout)?);
    change(file, "workspaces.layout", |tables| {
        let at = tables.iter().position(|table| table.get("workspace") == Some(&number));
        match (at, &layout) {
            (Some(at), Some(layout)) => drop(tables[at].insert(LAYOUT.into(), layout.clone())),
            (Some(at), None) => drop(tables.remove(at)),
            (None, Some(layout)) => tables.push(Table::from_iter([
                ("workspace".to_owned(), number.clone()),
                (LAYOUT.to_owned(), layout.clone()),
            ])),
            (None, None) => {}
        }
    })
}

const LAYOUT: &str = "layout";

impl TilingLayout {
    /// The one with this name in the file.
    pub fn named(name: &str) -> Option<Self> {
        Value::from(name).try_into().ok()
    }
}

fn value(layout: Option<TilingLayout>) -> Result<Option<Value>, NotWritten> {
    layout.map(Value::try_from).transpose().map_err(|error| NotWritten::Wrong(error.to_string()))
}

/// Changes a list of tables in the file.
fn change(file: &Path, key: &str, with: impl Fn(&mut Vec<Table>)) -> Result<(), NotWritten> {
    write(file, key, |said| {
        let mut tables = said.and_then(|said| said.try_into().ok()).unwrap_or_default();
        with(&mut tables);
        (!tables.is_empty()).then(|| tables.into())
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn monitor(serial: &str, connector: &str) -> Monitor {
        Monitor { make: "Dell".into(), model: "U2723".into(), serial: serial.into(), connector: connector.into() }
    }

    /// From lines of a file.
    fn said(text: &str) -> Vec<Display> {
        let mut table: Table = text.parse().unwrap();
        table.remove("display").unwrap().try_into().unwrap()
    }

    /// The text of a file after a change.
    fn after(text: &str, change: impl Fn(&Path) -> Result<(), NotWritten>) -> String {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("settings.toml");
        fs::write(&file, text).unwrap();
        change(&file).unwrap();
        fs::read_to_string(&file).unwrap()
    }

    #[test]
    fn a_monitor_has_what_is_said_of_it_in_any_socket() {
        let said = said(
            "[[display]]\nconnector = 'DP-1'\n[[display]]\nmodel = 'U2723'\nserial = 'a'\nconnector = 'DP-2'\n\
             [[display]]\nlayout = 'free'",
        );
        let other = Monitor { connector: "DP-1".into(), ..Monitor::default() };
        assert_eq!(of_monitors(&said, &[monitor("a", "DP-1"), monitor("b", "DP-2")]), [Some(1), None]);
        assert_eq!(of_monitors(&said, &[other, monitor("b", "DP-1")]), [Some(0), Some(0)]);
    }

    #[test]
    fn of_two_that_are_alike_the_connector_says_which_is_which() {
        let two = "[[display]]\nmodel = 'U2723'\nconnector = 'DP-1'\n[[display]]\nmodel = 'U2723'\nconnector = 'DP-2'";
        let of = |connectors: [&str; 2]| of_monitors(&said(two), &connectors.map(|to| monitor("", to)));
        assert_eq!(of(["DP-2", "DP-1"]), [Some(1), Some(0)]);
        assert_eq!(of(["DP-5", "DP-1"]), [Some(1), Some(0)], "the one in its place comes first");
        assert_eq!(of_monitors(&said(two)[..1], &["DP-1", "DP-5"].map(|to| monitor("", to))), [Some(0), None]);
        let both = said("[[display]]\nmodel = 'U2723'");
        assert_eq!(of_monitors(&both, &["DP-1", "DP-5"].map(|to| monitor("", to))), [Some(0); 2]);
    }

    #[test]
    fn the_layout_of_a_display_is_written_beside_what_else_is_said_of_it() {
        let monitors = [monitor("a", "DP-1"), monitor("", "DP-2")];
        let set = |text: &str, at, layout| after(text, |file| write_display_layout(file, &monitors, at, layout));
        let mine = "# mine\n[[display]]\nserial = \"a\" # the left one\nscale = 2\n";
        let with = set(mine, 0, Some(TilingLayout::Dwindle));
        assert_eq!(with, "# mine\n[[display]]\nserial = \"a\" # the left one\nscale = 2\nlayout = \"dwindle\"\n");
        assert_eq!(set(&with, 0, None), mine, "a key that is not known stays, and what it is said of");

        let new = set("", 1, Some(TilingLayout::Scrolling));
        let which = "connector = \"DP-2\"\nmake = \"Dell\"\nmodel = \"U2723\"\n";
        let which_and = which.replace("make", "layout = \"scrolling\"\nmake");
        assert_eq!(new, format!("[[display]]\n{which_and}"));
        assert_eq!(set(&new, 1, None), format!("[[display]]\n{which}"));
        assert_eq!(set("", 1, None), "");
    }

    #[test]
    fn the_layout_of_a_workspace_is_written_by_its_number() {
        let set = |text: &str, number, layout| after(text, |file| write_workspace_layout(file, number, layout));
        let two = "[[workspaces.layout]]\nworkspace = 2\nlayout = \"free\"\n";
        assert_eq!(set(two, 2, Some(TilingLayout::Dwindle)), two.replace("free", "dwindle"));
        let both = set(two, 3, Some(TilingLayout::Scrolling));
        assert!(both.starts_with(two) && both.ends_with("layout = \"scrolling\"\nworkspace = 3\n"), "{both}");
        assert!(!set(&both, 2, None).contains("workspace = 2"));
        assert!(!set(two, 2, None).contains("workspace"), "the last one goes with its header");
    }
}
