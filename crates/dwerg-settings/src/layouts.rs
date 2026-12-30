//! What is said of single displays and single workspaces, each a table in a list, and which one is for which monitor.

use std::path::{Path, PathBuf};

use toml::{Table, Value};

use crate::{
    record::{Kind, Plugin, Setting, choices, table},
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
        /// Whether it is the primary one, with the dash and the numbered workspaces. The first that says so counts, while
        /// it is there.
        pub primary: Option<bool> = None => Displays / Shown: "Primary Display" { words: "main dash" },
        /// What it is there for. Without it, for a part of the desktop. The only display there is is always on.
        pub r#use: Option<Use> = None => Displays / Shown: "Use" { words: "projector turn disable join external" },
        /// How much larger everything is drawn on it. Without it, as suits its size.
        pub scale: Option<f64> = None => Displays / Shown: "Scale" {
            range: Some((1., 4.)), words: "zoom dpi hidpi larger text size", plugin: Plugin::Read,
        },
        /// How many pixels it shows. Without it, as many as it prefers.
        pub mode: Option<Size> = None => Displays / Shown: "Resolution" { words: "size pixels" },
        /// How often in a second it shows a new picture. Without it, as often as it can.
        pub rate: Option<f64> = None => Displays / Shown: "Refresh Rate" {
            range: Some((1., 1000.)), unit: "Hz", words: "hertz frames smooth", plugin: Plugin::Read,
        },
        /// Where its upper left corner is among the others, in pixels of the desktop. Without it, to the right of them. Where
        /// that would leave a gap they close up.
        pub place: Option<Place> = None => Displays / Shown: "Arrangement" {
            range: Some((-100_000., 100_000.)), words: "position left right above below order", plugin: Plugin::Read,
        },
        /// How it is turned, counter clockwise, and whether it is mirrored before. Without it, not at all.
        pub transform: Option<Turn> = None => Displays / Shown: "Rotation" {
            words: "rotate turn portrait landscape orientation upside down",
        },
        /// When it waits for a picture that is late. Without it, always on a built-in panel and for games on a monitor.
        pub vrr: Option<Vary> = None => Displays / Shown: "Variable Refresh Rate" {
            words: "freesync g-sync adaptive sync tearing",
        },
        /// How windows share its workspaces. Without it, as everywhere.
        pub layout: Option<TilingLayout> = None => Windows / Shown: "Layout" { words: "tiling", plugin: Plugin::Read },
        /// Whether it is an OLED, which wears out where a picture stands still. Without an answer it is none.
        pub oled: Option<bool> = None => Displays / Shown: "OLED" { words: "burn-in screensaver" },
        /// The file of its colour profile. Without it, the one that the system has for it. An empty one is none.
        pub profile: Option<PathBuf> = None => Displays / Shown: "Color Profile" {
            words: "colour icc icm calibration colorimeter colord gamut", plugin: Plugin::Never,
        },
        /// The temperature of its white, in kelvin. Without it, 6500, and on a built-in panel nearer to the light in the room
        /// where a sensor sees its colour.
        pub white_point: Option<u32> = None => Displays / Shown: "White Point" {
            range: Some((3000., 10_000.)), unit: "K", words: "colour temperature warm cold true tone ambient",
        },
    }

    /// The layout of one workspace: `[[workspaces.layout]]`. It does nothing without either.
    pub struct WorkspaceLayout {
        /// The number of the workspace, from 1 on.
        pub workspace: Option<u32> = None => Workspaces / Shown: "Workspace" { range: Some((1., 36.)) },
        /// How windows share it.
        pub layout: Option<TilingLayout> = None => Workspaces / Shown: "Layout",
    }

    /// The display of one workspace: `[[workspaces.pin]]`. It does nothing without either. Of several for one workspace the
    /// first whose display is connected counts.
    pub struct WorkspacePin {
        /// The number of the workspace, from 1 on.
        pub workspace: Option<u32> = None => Workspaces / Shown: "Workspace" { range: Some((1., 36.)) },
        /// Its display, by the connector or by maker and model.
        pub output: Option<String> = None => Workspaces / Shown: "Display",
    }
}

