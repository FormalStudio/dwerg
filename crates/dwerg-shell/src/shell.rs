use std::{collections::HashMap, path::PathBuf, rc::Rc, time::Duration};

use dwerg_services::{
    asked::{Asks, Picker as Requested, Request},
    bus,
    machine::session,
};
use dwerg_settings::{BarDisplays, Settings};
use dwerg_ui::gpui::{App, AppContext, Context, DisplayId, Entity, Task};

use crate::{
    apps::Apps,
    calendar::{self, Calendar},
    choices::{self, Choices, Row},
    clipboard::Clipboard,
    dash::{self, Dash, Past, Typed},
    desktop_menu::DesktopMenu,
    dialogs::{
        end::{self, Ends},
        run::{self, Run},
    },
    displays::Ways,
    emoji::{self, Picker},
    hanging::Hanging,
    layouts::{Layouts, Saves},
    look::Look,
    model::{Action, Desktop, MenuOf, MenuOfDesktop, SaveLayout, Wanted},
    notifications::{self, Banner},
    now_playing,
    osd::{self, Key, Osd},
    panel::{self, Panel, Shown},
    previews::{self, Previews},
    question::{self, Ask},
    quick::{self, Quick},
    results::providers,
    search::{self, Leaves, Search},
    sharing::{self, Sharing},
    surroundings,
    switcher::{self, Switcher},
    upkeep,
    window_menu::{Said, WindowMenu},
};

type AfterPanels = Box<dyn FnOnce(&mut App)>;

struct First {
    panels: Vec<DisplayId>,
    then: Option<AfterPanels>,
    deadline: Task<()>,
}

/// What every display has beside its bar, which is there before all else. It comes and goes with the display as a whole.
struct OnDisplay {
    /// The labels of the windows in the overview.
    previews: Option<Entity<Previews>>,
    osd: Option<Entity<Osd>>,
    dash: Option<Entity<Dash>>,
}

/// The shell with all of its surfaces.
pub struct Shell {
    settings: Settings,
    shown: Shown,
    apps: Entity<Apps>,
    bars: HashMap<DisplayId, Entity<Panel>>,
    first: Option<First>,
    on_display: HashMap<DisplayId, OnDisplay>,
    /// The display that has the search entry and the banner.
    primary: Option<DisplayId>,
    search: Option<Entity<Search>>,
    banner: Option<Entity<Banner>>,
    calendar: Option<Entity<Calendar>>,
    quick: Option<Entity<Quick>>,
    layouts: Option<Entity<Row<Layouts>>>,
    displays: Option<Entity<Row<Ways>>>,
    window_menu: Entity<WindowMenu>,
    desktop_menu: Entity<DesktopMenu>,
    question: Option<Entity<Ask>>,
    ends: Option<Entity<Ends>>,
    sharing: Option<Entity<Sharing>>,
    switcher: Option<Entity<Switcher>>,
    emoji: Option<Entity<Picker>>,
    game_power: crate::game_panel::Power,
    clipboard: Option<Entity<Clipboard>>,
    run: Option<Entity<Run>>,
    _playing: Entity<now_playing::Views>,
    _hanging: Entity<Hanging>,
    access: crate::a11y::Access,
}

