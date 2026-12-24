//! The apps of the dash: the pinned ones and those that run, each with its windows.

use std::{path::PathBuf, sync::Once};

use dwerg_services::apps::{self, App as Installed, Apps as AllApps, NEW_WINDOW, Session, Start, Watch};
use dwerg_settings::{Click, Dock, write_pinned};
use dwerg_ui::gpui::{App, AppContext, Context, Entity, SharedString, Task};

use crate::{
    model::{Desktop, Overview},
    surface::activation_token,
    words,
};

/// An app as the dash shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The id of an installed app, and what stands for it for a window whose app is not known.
    pub id: SharedString,
    /// Its name.
    pub name: SharedString,
    /// Its icon's name in the theme or path, or nothing.
    pub icon: SharedString,
    /// Whether it is always there.
    pub pinned: bool,
    /// Its windows, the one used last first.
    pub windows: Vec<u32>,
}

/// Something that the menu of an app offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Offer {
    /// To go to a window.
    Window(u32),
    /// To open the app, another window of it, or one of its actions.
    Start(Start),
    /// To be in the dash always.
    Pin,
    /// To be there only while it runs.
    Unpin,
    /// To close all of its windows.
    Quit,
}

/// All of them.
pub struct Apps {
    desktop: Entity<Desktop>,
    dock: Dock,
    /// The user's settings.
    file: Option<PathBuf>,
    /// The last change on its way there.
    saves: Task<()>,
    /// Until they are read there is no telling which pins are apps.
    installed: Option<AllApps>,
    entries: Vec<Entry>,
}

impl Apps {
    /// Reads the installed apps, and again whenever they change.
    pub fn start(dock: &Dock, file: Option<PathBuf>, desktop: Entity<Desktop>, cx: &mut App) -> Entity<Self> {
        let this = cx.new(|cx| {
            cx.observe(&desktop, |apps: &mut Self, _, cx| apps.refresh(cx)).detach();
            Self { desktop, dock: dock.clone(), file, saves: Task::ready(()), installed: None, entries: Vec::new() }
        });
        let variable = |name: &str| std::env::var(name).ok();
        let (folders, session) = (apps::folders(variable), Session::new(variable));
        let apps = this.downgrade();
        cx.spawn(async move |cx| {
            loop {
                // Watched first, so that no change between the two is missed.
                let watch = Watch::new(&folders);
                let (from, session) = (folders.clone(), session.clone());
                let installed = cx.background_spawn(async move { AllApps::read(&from, &session) }).await;
                let told = apps.update(cx, |apps, cx| {
                    apps.installed = Some(installed);
                    apps.refresh(cx);
                });
                if told.is_err() {
                    return;
                }
                let changed = match watch {
                    Ok(watch) => watch.changed().await,
                    Err(error) => Err(error),
                };
                if let Err(error) = changed {
                    return tracing::error!("installed apps are no longer watched: {error}");
                }
            }
        })
        .detach();
        this
    }