choices! {
    /// What a display is there for.
    pub enum Use {
        /// It has a part of the desktop of its own.
        Extend = "extend": "Extend",
        /// It shows what the primary one does.
        Mirror = "mirror": "Mirror",
        /// It is dark, as if it was not there.
        Off = "off": "Off",
    }

    /// How a display is turned, by the names that `wlr-randr` has for it.
    pub enum Turn {
        /// Not at all.
        Normal = "normal": "Not Rotated",
        /// By a quarter.
        Quarter = "90": "90° Counterclockwise",
        /// Upside down.
        Half = "180": "180°",
        /// By three quarters.
        ThreeQuarters = "270": "90° Clockwise",
        /// Mirrored from left to right.
        Flipped = "flipped": "Flipped",
        /// The same, and then by a quarter.
        FlippedQuarter = "flipped-90": "Flipped, 90° Counterclockwise",
        /// The same, and then upside down.
        FlippedHalf = "flipped-180": "Flipped, 180°",
        /// The same, and then by three quarters.
        FlippedThreeQuarters = "flipped-270": "Flipped, 90° Clockwise",
    }

    /// When a display waits for a picture that is late.
    pub enum Vary {
        /// At any time.
        Always = "always": "Always",
        /// While a game fills it.
        Games = "games": "In Games",
        /// Never.
        Off = "off": "Off",
    }
}

/// A width and a height in pixels, like `2560x1440`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Size {
    /// From side to side.
    pub width: u16,
    /// From top to bottom.
    pub height: u16,
}

impl TryFrom<String> for Size {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let number = |text: &str| text.trim().parse().ok().filter(|side| *side > 0);
        let sides = text.split_once('x').and_then(|(width, height)| Some((number(width)?, number(height)?)));
        sides.map(|(width, height)| Self { width, height }).ok_or("no width and height")
    }
}

impl From<Size> for String {
    fn from(Size { width, height }: Size) -> Self {
        format!("{width}x{height}")
    }
}

impl Setting for Size {
    fn kind() -> Kind {
        Kind::Size
    }
}

/// How far to the right and how far down something is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Place(pub i32, pub i32);

impl Setting for Place {
    fn kind() -> Kind {
        Kind::Place
    }
}

/// What a monitor says it is, and where it is connected. A text is empty where there is nothing to say.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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

impl Monitor {
    /// Whether that is its connector, or its maker and model.
    pub fn is_called(&self, name: &str) -> bool {
        let words = [&*self.make, &*self.model].into_iter().filter(|word| !word.is_empty());
        !name.is_empty() && (self.connector == name || words.collect::<Vec<_>>().join(" ") == name)
    }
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

/// Something that a display has of its own, and its name in the file. With nothing it has it no more.
pub type Said = (&'static str, Option<Value>);

/// What some displays have of their own, each by its place among the monitors that are there.
pub type SaidOf = Vec<(usize, Vec<Said>)>;

/// Writes what a display has of its own into the user's file, all at once. `at` is its place among the `monitors` that are
/// there. All else that is said of it stays.
///
/// The answer is what the file said before. To write that is the way back, for one who cannot see anything in a new mode.
pub fn write_display(file: &Path, monitors: &[Monitor], at: usize, values: &[Said]) -> Result<Vec<Said>, NotWritten> {
    let before = write_displays(file, monitors, &[(at, values.to_vec())])?;
    Ok(before.into_iter().flat_map(|(_, before)| before).collect())
}

/// The same for several displays, in one change of the file.
pub fn write_displays(file: &Path, monitors: &[Monitor], all: &[(usize, Vec<Said>)]) -> Result<SaidOf, NotWritten> {
    are_there(monitors, all)?;
    let mut before = Vec::new();
    write(file, DISPLAYS, |said| {
        let (new, was) = arranged(file, said, monitors, all);
        before = was;
        new
    })?;
    Ok(before)
}

/// The list of all displays in the file.
pub(crate) const DISPLAYS: &str = "display";

/// Whether each is one of the monitors.
pub(crate) fn are_there(monitors: &[Monitor], all: &[(usize, Vec<Said>)]) -> Result<(), NotWritten> {
    let is_there = all.iter().all(|(at, _)| *at < monitors.len());
    if is_there { Ok(()) } else { Err(NotWritten::Wrong("there is no such display".into())) }
}

/// What some displays have of their own, by names that need not last.
pub(crate) type SomeOf<'a> = Vec<OneOf<'a>>;
type OneOf<'a> = (usize, Vec<(&'a str, Option<Value>)>);