impl Shell {
    /// Opens the shell on the displays there are, and on those that come later. What the user changes in it goes to
    /// `file`.
    pub fn start(settings: Settings, file: Option<PathBuf>, shown: Shown, cx: &mut App) -> Entity<Self> {
        shown.machine.update(cx, |machine, cx| {
            machine.auto_connect.clone_from(&settings.bluetooth.auto_connect);
            machine.connect_paired(cx);
        });
        Look::set(&settings, cx);
        providers::set(&settings, cx);
        let desktop = shown.desktop.clone();
        shown.light.update(cx, |light, cx| light.connect(&desktop, cx));
        let saves = cx.new(|_| Saves::new(file.clone()));
        cx.subscribe(&desktop, move |_, layout: &SaveLayout, cx| saves.update(cx, |saves, cx| saves.save(layout, cx)))
            .detach();
        let apps = Apps::start(&settings.dock, file, desktop.clone(), cx);
        shown.notices.update(cx, |notices, cx| {
            notices.know(apps.clone(), cx);
            notices.set(&settings, cx);
        });
        let chimes = shown.chimes.clone();
        chimes.update(cx, |chimes, _| chimes.set(&settings));
        cx.subscribe(&shown.notices, move |_, notifications::Rings(chime), cx| {
            chimes.update(cx, |chimes, cx| chimes.play(chime.clone(), cx));
        })
        .detach();
        let hanging = cx.new(|cx| Hanging::new(desktop.clone(), apps.clone(), cx));
        let (playing, sound) = (shown.playing.clone(), shown.sound.clone());
        playing.update(cx, |playing, cx| playing.set(&settings.now_playing, cx));
        shown.tray.update(cx, |tray, cx| {
            tray.set(&settings.bar, cx);
            tray.follow_x11(&desktop, cx);
        });
        shown.drives.update(cx, |drives, cx| drives.set(&settings.bar, cx));
        let playing = cx.new(|cx| now_playing::Views::new(playing, desktop.clone(), apps.clone(), sound, cx));
        let access = crate::a11y::Access::start(&desktop, &settings, cx);
        let shell = cx.new(|cx| Self {
            access,
            settings,
            shown,
            apps,
            bars: HashMap::new(),
            first: Some(First {
                panels: Vec::new(),
                then: None,
                // A panel can be hidden or lose its display before it draws. Polkit still needs its agent.
                deadline: cx.spawn(async move |shell, cx| {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    shell.update(cx, Self::finish_start).ok();
                }),
            }),
            on_display: HashMap::new(),
            primary: None,
            search: None,
            banner: None,
            calendar: None,
            quick: None,
            layouts: None,
            displays: None,
            window_menu: cx.new(WindowMenu::new),
            desktop_menu: cx.new(DesktopMenu::new),
            question: None,
            ends: None,
            sharing: None,
            switcher: None,
            emoji: None,
            game_power: crate::game_panel::Power::default(),
            clipboard: None,
            run: None,
            _playing: playing,
            _hanging: hanging,
        });
        shell.update(cx, |shell, cx| shell.cover(cx));
        let covered = shell.clone();
        cx.observe_displays(move |_, cx| covered.update(cx, |shell, cx| shell.cover(cx))).detach();
        let primary = shell.clone();
        cx.observe(&desktop, move |_, cx| primary.update(cx, |shell, cx| shell.cover_primary(cx))).detach();
        let wanted = shell.clone();
        cx.observe(&desktop, move |desktop, cx| {
            wanted.update(cx, |shell, cx| shell.game_power.follow(desktop.read(cx), &shell.settings, cx));
        })
        .detach();
        let wanted = shell.clone();
        cx.subscribe(&desktop, move |_, Wanted(name), cx| wanted.update(cx, |shell, cx| shell.make(name, cx))).detach();
        let asked = shell.clone();
        cx.subscribe(&desktop, move |_, Action(name, output), cx| {
            asked.update(cx, |shell, cx| shell.act(name, *output, cx))
        })
        .detach();
        let asked = shell.clone();
        cx.subscribe(&desktop, move |_, of: &MenuOf, cx| asked.update(cx, |shell, cx| shell.open_window_menu(*of, cx)))
            .detach();
        let asked = shell.clone();
        cx.subscribe(&desktop, move |_, of: &MenuOfDesktop, cx| {
            asked.update(cx, |shell, cx| shell.open_desktop_menu(*of, cx));
        })
        .detach();
        let listening = shell.clone();
        cx.subscribe(&desktop, move |desktop, event: &crate::a11y::Event, cx| {
            use crate::a11y::Event;
            listening.update(cx, |shell, cx| match *event {
                Event::Layout => shell.access.refresh(&desktop, &shell.settings, cx),
                Event::Field(state, output, purpose) => {
                    shell.access.field(&desktop, &shell.settings, state, output, purpose, cx);
                }
                Event::Sound => shell.shown.chimes.update(cx, |chimes, cx| {
                    chimes.play(dwerg_services::chimes::Chime::Named("bell".into()), cx);
                }),
                Event::Zoom(output, level) => {
                    let display = desktop.read(cx).outputs.get(&output).and_then(|o| desktop.read(cx).display(o, cx));
                    if let Some(osd) = display.and_then(|id| shell.osd(id)) {
                        osd.update(cx, |osd, cx| osd.zoom(level, cx));
                    }
                }
            });
        })
        .detach();
        let alerts = shell.clone();
        cx.subscribe(&shell.read(cx).shown.notices.clone(), move |_, _: &notifications::Rings, cx| {
            let shell = alerts.read(cx);
            if shell.settings.accessibility.visual_alerts {
                shell.shown.desktop.read(cx).visual_alert();
            }
        })
        .detach();
        Self::hear_apps(&shell, cx);
        shell
    }