    /// The pinned ones and then the others, in the order they were opened in.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The app that a window belongs to.
    pub fn of_window(&self, window: u32) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.windows.contains(&window))
    }

    /// How many are pinned, and how many are not.
    pub fn counts(&self) -> [usize; 2] {
        let pinned = self.entries.iter().filter(|entry| entry.pinned).count();
        [pinned, self.entries.len() - pinned]
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(installed) = &self.installed else { return };
        let entries = entries(installed, &self.dock, self.desktop.read(cx));
        if entries != self.entries {
            self.entries = entries;
            cx.notify();
        }
    }

    /// Does what a click on an app does: goes to its window or starts it. With `another` it opens one more window, if
    /// the app can.
    pub fn press(&self, id: &str, another: bool, cx: &mut App) {
        let Some(entry) = self.entries.iter().find(|entry| entry.id == id) else { return };
        let app = self.installed.as_ref().and_then(|installed| installed.get(id));
        let another = another || self.dock.click == Click::NewWindow;
        match (entry.windows.first(), app) {
            (Some(_), Some(app)) if another && app.opens_windows() => self.launch(app.clone(), Start::NewWindow, cx),
            (Some(window), _) => self.desktop.read(cx).activate(*window),
            (None, Some(app)) => self.launch(app.clone(), Start::Open, cx),
            (None, None) => {}
        }
    }

    /// What the menu of an app offers, in sections.
    pub fn offers(&self, id: &str, cx: &App) -> Vec<Vec<(SharedString, Offer)>> {
        let Some(entry) = self.entries.iter().find(|entry| entry.id == id) else { return Vec::new() };
        let app = self.installed.as_ref().and_then(|installed| installed.get(id));
        offers(entry, app, self.desktop.read(cx))
    }

    /// Does what the menu of an app offers.
    pub fn take(&mut self, id: &str, offer: &Offer, cx: &mut Context<Self>) {
        match offer {
            Offer::Window(window) => self.desktop.read(cx).activate(*window),
            Offer::Start(what) => {
                let app = self.installed.as_ref().and_then(|installed| installed.get(id)).cloned();
                if let Some(app) = app {
                    self.launch(app, what.clone(), cx);
                }
            }
            Offer::Pin => self.pin(id, None, cx),
            Offer::Unpin => {
                self.dock.pinned.retain(|pin| of_pin(pin) != id);
                self.repin(cx);
            }
            Offer::Quit => {
                let windows = self.entries.iter().find(|entry| entry.id == id).map(|entry| entry.windows.clone());
                let desktop = self.desktop.read(cx);
                windows.unwrap_or_default().into_iter().for_each(|window| desktop.close(window));
            }
        }
    }

    /// Pins an app before another one, or after all of them. One that is pinned moves there.
    pub fn pin(&mut self, id: &str, before: Option<&str>, cx: &mut Context<Self>) {
        let pins = with_pin(&self.dock.pinned, id, before);
        if pins != self.dock.pinned {
            self.dock.pinned = pins;
            self.repin(cx);
        }
    }

    /// Takes an app one place onwards or back among the pinned ones. One that only runs is after them.
    pub fn step(&mut self, id: &str, onwards: bool, cx: &mut Context<Self>) {
        let Some(at) = self.entries.iter().position(|entry| entry.id == id) else { return };
        let pinned = |at: usize| self.entries.get(at).filter(|entry| entry.pinned).map(|entry| entry.id.clone());
        let to = match (pinned(at).is_some(), onwards) {
            (true, true) => pinned(at + 1).map(|_| pinned(at + 2)),
            (true, false) => at.checked_sub(1).map(pinned),
            (false, true) => None,
            (false, false) => Some(None),
        };
        if let Some(before) = to {
            self.pin(id, before.as_deref(), cx);
        }
    }

    /// Shows the pins that there are now, and saves them after what is being saved.
    fn repin(&mut self, cx: &mut Context<Self>) {
        self.refresh(cx);
        let Some(file) = self.file.clone() else { return };
        let (pinned, before) = (self.dock.pinned.clone(), std::mem::replace(&mut self.saves, Task::ready(())));
        self.saves = cx.background_spawn(async move {
            before.await;
            if let Err(error) = write_pinned(&file, &pinned) {
                // Some have a file that a program makes for them. The pins are then as they are until the session ends.
                static TOLD: Once = Once::new();
                TOLD.call_once(|| tracing::error!("pinned apps are not saved in {}: {error}", file.display()));
            }
        });
    }

    fn launch(&self, app: Installed, what: Start, cx: &mut App) {
        self.desktop.read(cx).show(Overview::Closed);
        let id = app.id.clone();
        activation_token(&id, cx, move |token, cx| {
            cx.background_spawn(async move {
                if let Err(error) = apps::start(&app, &what, token.as_deref()).await {
                    tracing::error!("{} did not start: {error}", app.id);
                }
            })
            .detach();
        });
    }
}

/// The app's id in a pin, which some write with the ending of its file.
fn of_pin(pin: &str) -> &str {
    pin.strip_suffix(".desktop").unwrap_or(pin)
}

