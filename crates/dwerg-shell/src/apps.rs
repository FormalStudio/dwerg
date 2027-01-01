//! The apps of the dash: the pinned ones and those that run, each with its windows.

use std::path::{Path, PathBuf};

use dwerg_services::{
    apps::{self, App as Installed, Apps as AllApps, NEW_WINDOW, Session, Start, Watch},
    audio::Playing,
    games::{self, Places},
    media::Player,
};
use dwerg_settings::{Click, Dock, PinChange, of_pin, write_pin};
use dwerg_ui::gpui::{App, AppContext, Context, DisplayId, Entity, SharedString, Task};
use wayland_client::protocol::wl_surface::WlSurface;

use crate::{
    model::{Desktop, Overview, Window},
    surface::activation_token_from,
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
    /// Whether it is an installed app. Only such a one can be pinned.
    pub installed: bool,
    /// Whether it is always there.
    pub pinned: bool,
    /// Its windows, the one used last first.
    pub windows: Vec<u32>,
}

/// An installed app that something is of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// Its id.
    pub id: SharedString,
    /// Its name.
    pub name: SharedString,
    /// Its icon's name in the theme or path, or nothing.
    pub icon: SharedString,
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
    /// The last change on its way there, and how many there were.
    saves: Task<()>,
    changes: usize,
    /// Whether one of them is not there yet.
    saving: bool,
    /// Until they are read there is no telling which pins are apps.
    installed: Option<AllApps>,
    /// Those of the launchers, which have no desktop file.
    games: Vec<Installed>,
    looking: Task<()>,
    /// Those that are pinned and all that run, also when the dash leaves the latter out.
    entries: Vec<Entry>,
}