/// The list with what some displays have of their own, and what it said of that before.
pub(crate) fn arranged<'a>(
    file: &Path,
    said: Option<Value>,
    monitors: &[Monitor],
    all: &[OneOf<'a>],
) -> (Option<Value>, SomeOf<'a>) {
    let mut tables = tables(said);
    let of = matches(&tables, monitors);
    let own = |at: usize| of[at].map(|one| tables[one].clone()).unwrap_or_default();
    let before = |(at, values): &OneOf<'a>| {
        let own = own(*at);
        (*at, values.iter().map(|(name, _)| (*name, own.get(*name).cloned())).collect())
    };
    let before = all.iter().map(before).collect();
    let after: Vec<_> = (0..monitors.len())
        .map(|at| {
            let mut own = own(at);
            for (name, value) in all.iter().filter(|(one, _)| *one == at).flat_map(|(_, values)| values) {
                match value {
                    Some(value) => drop(own.insert((*name).into(), value.clone())),
                    None => drop(own.remove(*name)),
                }
            }
            own
        })
        .collect();
    for (at, monitor) in monitors.iter().enumerate() {
        if of[at].map_or(after[at].is_empty(), |one| after[at] == tables[one]) {
            continue;
        }
        let are_alike = (0..monitors.len()).filter(|other| of[*other] == of[at]).all(|other| after[other] == after[at]);
        match of[at] {
            Some(one) if are_alike => tables[one] = after[at].clone(),
            // One that is said of several goes on for the others.
            _ => {
                let mut own = after[at].clone();
                ["make", "model", "serial", "connector"].iter().for_each(|name| drop(own.remove(*name)));
                own.extend(table_of(monitor));
                tables.push(own);
            }
        }
    }
    // One that only says which monitor it is for, as it is written here, says nothing, unless another one would do then.
    for (at, _) in all {
        let empty = table_of(&monitors[*at]);
        if let Some(one) = tables.iter().position(|table| *table == empty) {
            let table = tables.remove(one);
            if matches(&tables, monitors)[*at].is_some() {
                tables.insert(one, table);
            }
        }
    }
    ((!tables.is_empty() || crate::read::inherited(file, DISPLAYS).is_some()).then(|| tables.into()), before)
}

/// The tables of a list. What is none counts as nothing.
pub(crate) fn tables(said: Option<Value>) -> Vec<Table> {
    said.and_then(|said| said.try_into().ok()).unwrap_or_default()
}

/// For each monitor the table that is for it.
pub(crate) fn matches(tables: &[Table], monitors: &[Monitor]) -> Vec<Option<usize>> {
    of_monitors(&tables.iter().map(who).collect::<Vec<_>>(), monitors)
}

/// Which monitor a table is for. Whatever else is in it may be wrong, and costs only itself when the file is read.
fn who(table: &Table) -> Display {
    let text = |name: &str| table.get(name).and_then(Value::as_str).map(str::to_owned);
    let [make, model, serial, connector] = ["make", "model", "serial", "connector"].map(text);
    Display { make, model, serial, connector, ..Display::default() }
}