/// The pins with an app before another one, or after all of them. One that no app is installed for keeps its place.
fn with_pin(pins: &[String], id: &str, before: Option<&str>) -> Vec<String> {
    let (own, mut pins): (Vec<_>, Vec<_>) = pins.iter().cloned().partition(|pin| of_pin(pin) == id);
    let at = before.and_then(|before| pins.iter().position(|pin| of_pin(pin) == before));
    let own = own.into_iter().next().unwrap_or_else(|| id.to_owned());
    pins.insert(at.unwrap_or(pins.len()), own);
    pins
}

fn offers(entry: &Entry, app: Option<&Installed>, desktop: &Desktop) -> Vec<Vec<(SharedString, Offer)>> {
    // A dialog comes to the front with its window.
    let windows = entry.windows.iter().filter_map(|id| Some((id, desktop.windows.get(id)?)));
    let windows = windows.filter(|(_, window)| window.parent == 0).map(|(id, window)| {
        let title = if window.title.is_empty() { entry.name.clone() } else { one_line(&window.title) };
        (title, Offer::Window(*id))
    });
    let mut more = Vec::new();
    if let Some(app) = app {
        if app.opens_windows() && app.action(NEW_WINDOW).is_none() {
            more.push((words::NEW_WINDOW.into(), Offer::Start(Start::NewWindow)));
        }
        let action = |action: &apps::Action| {
            let what = if action.id == NEW_WINDOW { Start::NewWindow } else { Start::Action(action.id.clone()) };
            (one_line(&action.name), Offer::Start(what))
        };
        more.extend(app.actions.iter().map(action));
    }
    match (entry.pinned, app) {
        (true, _) => more.push((words::UNPIN.into(), Offer::Unpin)),
        (false, Some(_)) => more.push((words::PIN.into(), Offer::Pin)),
        (false, None) => {}
    }
    let quit = (!entry.windows.is_empty()).then(|| (words::QUIT.into(), Offer::Quit));
    vec![windows.collect(), more, quit.into_iter().collect()]
}

/// GPUI can not measure a text that has several.
fn one_line(text: &str) -> SharedString {
    text.split_whitespace().collect::<Vec<_>>().join(" ").into()
}

fn entries(installed: &AllApps, dock: &Dock, desktop: &Desktop) -> Vec<Entry> {
    let entry = |app: &Installed, pinned| Entry {
        id: app.id.clone().into(),
        name: app.name.clone().into(),
        icon: app.icon.clone().into(),
        pinned,
        windows: Vec::new(),
    };
    let mut entries: Vec<Entry> = Vec::new();
    for id in &dock.pinned {
        let app = installed.get(of_pin(id));
        if let Some(app) = app.filter(|app| entries.iter().all(|entry| entry.id != app.id)) {
            entries.push(entry(app, true));
        }
    }
    let pinned = entries.len();
    for (number, window) in desktop.recent() {
        let app = installed.of_window(&window.app_id);
        let found = match app {
            Some(app) => entry(app, false),
            None => unknown(number, &window.app_id, &window.title),
        };
        match entries.iter_mut().find(|entry| entry.id == found.id) {
            Some(entry) => entry.windows.push(number),
            None if dock.running => entries.push(Entry { windows: vec![number], ..found }),
            None => {}
        }
    }
    // The compositor counts its windows up, so this is the order in which the apps came, whatever is used now.
    entries[pinned..].sort_by_key(|entry| entry.windows.iter().min().copied());
    entries
}