    /// The shell's catalogue for identifying callers of the agents.
    pub fn apps(&self) -> Entity<Apps> {
        self.apps.clone()
    }

    /// Starts the authentication agent as soon as the panels have sent their first pictures.
    pub fn after_panels(&mut self, cx: &mut App, then: impl FnOnce(&mut App) + 'static) {
        if let Some(first) = &mut self.first {
            first.then = Some(Box::new(then));
        } else {
            then(cx);
        }
    }

    fn finish_start(&mut self, cx: &mut Context<Self>) {
        let Some(first) = self.first.take() else { return };
        drop(first.deadline);
        if let Some(then) = first.then {
            then(cx);
        }
        // Let the agent start registering before GPUI builds the closed windows.
        cx.spawn(async |shell, cx| {
            shell
                .update(cx, |shell, cx| {
                    shell.cover(cx);
                    shell.cover_primary(cx);
                })
                .ok();
        })
        .detach();
    }

    /// Does what apps ask for on the bus.
    fn hear_apps(shell: &Entity<Self>, cx: &mut App) {
        let shell = shell.downgrade();
        cx.spawn(async move |cx| {
            let heard = async {
                let mut asks = Asks::start().await?;
                while let Some(request) = asks.next().await? {
                    let (picker, token) = match request {
                        Request::Open(picker, token) => (picker, token),
                        Request::AskLogOut(answer) => {
                            let shown = shell
                                .update(cx, |shell, cx| {
                                    shell.ends.as_ref().is_some_and(|ends| ends.update(cx, Ends::ask_from_app))
                                })
                                .unwrap_or(false);
                            let result = shown.then_some(()).ok_or_else(|| "Log Out is unavailable".to_owned());
                            answer.give(result).await;
                            continue;
                        }
                        Request::SwitchUser(answer) => {
                            let switches = async {
                                let done = async { session::switch_user(&bus::system().await?).await }.await;
                                if let Err(error) = &done {
                                    tracing::warn!("nobody else can be let in: {error}");
                                }
                                answer.give(done.map_err(|error| error.to_string())).await;
                            };
                            cx.background_spawn(switches).detach();
                            continue;
                        }
                    };
                    let open = |shell: &mut Self, cx: &mut Context<Self>| match picker {
                        Requested::Emoji => {
                            if let Some(emoji) = &shell.emoji {
                                emoji.update(cx, |emoji, cx| emoji.open_for_app(token, cx));
                            }
                        }
                        Requested::Clipboard => {
                            if let Some(history) = &shell.clipboard {
                                history.update(cx, |history, cx| history.open_for_app(token, cx));
                            }
                        }
                    };
                    if shell.update(cx, open).is_err() {
                        break;
                    }
                }
                anyhow::Ok(())
            };
            if let Err(error) = heard.await {
                tracing::warn!("no app can open a picker: {error}");
            }
        })
        .detach();
    }

