//! The apps of the dash: the pinned ones and those that run, each with its windows.

use dwerg_services::apps::{self, App as Installed, Apps as AllApps, Session, Start, Watch};
use dwerg_settings::{Click, Dock};
use dwerg_ui::gpui::{App, AppContext, Context, Entity, SharedString};

use crate::model::{Desktop, Overview};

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

/// All of them.
pub struct Apps {
    desktop: Entity<Desktop>,
    dock: Dock,
    /// Until they are read there is no telling which pins are apps.
    installed: Option<AllApps>,
    entries: Vec<Entry>,
}

impl Apps {
    /// Reads the installed apps, and again whenever they change.
    pub fn start(dock: &Dock, desktop: Entity<Desktop>, cx: &mut App) -> Entity<Self> {
        let this = cx.new(|cx| {
            cx.observe(&desktop, |apps: &mut Self, _, cx| apps.refresh(cx)).detach();
            Self { desktop, dock: dock.clone(), installed: None, entries: Vec::new() }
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
    pub fn press(&self, id: &str, another: bool, cx: &App) {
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

    fn launch(&self, app: Installed, what: Start, cx: &App) {
        cx.background_spawn(async move {
            if let Err(error) = apps::start(&app, &what, None).await {
                tracing::error!("{} did not start: {error}", app.id);
            }
        })
        .detach();
        self.desktop.read(cx).show(Overview::Closed);
    }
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
        let app = installed.get(id.strip_suffix(".desktop").unwrap_or(id));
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
    let name = if name.is_empty() { "Unknown app" } else { name };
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
}