/// Stands for the app of a window that no desktop file fits.
fn unknown(number: u32, app_id: &str, title: &str) -> Entry {
    let (id, name) = match app_id {
        "" => (format!("window {number}"), title),
        _ => (app_id.to_owned(), app_id.rsplit('.').next().unwrap_or(app_id)),
    };
    let name = if name.is_empty() { words::UNKNOWN_APP } else { name };
    Entry { id: id.into(), name: name.to_owned().into(), icon: "".into(), pinned: false, windows: Vec::new() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::tests::with_windows;

    /// Files with two apps in a folder of their own.
    fn installed() -> AllApps {
        let dir = tempfile::tempdir().unwrap();
        for (id, name) in [("org.example.Files", "Files"), ("org.example.Notes", "Notes")] {
            let text = format!("[Desktop Entry]\nType=Application\nName={name}\nIcon={name}\nExec=x");
            std::fs::write(dir.path().join(format!("{id}.desktop")), text).unwrap();
        }
        AllApps::read(&[dir.path().to_owned()], &Session::default())
    }

    fn shown(pinned: &[&str], running: bool, windows: &[&str]) -> Vec<(String, bool, Vec<u32>)> {
        let dock = Dock { pinned: pinned.iter().map(ToString::to_string).collect(), running, ..Dock::default() };
        let entries = entries(&installed(), &dock, &with_windows(windows));
        entries.into_iter().map(|entry| (entry.name.to_string(), entry.pinned, entry.windows)).collect()
    }

    #[test]
    fn the_pinned_come_first_and_then_what_runs_in_the_order_it_came() {
        let windows = ["org.example.Notes", "org.other.Paint", "org.example.Files", "org.example.Notes", ""];
        let files = ("Files".into(), true, vec![3]);
        let others =
            [("Notes".into(), false, vec![4, 1]), ("Paint".into(), false, vec![2]), ("Title 5".into(), false, vec![5])];
        let pins = ["org.example.Files.desktop", "org.example.Gone", "org.example.Files"];
        assert_eq!(shown(&pins, true, &windows), [std::slice::from_ref(&files), &others].concat());
        assert_eq!(shown(&pins, false, &windows), [files]);
        assert_eq!(shown(&[], true, &[]), []);
    }

    #[test]
    fn a_pin_goes_before_another_or_to_the_end() {
        let pins = ["a", "gone", "b.desktop", "c"].map(String::from);
        for (id, before, after) in [
            ("c", Some("b"), ["a", "gone", "c", "b.desktop"].as_slice()),
            ("b", Some("a"), &["b.desktop", "a", "gone", "c"]),
            ("a", None, &["gone", "b.desktop", "c", "a"]),
            ("new", Some("a"), &["new", "a", "gone", "b.desktop", "c"]),
            ("new", None, &["a", "gone", "b.desktop", "c", "new"]),
            ("c", None, &["a", "gone", "b.desktop", "c"]),
        ] {
            assert_eq!(with_pin(&pins, id, before), after, "{id} before {before:?}");
        }
    }

    #[test]
    fn a_menu_has_the_windows_the_actions_and_what_fits_the_state() {
        let labels = |entry: &Entry, app: Option<&Installed>, desktop: &Desktop| -> Vec<Vec<String>> {
            let sections = offers(entry, app, desktop);
            sections.iter().map(|section| section.iter().map(|(label, _)| label.to_string()).collect()).collect()
        };
        let desktop = with_windows(&["org.example.Notes", "org.other.Paint", "org.example.Notes"]);
        let dock = Dock { pinned: vec!["org.example.Files".into()], ..Dock::default() };
        let all = installed();
        let [files, notes, paint] = <[Entry; 3]>::try_from(entries(&all, &dock, &desktop)).unwrap();
        let none = Vec::<String>::new();
        assert_eq!(
            labels(&files, all.get("org.example.Files"), &desktop),
            [none.clone(), vec!["New Window".into(), "Unpin".into()], none.clone()]
        );
        // The one used last is first, and the app's own words for another window take the place of ours.
        let mut app = all.get("org.example.Notes").unwrap().clone();
        let action = |id: &str, name: &str| apps::Action { id: id.into(), name: name.into(), exec: Vec::new() };
        app.actions = vec![action(NEW_WINDOW, "Neues Fenster"), action("todo", "New\nto-do")];
        assert_eq!(
            labels(&notes, Some(&app), &desktop),
            [vec!["Title 3", "Title 1"], vec!["Neues Fenster", "New to-do", "Pin to Dash"], vec!["Quit"]]
        );
        assert_eq!(offers(&notes, Some(&app), &desktop)[1][0].1, Offer::Start(Start::NewWindow));
        assert_eq!(labels(&paint, None, &desktop), [vec!["Title 2".to_owned()], none, vec!["Quit".into()]]);
    }
}