    fn open_desktop_menu(&self, MenuOfDesktop(of): MenuOfDesktop, cx: &mut App) {
        let Some(near) = self.bars.values().find_map(|bar| bar.read(cx).surface().cloned()) else { return };
        let desktop = &self.shown.desktop;
        if let Err(error) = self.desktop_menu.update(cx, |menu, cx| menu.open(of, desktop, &near, cx)) {
            tracing::error!("no desktop menu: {error:#}");
        }
    }

    fn open_window_menu(&self, MenuOf(of): MenuOf, cx: &mut App) {
        let Some(near) = self.bars.values().find_map(|bar| bar.read(cx).surface().cloned()) else { return };
        let desktop = &self.shown.desktop;
        let file = self.apps.read(cx).file().map(ToOwned::to_owned);
        let said = Said { windows: Rc::new(self.settings.windows.clone()), file };
        if let Err(error) = self.window_menu.update(cx, |menu, cx| menu.open(of, desktop, said, &near, cx)) {
            tracing::error!("no window menu: {error:#}");
        }
    }

    /// Puts other settings in place of the ones in use. What stays the same draws nothing, since this comes in the middle
    /// of a motion too: an app that is let go in the dash is written into the file.
    pub fn set_settings(&mut self, settings: Settings, cx: &mut Context<Self>) {
        let before = std::mem::replace(&mut self.settings, settings);
        let settings = &self.settings;
        if before.bluetooth != settings.bluetooth {
            self.shown
                .machine
                .update(cx, |machine, _| machine.auto_connect.clone_from(&settings.bluetooth.auto_connect));
        }
        self.game_power.follow(self.shown.desktop.read(cx), settings, cx);
        let is_other = Look::set(settings, cx);
        self.access.set(&self.shown.desktop, &before, settings, cx);
        if before.tiling.plugin != settings.tiling.plugin && self.shown.desktop.read(cx).is_followed() {
            self.shown.status.update(cx, |status, cx| {
                status.watch_plugins(&settings.tiling.plugin, &self.shown.desktop, cx);
            });
        }
        if before.clock != settings.clock {
            self.shown.clock.update(cx, |clock, cx| clock.set(&settings.clock, cx));
            self.calendar.iter().for_each(|calendar| {
                calendar.update(cx, |calendar, cx| calendar.configure(&settings.clock, cx));
            });
            panel::plugins::set(&settings.clock, cx);
        }
        if let Some(quick) = &self.quick {
            quick.update(cx, |quick, cx| {
                quick.moments.auto = settings.headphones.auto_connect;
                quick.set(&settings.quick_settings.tiles, settings.sound.maximum, cx);
            });
        }
        surroundings::set(settings, cx);
        upkeep::set(settings, cx);
        providers::set(settings, cx);
        self.shown.chimes.update(cx, |chimes, _| chimes.set(settings));
        self.shown.notices.update(cx, |notices, cx| notices.set(settings, cx));
        self.shown.playing.update(cx, |playing, cx| playing.set(&settings.now_playing, cx));
        self.apps.update(cx, |apps, cx| apps.set_dock(&settings.dock, cx));
        self.shown.tray.update(cx, |tray, cx| tray.set(&settings.bar, cx));
        self.shown.drives.update(cx, |drives, cx| drives.set(&settings.bar, cx));
        if is_other || before.bar != settings.bar || before.workspaces.names != settings.workspaces.names {
            self.bars.values().for_each(|bar| bar.update(cx, |bar, cx| bar.set(settings, cx)));
        }
        if is_other || before.dock.icon_size != settings.dock.icon_size {
            for dash in self.on_display.values().filter_map(|on| on.dash.as_ref()) {
                dash.update(cx, |dash, cx| dash.set_largest(settings.dock.icon_size, cx));
            }
        }
        if is_other {
            for OnDisplay { previews, osd, .. } in self.on_display.values() {
                previews.iter().for_each(|previews| previews.update(cx, Previews::measure));
                osd.iter().for_each(|osd| osd.update(cx, Osd::measure));
            }
            if let Some(search) = &self.search {
                search.update(cx, |search, cx| search.measure(cx));
            }
            if let Some(banner) = &self.banner {
                banner.update(cx, Banner::measure);
            }
            if let Some(switcher) = &self.switcher {
                switcher.update(cx, |switcher, cx| switcher.measure(cx));
            }
            if let Some(emoji) = &self.emoji {
                emoji.update(cx, |emoji, cx| emoji.measure(cx));
            }
            if let Some(history) = &self.clipboard {
                history.update(cx, |history, cx| history.measure(cx));
            }
            if let Some(run) = &self.run {
                run.update(cx, |run, cx| run.measure(cx));
            }
            if let Some(layouts) = &self.layouts {
                layouts.update(cx, |layouts, cx| layouts.measure(cx));
            }
            if let Some(displays) = &self.displays {
                displays.update(cx, |displays, cx| displays.measure(cx));
            }
        }
    }