impl Apps {
    /// Reads the installed apps, and again whenever they change.
    pub fn start(dock: &Dock, file: Option<PathBuf>, desktop: Entity<Desktop>, cx: &mut App) -> Entity<Self> {
        let this = cx.new(|cx| {
            cx.observe(&desktop, |apps: &mut Self, _, cx| apps.refresh(cx)).detach();
            Self {
                desktop,
                dock: dock.clone(),
                file,
                saves: Task::ready(()),
                changes: 0,
                saving: false,
                installed: None,
                games: Vec::new(),
                looking: Task::ready(()),
                entries: Vec::new(),
            }
        });
        let variable = |name: &str| std::env::var(name).ok();
        let (folders, session) = (apps::folders(variable), Session::new(variable));
        let apps = this.downgrade();
        cx.spawn(async move |cx| {
            loop {
                let (from, session) = (folders.clone(), session.clone());
                // Watched first, so that no change between the two is missed.
                let read = async move { (Watch::new(&from), AllApps::read(&from, &session), games()) };
                let (watch, mut installed, games) = cx.background_spawn(read).await;
                let told = apps.update(cx, |apps, cx| {
                    installed.set_games(&games);
                    apps.games = games;
                    apps.installed = Some(installed);
                    apps.refresh(cx);
                    // The names are known now, also when the dash is as it was.
                    cx.notify();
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

    /// Looks for games that came or went. Nobody watches the files of the launchers.
    pub(crate) fn look_for_games(&mut self, cx: &mut Context<Self>) {
        let read = cx.background_spawn(async { games() });
        self.looking = cx.spawn(async move |apps, cx| {
            let games = read.await;
            let _ = apps.update(cx, |apps, cx| {
                let Some(installed) = apps.installed.as_mut().filter(|_| apps.games != games) else { return };
                installed.set_games(&games);
                apps.games = games;
                apps.refresh(cx);
                cx.notify();
            });
        });
    }

    /// Has other settings. Pins that are on their way into the file are newer than those that come from it.
    pub fn set_dock(&mut self, dock: &Dock, cx: &mut Context<Self>) {
        let pinned = if self.saving { self.dock.pinned.clone() } else { dock.pinned.clone() };
        let same = self.dock.running == dock.running;
        self.dock = Dock { pinned, ..dock.clone() };
        self.refresh(cx);
        if !same {
            cx.notify();
        }
    }

    /// All that are installed, once they are read.
    pub(crate) fn installed(&self) -> Option<&AllApps> {
        self.installed.as_ref()
    }

    /// Starts what the user has written.
    pub(crate) fn run(&self, app: Installed, cx: &mut App) {
        self.launch(app, Start::Open, cx);
    }

    /// The user's settings file.
    pub fn file(&self) -> Option<&Path> {
        self.file.as_deref()
    }

    /// Those in the dash: the pinned ones and then the others, in the order they were opened in.
    pub fn entries(&self) -> &[Entry] {
        in_dash(&self.entries, &self.dock)
    }

    /// What belongs in the overview, including apps that have never run.
    pub fn shown(&self) -> impl Iterator<Item = &Installed> {
        self.installed.iter().flat_map(AllApps::iter).filter(|app| app.shown)
    }

    /// What the search finds: these and the games.
    pub fn found(&self) -> impl Iterator<Item = &Installed> {
        self.installed.iter().flat_map(AllApps::iter).filter(|app| app.shown || app.game)
    }

    /// The windows of an app, the one used last first.
    pub(crate) fn windows_of(&self, id: &str) -> Vec<u32> {
        self.entries.iter().find(|entry| entry.id == id).map(|entry| entry.windows.clone()).unwrap_or_default()
    }

    /// The app that a window belongs to.
    pub fn of_window(&self, window: u32) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.windows.contains(&window))
    }

    /// What the app with this id is called, which can be nothing. `None` until the installed ones are read.
    pub fn name_of(&self, app_id: &str) -> Option<SharedString> {
        let app = self.installed.as_ref()?.of_window(app_id);
        Some(one_line(app.map_or(app_id, |app| &app.name)))
    }

    /// The installed app with this id, or else the one that is called this.
    pub fn find(&self, id: Option<&str>, name: &str) -> Option<Found> {
        let installed = self.installed.as_ref()?;
        let by_id = id.filter(|id| !id.is_empty()).and_then(|id| installed.of_window(id));
        let app = by_id.or_else(|| installed.iter().find(|app| !name.is_empty() && app.name == name))?;
        Some(Found { id: app.id.clone().into(), name: one_line(&app.name), icon: app.icon.clone().into() })
    }

    /// Goes to the window that was used last of an app, or starts it.
    pub fn open(&self, id: &str, cx: &mut App) {
        let window = self.entries.iter().find(|entry| entry.id == id).and_then(|entry| entry.windows.first());
        match (window, self.installed.as_ref().and_then(|installed| installed.get(id))) {
            (Some(window), _) => self.desktop.read(cx).activate(*window),
            (None, Some(app)) => self.launch(app.clone(), Start::Open, cx),
            (None, None) => {}
        }
    }

    /// The app of a player, by its desktop file, its window's class or its process: its id, its name and its icon.
    pub fn of_player(&self, player: &Player, cx: &App) -> Option<[SharedString; 3]> {
        let app = player_app(self.installed.as_ref()?, self.desktop.read(cx), names(player), player.app())?;
        Some([app.id.clone().into(), one_line(&app.name), app.icon.clone().into()])
    }

    /// The name of the icon of an app that plays something.
    pub fn icon_of_stream(&self, playing: &Playing) -> SharedString {
        let installed = self.installed.iter();
        let of_app = installed.flat_map(|installed| playing.icons.iter().filter_map(|name| installed.of_window(name)));
        let icon = of_app.map(|app| &app.icon).next().or(playing.icons.first());
        icon.cloned().unwrap_or_default().into()
    }

    /// Goes to a player's window, or opens its app. Returns whether there is one or the other.
    pub fn raise(&self, player: &Player, cx: &mut App) -> bool {
        let app = self.of_player(player, cx).map(|[id, ..]| id);
        let desktop = self.desktop.read(cx);
        // One without a desktop file, or whose sound comes from a daemon, still has a window of its name.
        let named = window_of(names(player), desktop).map(|(number, _)| number);
        let own = || self.entries.iter().find(|entry| Some(&entry.id) == app.as_ref())?.windows.first().copied();
        if let Some(window) = named.or_else(own) {
            desktop.activate(window);
            return true;
        }
        let app = app.and_then(|id| self.installed.as_ref()?.get(&id).cloned());
        let is_there = app.is_some();
        app.into_iter().for_each(|app| self.launch(app, Start::Open, cx));
        is_there
    }

    /// How many are pinned, and how many are not.
    pub fn counts(&self) -> [usize; 2] {
        let entries = self.entries();
        let pinned = pinned(entries);
        [pinned, entries.len() - pinned]
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(installed) = &self.installed else { return };
        let entries = entries(installed, &self.dock.pinned, self.desktop.read(cx));
        if entries != self.entries {
            self.entries = entries;
            cx.notify();
        }
    }

    /// Does what a click on an app does on a display: goes to its window, one that is there before any other, or starts
    /// it. With `another` it opens one more window, if the app can. What it starts opens on the display of `from`.
    pub(crate) fn press(&self, id: &str, another: bool, on: DisplayId, from: Option<&WlSurface>, cx: &mut App) {
        let Some(entry) = self.entries.iter().find(|entry| entry.id == id) else { return };
        let app = self.installed.as_ref().and_then(|installed| installed.get(id));
        let another = another || self.dock.click == Click::NewWindow;
        let desktop = self.desktop.read(cx);
        let here = desktop.output(on, cx).map(|(output, _)| output);
        let output = |window: &u32| Some(desktop.workspaces.get(&desktop.windows.get(window)?.workspace)?.output);
        let window = entry.windows.iter().find(|window| output(window) == here).or(entry.windows.first());
        match (window, app) {
            (Some(_), Some(app)) if another && app.opens_windows() => {
                self.launch_from(app.clone(), Start::NewWindow, from, cx);
            }
            (Some(window), _) => desktop.activate(*window),
            (None, Some(app)) => self.launch_from(app.clone(), Start::Open, from, cx),
            (None, None) => {}
        }
    }

    /// What the menu of an app offers, in sections.
    pub fn offers(&self, id: &str, cx: &App) -> Vec<Vec<(SharedString, Offer)>> {
        let app = self.installed.as_ref().and_then(|installed| installed.get(id));
        let entry = self.entries.iter().find(|entry| entry.id == id);
        let other;
        let entry = match (entry, app) {
            (Some(entry), _) => entry,
            (None, Some(app)) if app.shown || app.game => {
                other = installed_entry(app, false);
                &other
            }
            _ => return Vec::new(),
        };
        offers(entry, app, self.desktop.read(cx))
    }

    /// Does what the menu of an app offers.
    pub fn take(&mut self, id: &str, offer: &Offer, cx: &mut Context<Self>) {
        self.take_from(id, offer, None, cx);
    }

    /// The same for the menu of a surface, on whose display opens what it starts.
    pub(crate) fn take_from(&mut self, id: &str, offer: &Offer, from: Option<&WlSurface>, cx: &mut Context<Self>) {
        match offer {
            Offer::Window(window) => self.desktop.read(cx).activate(*window),
            Offer::Start(what) => {
                let app = self.installed.as_ref().and_then(|installed| installed.get(id)).cloned();
                if let Some(app) = app {
                    self.launch_from(app, what.clone(), from, cx);
                }
            }
            Offer::Pin => self.pin(id, None, cx),
            Offer::Unpin => self.change_pins(PinChange::Take(id.to_owned()), cx),
            Offer::Quit => {
                let windows = self.entries.iter().find(|entry| entry.id == id).map(|entry| entry.windows.clone());
                let desktop = self.desktop.read(cx);
                windows.unwrap_or_default().into_iter().for_each(|window| desktop.close(window));
            }
        }
    }

    /// Pins an app before another one, or after all of them. One that is pinned moves there.
    pub fn pin(&mut self, id: &str, before: Option<&str>, cx: &mut Context<Self>) {
        self.change_pins(PinChange::Put { id: id.to_owned(), before: before.map(Into::into) }, cx);
    }

    /// Takes an app one place onwards or back among the pinned ones. One that only runs is after them.
    pub fn step(&mut self, id: &str, onwards: bool, cx: &mut Context<Self>) {
        let Some(at) = self.entries.iter().position(|entry| entry.id == id && entry.installed) else { return };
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

    /// Shows the pins with a change, and makes it in the user's file after those that are on their way there.
    fn change_pins(&mut self, change: PinChange, cx: &mut Context<Self>) {
        let unsaid = std::mem::take(&mut self.dock.pinned);
        self.dock.pinned = change.of(&unsaid);
        if self.dock.pinned == unsaid {
            return;
        }
        self.refresh(cx);
        let Some(file) = self.file.clone() else { return };
        self.changes += 1;
        self.saving = true;
        let (number, before) = (self.changes, std::mem::replace(&mut self.saves, Task::ready(())));
        self.saves = cx.spawn(async move |apps, cx| {
            before.await;
            let shown = file.display().to_string();
            let written = cx.background_spawn(async move { write_pin(&file, &change, &unsaid) }).await;
            // Some have a file that a program makes for them. The pins are then as they are until that file changes.
            if let Err(error) = &written {
                tracing::error!("the change of a pinned app is not saved in {shown}: {error}");
            }
            let last = apps.update(cx, |apps, cx| {
                if apps.changes == number {
                    apps.saving = false;
                    // The user may have changed others in the file.
                    if let Ok(pinned) = written {
                        apps.dock.pinned = pinned;
                        apps.refresh(cx);
                    }
                }
            });
            last.ok();
        });
    }

    /// One Settings window takes every request. Bring an old one forward as it cannot use a new token.
    pub(crate) fn setting(&self, key: &str, file: bool, cx: &mut App) {
        const ID: &str = "org.dwerg.Settings";
        let desktop = self.desktop.read(cx);
        let old = desktop.recent().find(|(_, window)| window.app_id == ID).map(|(number, _)| number).filter(|_| !file);
        let app = Installed {
            id: ID.into(),
            name: words::SETTINGS.into(),
            exec: vec!["dwerg-settings".into(), key.into()],
            ..Installed::default()
        };
        self.launch_then_raise(app, Start::Open, old, None, cx);
    }

    fn launch(&self, app: Installed, what: Start, cx: &mut App) {
        self.launch_from(app, what, None, cx);
    }

    fn launch_from(&self, app: Installed, what: Start, from: Option<&WlSurface>, cx: &mut App) {
        self.launch_then_raise(app, what, None, from, cx);
    }

    fn launch_then_raise(&self, app: Installed, what: Start, old: Option<u32>, from: Option<&WlSurface>, cx: &mut App) {
        self.desktop.read(cx).show(Overview::Closed);
        let id = app.id.clone();
        let desktop = self.desktop.clone();
        activation_token_from(&id, from, cx, move |token, cx| {
            let start = cx.background_spawn(async move {
                let started = apps::start(&app, &what, token.as_deref()).await;
                if let Err(error) = &started {
                    tracing::error!("{} did not start: {error}", app.id);
                }
                started.is_ok()
            });
            if let Some(window) = old {
                cx.spawn(async move |cx| {
                    if start.await {
                        cx.update(|cx| desktop.read(cx).activate(window));
                    }
                })
                .detach();
            } else {
                start.detach();
            }
        });
    }
}

fn games() -> Vec<Installed> {
    games::read(&Places::new(|name| std::env::var(name).ok()))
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

/// A text that an app gave. GPUI can not measure one that has several lines.
pub fn one_line(text: &str) -> SharedString {
    text.split_whitespace().collect::<Vec<_>>().join(" ").into()
}

/// How many are pinned, which come first.
fn pinned(entries: &[Entry]) -> usize {
    entries.iter().take_while(|entry| entry.pinned).count()
}

fn in_dash<'a>(entries: &'a [Entry], dock: &Dock) -> &'a [Entry] {
    if dock.running { entries } else { &entries[..pinned(entries)] }
}

fn installed_entry(app: &Installed, pinned: bool) -> Entry {
    Entry {
        id: app.id.clone().into(),
        name: one_line(&app.name),
        icon: app.icon.clone().into(),
        installed: true,
        pinned,
        windows: Vec::new(),
    }
}

fn entries(installed: &AllApps, pins: &[String], desktop: &Desktop) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    for id in pins {
        let app = installed.get(of_pin(id));
        if let Some(app) = app.filter(|app| entries.iter().all(|entry| entry.id != app.id)) {
            entries.push(installed_entry(app, true));
        }
    }
    let pinned = entries.len();
    for (number, window) in desktop.recent() {
        let app = installed.of_window(&window.app_id);
        let found = match app {
            Some(app) => installed_entry(app, false),
            None => unknown(number, &window.app_id, &window.title),
        };
        match entries.iter_mut().find(|entry| entry.id == found.id) {
            Some(entry) => entry.windows.push(number),
            None => entries.push(Entry { windows: vec![number], ..found }),
        }
    }
    // The compositor counts its windows up, so this is the order in which the apps came, whatever is used now.
    entries[pinned..].sort_by_key(|entry| entry.windows.iter().min().copied());
    entries
}

/// What a player calls its desktop file, and itself.
fn names(player: &Player) -> [&str; 2] {
    [player.desktop_entry().unwrap_or_default(), player.name()]
}

/// The window of a player that calls itself so, which is the one used last.
fn window_of<'a>(names: [&str; 2], desktop: &'a Desktop) -> Option<(u32, &'a Window)> {
    let names = names.map(str::to_lowercase);
    let is_named = |id: &str| {
        let id = id.to_lowercase();
        let end = id.rsplit('.').next().unwrap_or_default();
        !end.is_empty() && names.iter().any(|name| *name == id || *name == end)
    };
    desktop.recent().find(|(_, window)| is_named(&window.app_id))
}

/// The app of a player with these names, and with this one for the app that its process was started as.
fn player_app<'a>(
    installed: &'a AllApps,
    desktop: &Desktop,
    names: [&str; 2],
    started: Option<&str>,
) -> Option<&'a Installed> {
    let by_window = || installed.of_window(&window_of(names, desktop)?.1.app_id);
    installed.of_window(names[0]).or_else(by_window).or_else(|| installed.get(started?))
}