/// What says which monitor a table is for.
fn table_of(Monitor { make, model, serial, connector }: &Monitor) -> Table {
    let all = [("make", make), ("model", model), ("serial", serial), ("connector", connector)];
    let said = all.into_iter().filter(|(_, is)| !is.is_empty());
    said.map(|(name, is)| (name.to_owned(), Value::from(is.clone()))).collect()
}

/// The same for its layout alone.
pub fn write_display_layout(
    file: &Path,
    monitors: &[Monitor],
    at: usize,
    layout: Option<TilingLayout>,
) -> Result<(), NotWritten> {
    write_display(file, monitors, at, &[(LAYOUT, value(layout)?)]).map(drop)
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
        (!tables.is_empty() || crate::read::inherited(file, key).is_some()).then(|| tables.into())
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, fs};

    use super::*;
    use crate::{Origin, Settings};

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
    fn a_monitor_is_called_by_its_connector_or_by_maker_and_model() {
        let monitor = |make: &str, model: &str| Monitor {
            make: make.into(),
            model: model.into(),
            connector: "DP-1".into(),
            ..Monitor::default()
        };
        assert!(["DP-1", "Dell U2723"].iter().all(|name| monitor("Dell", "U2723").is_called(name)));
        assert!(!["", "Dell", "U2723", "DP-2"].iter().any(|name| monitor("Dell", "U2723").is_called(name)));
        assert!(monitor("", "U2723").is_called("U2723") && !monitor("", "").is_called(""));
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
        assert_eq!(set(&new, 1, None), "", "nothing is left of one that was made here");
        let mine = "# mine\n[power]\nscreen-off = 600\n";
        assert_eq!(set(&set(mine, 1, Some(TilingLayout::Scrolling)), 1, None), mine);
        let other = format!("[[display]]\n{which}scale = 2\n");
        assert_eq!(set(&format!("{other}layout = \"scrolling\"\n"), 1, None), other);
        assert_eq!(set("", 1, None), "");
    }

    #[test]
    fn a_wrong_value_does_not_hide_which_monitor_a_table_is_for() {
        let monitors = [monitor("a", "DP-1")];
        for wrong in ["scale = 'large'", "layout = 'dwindel'", "mode = 1080", "make = 3", "none = 1"] {
            let mine = format!("[[display]]\nserial = 'a'\n{wrong}\n");
            let new = after(&mine, |file| write_display(file, &monitors, 0, &[("rate", Some(60.into()))]).map(drop));
            assert_eq!(new, format!("{mine}rate = 60\n"));
            let (settings, mistakes) = Settings::from_layers([(Origin::User, new)], &Settings::default());
            assert_eq!(mistakes.len(), 1, "{mistakes:?}");
            let at = of_monitors(&settings.display, &monitors)[0].unwrap();
            assert_eq!(settings.display[at].rate, Some(60.), "what was chosen counts beside {wrong}");
        }
    }

    #[test]
    fn what_a_display_had_before_is_the_way_back() {
        let monitors = [monitor("a", "DP-1")];
        let mine = "[[display]]\nserial = \"a\"\nmode = \"1920x1080\" # it is old\n";
        let new = [("mode", Some("2560x1440".into())), ("rate", Some(144.into()))];
        let back = RefCell::new(Vec::new());
        let with = after(mine, |file| write_display(file, &monitors, 0, &new).map(|before| drop(back.replace(before))));
        assert!(with.contains("mode = \"2560x1440\" # it is old") && with.contains("rate = 144"), "{with}");
        assert_eq!(*back.borrow(), [("mode", Some("1920x1080".into())), ("rate", None)]);
        assert_eq!(after(&with, |file| write_display(file, &monitors, 0, &back.borrow()).map(drop)), mine);
    }

    #[test]
    fn of_two_that_share_what_is_said_only_one_gets_something_else() {
        let monitors = ["DP-1", "DP-2"].map(|to| monitor("", to));
        let mine = "[[display]]\nmodel = \"U2723\" # both\nscale = 1.5\nmode = \"1920x1080\"\n";
        let set = |text: &str, all: &[(usize, Vec<Said>)]| {
            let back = RefCell::new(Vec::new());
            let to = after(text, |file| write_displays(file, &monitors, all).map(|before| drop(back.replace(before))));
            (to, back.into_inner())
        };
        let of = |text: &str| {
            let said = said(text);
            let of = of_monitors(&said, &monitors);
            of.into_iter().map(|one| one.map(|one| (said[one].scale, said[one].mode.is_some()))).collect::<Vec<_>>()
        };
        let (one, _) = set(mine, &[(0, vec![("scale", Some(2.0.into()))])]);
        assert!(one.starts_with(mine), "{one}");
        assert_eq!(of(&one), [Some((Some(2.), true)), Some((Some(1.5), true))]);

        let both = |scale: f64, other: f64| {
            [(0, vec![("scale", Some(scale.into()))]), (1, vec![("scale", Some(other.into()))])]
        };
        let (two, back) = set(mine, &both(2., 3.));
        assert_eq!(of(&two), [Some((Some(2.), true)), Some((Some(3.), true))]);
        assert_eq!(back, both(1.5, 1.5), "each had what was said of both");
        assert_eq!(set(mine, &both(2., 2.)).0, mine.replace("1.5", "2.0"));

        let none = |at| (at, vec![("scale", None), ("mode", None)]);
        assert_eq!(of(&set(mine, &[none(0)]).0), [Some((None, false)), Some((Some(1.5), true))]);
        assert_eq!(set(mine, &[none(0), none(1)]).0, "[[display]]\nmodel = \"U2723\" # both\n");
    }

    #[test]
    fn a_table_that_goes_takes_only_its_own_comments() {
        let monitors = [monitor("a", "DP-1"), monitor("b", "DP-2"), monitor("c", "DP-3")];
        let which =
            |serial, at| format!("connector = \"DP-{at}\"\nmake = \"Dell\"\nmodel = \"U2723\"\nserial = \"{serial}\"");
        let table = |serial, at, rest| {
            format!("# {serial}\n[[display]]\n{}\nscale = 2 # of {serial}\n{rest}", which(serial, at))
        };
        let mine = [table("a", 1, "oled = true\n"), table("b", 2, ""), table("c", 3, "")].join("\n");
        let gone = |at| (at, vec![("scale", None)]);
        let new = after(&mine, |file| write_displays(file, &monitors, &[gone(0), gone(1)]).map(drop));
        assert!(!new.contains("serial = \"b\"") && new.contains("oled") && !new.contains("of a"), "{new}");
        assert!(new.contains("# a\n") && new.contains("scale = 2 # of c"), "{new}");
    }

    #[test]
    fn a_size_is_two_numbers() {
        let size = |text: &str| Size::try_from(text.to_owned()).ok().map(String::from);
        assert_eq!(size("2560 x 1440").as_deref(), Some("2560x1440"));
        for wrong in ["", "2560", "2560x", "0x1440", "2560x1440@60", "-1x5", "70000x1"] {
            assert_eq!(size(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn clearing_the_only_managed_workspace_layout_hides_it() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("settings.toml");
        fs::write(folder.path().join("fspec.toml"), "[[workspaces.layout]]\nworkspace = 2\nlayout = 'free'\n").unwrap();
        write_workspace_layout(&file, 2, None).unwrap();
        let (settings, mistakes) = crate::read_settings(&file, None);
        assert!(mistakes.is_empty(), "{mistakes:?}");
        assert_eq!(settings.origin("workspaces.layout"), &Origin::User);
        assert!(settings.workspaces.layout.is_empty());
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