    /// Does what a key that opens no surface is for.
    fn act(&self, action: &str, output: Option<u32>, cx: &mut App) {
        match action {
            "screenshot" | "screenshot-screen" | "screenshot-window" | "record" => {
                use crate::capture::Mode;
                let mode = Mode::named(action);
                if let Some(quick) = &self.quick {
                    quick.update(cx, |quick, cx| quick.screenshot(mode, cx));
                }
            }
            name if name.starts_with("media-") => {
                self.shown.playing.update(cx, |playing, cx| playing.media_key(name, cx));
            }
            "live" => {
                let primary = self.shown.desktop.read(cx).primary(cx).and_then(|id| self.bars.get(&id));
                if let Some(bar) = primary.or_else(|| self.bars.values().next()) {
                    bar.update(cx, |bar, cx| bar.show_live(cx));
                }
            }
            "screen-reader" => crate::a11y::toggle_reader(self.apps.read(cx).file(), cx),
            "source-next" => crate::a11y::cycle(&self.shown.desktop, 1, cx),
            "source-previous" => crate::a11y::cycle(&self.shown.desktop, -1, cx),
            "focus-bar" => self.focus_bar(cx),
            "focus-dash" => self.focus_dash(cx),
            "focus-notification" => {
                if !self.banner.as_ref().is_some_and(|banner| banner.update(cx, Banner::take_keyboard))
                    && let Some(quick) = &self.quick
                {
                    quick.update(cx, Quick::focus_moment);
                }
            }
            _ => {
                if let Some(key) = Key::of(action) {
                    self.press(key, output, cx);
                }
            }
        }
    }

    /// Does what a key for the sound or the brightness is for, and shows it.
    fn press(&self, key: Key, output: Option<u32>, cx: &mut App) {
        if let Key::Light { up, here } = key {
            let desktop = self.shown.desktop.read(cx);
            let targets = desktop
                .outputs
                .iter()
                .filter_map(|(&id, monitor)| {
                    let display = desktop.display(monitor, cx)?;
                    if here && !output.map_or_else(|| desktop.in_use(cx) == Some(display), |at| at == id) {
                        return None;
                    }
                    Some((display, monitor.built_in, monitor.name.clone()))
                })
                .collect::<Vec<_>>();
            for (display, builtin, name) in targets {
                let osd = self.osd(display);
                if builtin {
                    if let Some(level) = self.shown.light.update(cx, |light, cx| light.step(up, cx))
                        && let Some(osd) = osd
                    {
                        osd.update(cx, |osd, cx| osd.brightness(level, cx));
                    }
                } else if let Some(osd) = osd {
                    let root = self.shown.light.read(cx).simulated_root();
                    osd.update(cx, |osd, cx| osd.external(name, root, up, cx));
                }
            }
            return;
        }
        let Some(picture) = key.press(&self.shown, &self.settings.sound, cx) else { return };
        let picture = if self.shown.desktop.read(cx).locked { picture.for_anybody() } else { picture };
        for osd in self.on_display.values().filter_map(|on| on.osd.as_ref()) {
            osd.update(cx, |osd, cx| osd.show(picture.clone(), cx));
        }
    }