/// Stands for the app of a window that no desktop file fits.
fn unknown(number: u32, app_id: &str, title: &str) -> Entry {
    let (id, name) = match app_id {
        "" => (format!("window {number}"), title),
        _ => (app_id.to_owned(), app_id.rsplit('.').next().unwrap_or(app_id)),
    };
    let name = match one_line(name) {
        name if name.is_empty() => words::UNKNOWN_APP.into(),
        name => name,
    };
    Entry { id: id.into(), name, icon: "".into(), installed: false, pinned: false, windows: Vec::new() }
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
        let entries = entries(&installed(), &dock.pinned, &with_windows(windows));
        let shown = in_dash(&entries, &dock).iter();
        shown.map(|entry| (entry.name.to_string(), entry.pinned, entry.windows.clone())).collect()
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
    fn a_player_is_of_the_app_of_its_file_then_of_its_window_and_then_of_its_process() {
        let (all, windows) = (installed(), with_windows(&["org.example.Files"]));
        let of = |names, started| player_app(&all, &windows, names, started).map(|app| app.id.as_str());
        let (files, notes) = (Some("org.example.Files"), Some("org.example.Notes"));
        assert_eq!(of(["org.example.Notes", "Files"], files), notes);
        assert_eq!(of(["", "files"], notes), files);
        assert_eq!(of(["org.example.Gone", "A player"], notes), notes);
        assert_eq!(of(["", ""], None), None);
        assert_eq!(of(["", "Notes"], Some("org.example.Terminal")), None);
    }

    #[test]
    fn a_window_of_no_known_app_has_a_name_of_one_line() {
        let name = |app_id, title| unknown(5, app_id, title).name;
        assert_eq!(name("org.other.Paint", "A picture"), "Paint");
        assert_eq!([name("", "Two\nlines"), name("", "\n")], ["Two lines", words::UNKNOWN_APP]);
    }

    #[test]
    fn a_menu_has_the_windows_the_actions_and_what_fits_the_state() {
        let labels = |entry: &Entry, app: Option<&Installed>, desktop: &Desktop| -> Vec<Vec<String>> {
            let sections = offers(entry, app, desktop);
            sections.iter().map(|section| section.iter().map(|(label, _)| label.to_string()).collect()).collect()
        };
        let desktop = with_windows(&["org.example.Notes", "org.other.Paint", "org.example.Notes"]);
        let (pins, all) = (["org.example.Files".to_owned()], installed());
        let [files, notes, paint] = <[Entry; 3]>::try_from(entries(&all, &pins, &desktop)).unwrap();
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