    fn osd(&self, display: DisplayId) -> Option<&Entity<Osd>> {
        self.on_display.get(&display)?.osd.as_ref()
    }

    /// Makes what the compositor is to open and does not find.
    fn make(&mut self, name: &str, cx: &mut App) {
        let desktop = &self.shown.desktop;
        match name {
            Layouts::NAME => make_row(&mut self.layouts, desktop, cx),
            Ways::NAME => make_row(&mut self.displays, desktop, cx),
            "game" => {
                let file = self.apps.read(cx).file().map(ToOwned::to_owned);
                if let Err(error) =
                    crate::game_panel::open(desktop.clone(), self.shown.notices.clone(), &self.settings, file, cx)
                {
                    tracing::error!("game panel: {error:#}");
                }
            }
            Run::NAME if self.run.is_none() => match run::open(self.apps.clone(), cx) {
                Ok(run) => self.run = Some(run),
                Err(error) => tracing::error!("no popup for commands: {error:#}"),
            },
            _ => {
                if let (Some(end), Some(ends)) = (end::named(name), &self.ends) {
                    ends.update(cx, |ends, cx| ends.ask(end, cx));
                }
            }
        }
    }

    /// Gives the keyboard to the bar of the primary display.
    pub fn focus_bar(&self, cx: &mut App) {
        let primary = self.shown.desktop.read(cx).primary(cx).and_then(|display| self.bars.get(&display));
        if let Some(bar) = primary.or_else(|| self.bars.values().next()) {
            bar.update(cx, Panel::take_keyboard);
        }
    }

    /// Gives the keyboard to the dash of the primary display, which is beside the search entry.
    pub fn focus_dash(&self, cx: &mut App) {
        let primary = self.shown.desktop.read(cx).primary(cx).and_then(|display| self.on_display.get(&display));
        if let Some(dash) = primary.or_else(|| self.on_display.values().next()).and_then(|on| on.dash.as_ref()) {
            dash.update(cx, |dash, cx| dash.take_keyboard(false, cx));
        }
    }

    /// Tab goes from the dash of one display to that of the next, that of the primary display first and round again. Back
    /// from the first one is the search entry.
    fn pass_keyboard(&self, from: &Entity<Dash>, back: bool, cx: &mut App) {
        let desktop = self.shown.desktop.read(cx);
        let mut row: Vec<_> = (self.on_display.iter())
            .filter_map(|(display, on)| {
                let (output, _) = desktop.output(*display, cx)?;
                Some(((self.primary != Some(*display), output), on.dash.clone()?))
            })
            .collect();
        row.sort_by_key(|(at, _)| *at);
        let Some(at) = row.iter().position(|(_, dash)| dash == from) else { return };
        let to = if back { at.checked_sub(1) } else { Some((at + 1) % row.len()) };
        // The next one asks before this one lets go, or the search entry had the keyboard in between.
        if let Some(to) = to {
            row[to].1.update(cx, |dash, cx| dash.take_keyboard(back, cx));
        }
        if to != Some(at) {
            from.update(cx, Dash::let_go_of_keyboard);
        }
    }

    /// Has what there is one of on the primary display: the search entry and the banner.
    fn cover_primary(&mut self, cx: &mut Context<Self>) {
        if self.first.is_some() {
            return;
        }
        let Some(primary) = self.shown.desktop.read(cx).primary(cx) else { return };
        if self.primary.replace(primary) == Some(primary) {
            return;
        }
        if let Some(search) = self.search.take() {
            search.update(cx, |search, cx| search.remove(cx));
        }
        if let Some(banner) = self.banner.take() {
            banner.update(cx, |banner, cx| banner.remove(cx));
        }
        match notifications::open(primary, self.shown.notices.clone(), self.shown.clock.clone(), cx) {
            Ok(banner) => self.banner = Some(banner),
            Err(error) => tracing::error!("no banner for notifications: {error:#}"),
        }
        match search::open(primary, self.shown.desktop.clone(), self.apps.clone(), self.shown.machine.clone(), cx) {
            Ok(search) => {
                cx.subscribe(&search, |shell, _, Leaves, cx| shell.focus_dash(cx)).detach();
                self.search = Some(search);
            }
            Err(error) => tracing::error!("no search entry: {error:#}"),
        }
    }

    /// Gives every display its bar and what else each has.
    fn cover(&mut self, cx: &mut Context<Self>) {
        let displays: Vec<_> = cx.displays().iter().map(|display| display.id()).collect();
        self.bars.retain(|display, _| displays.contains(display));
        self.on_display.retain(|display, _| displays.contains(display));
        // The next display can get the number of the one that is gone.
        self.primary.take_if(|primary| !displays.contains(primary));
        self.shown.notices.update(cx, |notices, _| notices.seats.keep(&displays));
        self.shown.status.update(cx, |status, _| status.seats.keep(&displays));
        for &display in &displays {
            if self.bars.contains_key(&display) {
                continue;
            }
            match self.open_bar(display, cx) {
                Ok(bar) => drop(self.bars.insert(display, bar)),
                Err(error) => {
                    tracing::error!("no panel: {error:#}");
                    cx.quit();
                }
            }
        }
        if let Some(first) = &mut self.first {
            first.panels.retain(|id| displays.contains(id));
            if first.panels.is_empty() {
                self.finish_start(cx);
            }
            return;
        }
        for display in displays {
            if !self.on_display.contains_key(&display) {
                let on = self.open_on(display, cx);
                self.on_display.insert(display, on);
            }
        }
        if self.question.is_none() {
            match question::open(self.shown.desktop.clone(), self.apps.clone(), cx) {
                Ok(question) => self.question = Some(question),
                Err(error) => tracing::error!("no dialog for questions: {error:#}"),
            }
        }
        if self.ends.is_none() {
            let Shown { desktop, machine, .. } = self.shown.clone();
            match end::open(desktop, machine, self.apps.clone(), cx) {
                Ok(ends) => self.ends = Some(ends),
                Err(error) => tracing::error!("no dialog for the end of the session: {error:#}"),
            }
        }
        if self.sharing.is_none() {
            match sharing::open(self.shown.desktop.clone(), self.apps.clone(), cx) {
                Ok(sharing) => self.sharing = Some(sharing),
                Err(error) => tracing::error!("no dialog for what to share: {error:#}"),
            }
        }
        if self.calendar.is_none() {
            let Shown { notices, clock, desktop, .. } = self.shown.clone();
            match calendar::open(notices, clock, desktop, &self.settings.clock, cx) {
                Ok(calendar) => self.calendar = Some(calendar),
                Err(error) => tracing::error!("no calendar: {error:#}"),
            }
        }
        if self.quick.is_none() {
            let (shown, apps, settings) = (self.shown.clone(), self.apps.clone(), &self.settings);
            let file = apps.read(cx).file().map(ToOwned::to_owned);
            let tiles = &settings.quick_settings.tiles;
            match quick::open(shown, apps, file, tiles, settings.sound.maximum, settings.headphones.auto_connect, cx) {
                Ok(quick) => self.quick = Some(quick),
                Err(error) => tracing::error!("no quick settings: {error:#}"),
            }
        }
        if self.switcher.is_none() {
            match switcher::open(self.shown.desktop.clone(), self.apps.clone(), cx) {
                Ok(switcher) => self.switcher = Some(switcher),
                Err(error) => tracing::error!("no switcher: {error:#}"),
            }
        }
        if self.clipboard.is_none() {
            match Clipboard::open(self.shown.desktop.clone(), cx) {
                Ok(history) => self.clipboard = Some(history),
                Err(error) => tracing::error!("no clipboard history: {error:#}"),
            }
        }
        if self.emoji.is_none() {
            let kept = dwerg_settings::kept_file(|name| std::env::var_os(name));
            match emoji::open(self.shown.desktop.clone(), kept.map(|kept| kept.with_file_name("emoji")), cx) {
                Ok(emoji) => self.emoji = Some(emoji),
                Err(error) => tracing::error!("no emoji picker: {error:#}"),
            }
        }
    }

    fn open_on(&self, display: DisplayId, cx: &mut Context<Self>) -> OnDisplay {
        let (desktop, apps) = (&self.shown.desktop, &self.apps);
        let previews = previews::open(display, desktop.clone(), apps.clone(), cx);
        let osd = osd::open(display, cx);
        let dash = dash::open(display, desktop.clone(), apps.clone(), self.settings.dock.icon_size, cx);
        if let Ok(dash) = &dash {
            let typed = |shell: &mut Self, _, Typed(text): &Typed, cx: &mut Context<Self>| {
                let field = shell.search.as_ref().map(|search| search.read(cx).field().clone());
                field.iter().for_each(|field| field.update(cx, |field, cx| field.write(text, cx)));
            };
            cx.subscribe(dash, typed).detach();
            cx.subscribe(dash, |shell, dash, Past { back }, cx| shell.pass_keyboard(&dash, *back, cx)).detach();
        }
        OnDisplay {
            previews: made(previews, "labels for windows"),
            osd: made(osd, "display of the volume"),
            dash: made(dash, "dash"),
        }
    }

    fn panel_drawn(&mut self, display: DisplayId, cx: &mut Context<Self>) {
        let Some(first) = &mut self.first else { return };
        first.panels.retain(|id| *id != display);
        let primary = self.shown.desktop.read(cx).primary(cx);
        let only = self.settings.bar.displays == BarDisplays::Primary;
        if first.panels.is_empty() || only && primary == Some(display) {
            self.finish_start(cx);
        }
    }

    fn open_bar(&mut self, display: DisplayId, cx: &mut Context<Self>) -> anyhow::Result<Entity<Panel>> {
        let bar = panel::open(display, self.shown.clone(), &self.settings, cx)?;
        cx.subscribe(&bar, |shell, _, _: &panel::EditWorkspaceNames, cx| {
            shell.apps.update(cx, |apps, cx| apps.setting("workspace-names", false, cx));
        })
        .detach();
        // The first window opens the connection the model comes by.
        if !self.shown.desktop.read(cx).is_followed() {
            Desktop::follow(&self.shown.desktop, cx)?;
            panel::plugins::set(&self.settings.clock, cx);
            self.shown.status.update(cx, |status, cx| {
                status.connect_plugins(&self.settings.tiling.plugin, &self.shown.desktop, cx);
            });
        }
        if let Some(first) = &mut self.first
            && let Some(window) = bar.read(cx).surface().map(|s| s.window())
        {
            first.panels.push(display);
            let shell = cx.weak_entity();
            let drawn = move |cx: &mut App| {
                cx.spawn(async move |cx| {
                    shell.update(cx, |shell, cx| shell.panel_drawn(display, cx)).ok();
                })
                .detach();
            };
            // GPUI calls this just before it commits. The task runs just after.
            window.update(cx, |_, window, _| window.on_next_frame(move |_, cx| drawn(cx)))?;
        }
        Ok(bar)
    }
}

fn made<T>(part: anyhow::Result<T>, what: &str) -> Option<T> {
    part.inspect_err(|error| tracing::error!("no {what}: {error:#}")).ok()
}

fn make_row<C: Choices>(row: &mut Option<Entity<Row<C>>>, desktop: &Entity<Desktop>, cx: &mut App) {
    if row.is_none() {
        match choices::open(desktop.clone(), cx) {
            Ok(made) => *row = Some(made),
            Err(error) => tracing::error!(name = C::NAME, "no row of choices: {error:#}"),
        }
    }
}
