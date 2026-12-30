//! Notifications: what is kept of them, which one has a banner, and what becomes of a press.
//!
//! [`Notifications`] is the one place that knows all of it. The banner, the list beside the calendar and the clock of the
//! bar each show a part of it.

mod banner;
pub(crate) mod card;
mod queue;
mod store;

use std::{
    collections::VecDeque,
    path::PathBuf,
    rc::{Rc, Weak},
    sync::Arc,
    time::Duration,
};

use dwerg_services::{
    chimes::Chime,
    notices::{Act, End, Event, Id, Notice, Notices, Picture, Urgency},
};
use dwerg_settings::{AppNotices, Settings};
use dwerg_ui::gpui::{
    App, AppContext, Bounds, Context, DisplayId, Entity, EventEmitter, FutureExt, Pixels, RenderImage, SharedString,
    Task,
};
use image::{Frame, RgbaImage};

pub(crate) use self::{
    banner::{Banner, open},
    store::{Group, Kept},
};
use self::{
    queue::{Around, Queue, Verdict},
    store::Store,
};
use crate::{
    apps::{Apps, one_line},
    model::{CopyFailed, Desktop},
    panel::Seats,
    surface::{Surface, activation_token},
    words,
};

/// The popup that has the list.
pub(crate) const LIST: &str = "calendar";
/// How many pixels a picture has at each side: twice what it is shown at.
const SIDE: u32 = 96;
/// How long a notice waits for its picture.
const READS: Duration = Duration::from_millis(300);
/// The name of what is told after a game or a lock.
const MISSED: Id = Id::Own("missed");
const SCREENSHOT: Id = Id::Own("screenshot");

/// How long things take, which a test whose own time stands still has otherwise.
#[derive(Clone, Copy, Debug)]
pub struct Times {
    /// How long a banner stays, in place of what the settings say.
    pub stays: Option<Duration>,
    /// How long a game is not in front until it counts as over.
    pub away: Duration,
}

impl Default for Times {
    fn default() -> Self {
        Self { stays: None, away: Duration::from_secs(10) }
    }
}

/// The user plays.
struct Plays {
    window: u32,
    /// While the game is not in front, until it counts as over.
    away: Option<Task<()>>,
}

/// All that is known of the notices.
pub struct Notifications {
    pub(crate) live: Entity<crate::live::Activities>,
    desktop: Entity<Desktop>,
    apps: Option<Entity<Apps>>,
    settings: Wanted,
    times: Times,
    server: Option<Arc<Notices>>,
    /// What was heard and not looked at yet, since a picture before it is being read.
    heard: VecDeque<Event>,
    reads: bool,
    store: Store,
    queue: Queue,
    /// The one that had the banner when that was last looked at for its sound.
    rang: Weak<Notice>,
    /// Whether the banner's surface is in use, which it is until it has closed.
    is_busy: bool,
    is_listed: bool,
    /// The clocks that the list opens from.
    pub(crate) seats: Seats,
    plays: Option<Plays>,
    /// The session is locked.
    is_locked: bool,
    /// Those that came while the user played or was away.
    held: Vec<u64>,
    /// Those that GPUI keeps for the graphics card.
    pictures: Vec<Arc<RenderImage>>,
    last: u64,
}

/// What the user wants of them.
#[derive(Default, PartialEq)]
struct Wanted {
    all: dwerg_settings::Notifications,
    /// For each app by its id.
    apps: Vec<(String, AppNotices)>,
}

/// What a notice shows of its app.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Sender {
    pub name: SharedString,
    /// The name of an icon in the theme or its path.
    pub icon: SharedString,
    /// Whether that is what an installed app has, and not what somebody has sent.
    pub is_installed: bool,
}

/// The clock of a display has another place.
pub(crate) struct Moved;

pub(crate) struct EditScreenshot(pub PathBuf);
impl EventEmitter<EditScreenshot> for Notifications {}

impl EventEmitter<Moved> for Notifications {}

/// One with a sound has got its banner, or has another one while it has it.
pub(crate) struct Rings(pub Chime);

impl EventEmitter<Rings> for Notifications {}

impl Notifications {
    /// Without any.
    pub fn new(desktop: Entity<Desktop>, times: Times, cx: &mut Context<Self>) -> Self {
        cx.observe(&desktop, |this, _, cx| this.look_at_desktop(cx)).detach();
        cx.subscribe(&desktop, |this, _, _: &CopyFailed, cx| this.copy_failed(cx)).detach();
        let live = cx.new(|cx| crate::live::Activities::new(desktop.clone(), cx));
        cx.observe(&live, |this, _, cx| {
            if this.is_listed {
                this.list_live(cx);
            }
        })
        .detach();
        Self {
            live,
            desktop,
            apps: None,
            settings: Wanted::default(),
            times,
            server: None,
            heard: VecDeque::new(),
            reads: false,
            store: Store::default(),
            queue: Queue::default(),
            rang: Weak::new(),
            is_busy: false,
            is_listed: false,
            seats: Seats::default(),
            plays: None,
            is_locked: false,
            held: Vec::new(),
            pictures: Vec::new(),
            last: 0,
        }
    }

    /// Takes the names on the bus, which is the user's or the one of this address.
    pub fn serve(this: &Entity<Self>, bus: Option<String>, cx: &mut App) {
        let this = this.downgrade();
        cx.spawn(async move |cx| {
            let hear = {
                let (this, cx) = (this.clone(), cx.clone());
                move |event| {
                    this.update(&mut cx.clone(), |this, cx| this.hear(event, cx)).ok();
                }
            };
            let live = {
                let (this, cx) = (this.clone(), cx.clone());
                move |change, notice| {
                    this.update(&mut cx.clone(), |this, cx| {
                        let messages = this.live.update(cx, |live, cx| live.hear(change, notice, cx));
                        for event in messages {
                            this.hear(event, cx);
                        }
                    })
                    .ok();
                }
            };
            let there = |server: Arc<Notices>| {
                this.update(cx, |this, cx| {
                    this.live.update(cx, |live, cx| {
                        live.server = Some(server.clone());
                        live.refresh(cx);
                    });
                    this.server = Some(server);
                })
                .ok();
            };
            let served = Notices::serve_live(bus.as_deref(), hear, live, there);
            if let Err(error) = served.await {
                tracing::error!("no notifications: {error}");
            }
        })
        .detach();
    }

    /// Knows the installed apps from now on.
    pub(crate) fn know(&mut self, apps: Entity<Apps>, cx: &mut Context<Self>) {
        // Names and icons are the apps'.
        cx.observe(&apps, |_, _, cx| cx.notify()).detach();
        self.live.update(cx, |live, _| live.apps = Some(apps.clone()));
        self.apps = Some(apps);
    }

    /// Has other settings.
    pub(crate) fn set(&mut self, settings: &Settings, cx: &mut Context<Self>) {
        self.live.update(cx, |live, cx| live.configure(settings, cx));
        let rule = |(id, app): (&String, &dwerg_settings::App)| Some((id.clone(), app.notifications?));
        let wanted =
            Wanted { all: settings.notifications.clone(), apps: settings.apps.iter().filter_map(rule).collect() };
        if self.settings != wanted {
            self.settings = wanted;
            self.go_on(cx);
        }
    }

    fn wanted(&self) -> &dwerg_settings::Notifications {
        &self.settings.all
    }

    /// What the user wants of the app that is shown as its sender, by whatever name it says so.
    fn rule(&self, notice: &Notice, cx: &App) -> AppNotices {
        let app = self.app_of(notice, cx).map(|(_, app)| app.id);
        let of = |wanted: &str| self.settings.apps.iter().find(|(id, _)| id == wanted).map(|(_, rule)| *rule);
        app.as_deref().and_then(of).or_else(|| of(notice.app.as_deref()?)).unwrap_or(AppNotices::Banner)
    }

    fn around(&self, cx: &App) -> Around {
        let desktop = self.desktop.read(cx);
        Around {
            quiet: self.settings.all.do_not_disturb,
            plays: self.plays.is_some(),
            covered: desktop.primary(cx).is_some_and(|primary| desktop.is_covered(primary, cx)),
            listed: self.is_listed,
            locked: self.is_locked,
        }
    }

    pub(crate) fn switch_failed(&mut self, cx: &mut Context<Self>) {
        let notice = Notice {
            id: Id::Own("switch-user"),
            title: "Couldn’t switch users".into(),
            body: "Try again from the power menu.".into(),
            is_passing: false,
            ..screenshot_notice(None)
        };
        self.take_in(notice, None, cx);
    }

    fn copy_failed(&mut self, cx: &mut Context<Self>) {
        let notice = Notice {
            id: Id::Own("copy"),
            title: "Couldn’t copy".into(),
            body: "Try again.".into(),
            is_passing: false,
            ..screenshot_notice(None)
        };
        self.take_in(notice, None, cx);
    }

    pub(crate) fn recording(&mut self, path: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.desktop.read(cx).locked {
            return;
        }
        let mut notice = screenshot_notice(None);
        notice.id = Id::Own("recording");
        notice.title = if path.is_some() { "Recording Saved" } else { "Recording Unavailable" }.into();
        notice.body = path
            .map_or_else(|| "Check FFmpeg and the selected audio devices.".to_owned(), |p| p.display().to_string())
            .into();
        self.take_in(notice, None, cx);
    }

    /// Only the latest shot has a preview. Its path lives as long as that banner.
    pub(crate) fn screenshot(&mut self, saved: Option<(PathBuf, bool, Arc<RenderImage>)>, cx: &mut Context<Self>) {
        if self.desktop.read(cx).locked {
            return;
        }
        let (notice, preview) = match saved {
            Some((path, copied, image)) => (screenshot_notice(Some((path, copied))), Some(image)),
            None => (screenshot_notice(None), None),
        };
        self.take_in(notice, preview, cx);
    }

    fn hear(&mut self, event: Event, cx: &mut Context<Self>) {
        self.heard.push_back(event);
        if !self.reads {
            self.look_at(cx);
        }
    }

    /// Takes in what was heard, in its order.
    fn look_at(&mut self, cx: &mut Context<Self>) {
        self.reads = false;
        while let Some(event) = self.heard.pop_front() {
            match event {
                Event::Gone(id) => {
                    if let Some(number) = self.number_of(&id) {
                        self.forget(number, cx);
                    }
                }
                Event::Unheard(id) => {
                    if let Some(number) = self.number_of(&id) {
                        self.goes_unheard(number, cx);
                    }
                }
                // What a picture was read from can be large, and goes with that.
                Event::Shown(mut notice) => match notice.picture.take_if(|it| !matches!(it, Picture::Icon(_))) {
                    None => self.take_in(*notice, None, cx),
                    Some(picture) => {
                        self.reads = true;
                        let read = cx.background_spawn(async move { drawn(&picture) });
                        let read = read.with_timeout(READS, cx.background_executor());
                        cx.spawn(async move |this, cx| {
                            let picture = read.await.ok().flatten();
                            this.update(cx, |this, cx| {
                                this.take_in(*notice, picture, cx);
                                this.look_at(cx);
                            })
                            .ok();
                        })
                        .detach();
                        return;
                    }
                },
            }
        }
    }

    /// It stays as it is, without what nobody hears any more.
    fn goes_unheard(&mut self, number: u64, cx: &mut Context<Self>) {
        let Some(before) = self.get(number) else { return };
        let mut notice = Notice::clone(&before.notice);
        notice.buttons.clear();
        notice.opens = None;
        let kept = Kept { notice: Rc::new(notice), ..before.clone() };
        // It is no news, and not heard again.
        if self.rang.as_ptr() == Rc::as_ptr(&before.notice) {
            self.rang = Rc::downgrade(&kept.notice);
        }
        self.store.change(&kept);
        self.queue.change(&kept);
        cx.notify();
    }

    fn number_of(&self, id: &Id) -> Option<u64> {
        self.store.number_of(id).or_else(|| self.queue.number_of(id))
    }

    /// One has come, or is another one now.
    fn take_in(&mut self, mut notice: Notice, picture: Option<Arc<RenderImage>>, cx: &mut Context<Self>) {
        let same_exit = exit_number(&self.store, &mut notice);
        let number = same_exit.or_else(|| self.number_of(&notice.id)).unwrap_or_else(|| {
            self.last += 1;
            self.last
        });
        self.pictures.extend(picture.clone());
        // Feedback for the user's own capture is useful even in a fullscreen game.
        let rule = if notice.id == SCREENSHOT { AppNotices::Always } else { self.rule(&notice, cx) };
        let kept = Kept { number, notice: Rc::new(notice), picture };
        let verdict = self.around(cx).verdict(&kept, rule);
        if verdict == Verdict::Nowhere {
            self.forget(number, cx);
            return self.end(&kept, End::Expired, cx);
        }
        let is_passing = kept.notice.is_passing;
        if is_passing {
            self.store.take(number);
        } else {
            for over in self.store.put(kept.clone()) {
                self.queue.take(over.number);
                self.held.retain(|held| *held != over.number);
                self.end(&over, End::Expired, cx);
            }
            if self.is_listed {
                self.store.read(None);
            }
        }
        let has_place = match verdict {
            // One that has a banner keeps it.
            _ if self.queue.get(number).is_some() => self.queue.push(kept.clone(), rule),
            Verdict::Banner | Verdict::Waits => self.queue.push(kept.clone(), rule),
            Verdict::Held if !is_passing => {
                self.held.retain(|held| *held != number);
                self.held.push(number);
                true
            }
            _ => false,
        };
        if is_passing && !has_place {
            self.end(&kept, End::Expired, cx);
        }
        self.go_on(cx);
    }

    /// Gives the banner to the next one, once it is free.
    fn go_on(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        self.pictures.retain(|picture| {
            let is_shown = Arc::strong_count(picture) > 1;
            if !is_shown {
                cx.drop_image(picture.clone(), None);
            }
            is_shown
        });
        if self.is_busy && self.queue.now.is_none() {
            return;
        }
        for (kept, verdict) in self.queue.next(self.around(cx)) {
            match verdict {
                _ if kept.notice.is_passing => self.end(&kept, End::Expired, cx),
                Verdict::Held => self.held.push(kept.number),
                _ => {}
            }
        }
        self.is_busy = self.queue.now.is_some();
        self.ring(cx);
    }

    /// Has the sound of the one with the banner played once, unless a banner would not be shown for it now.
    fn ring(&mut self, cx: &mut Context<Self>) {
        let Some(kept) = self.queue.now.as_ref().filter(|now| self.rang.as_ptr() != Rc::as_ptr(&now.notice)) else {
            return;
        };
        let verdict = self.around(cx).verdict(kept, self.rule(&kept.notice, cx));
        if matches!(verdict, Verdict::Held | Verdict::Waits) {
            return;
        }
        // A banner shown during a call stays silent even after sharing ends.
        self.rang = Rc::downgrade(&kept.notice);
        if verdict == Verdict::Banner
            && !self.desktop.read(cx).is_seen_by_others()
            && let Some(chime) = kept.notice.chime.clone()
        {
            cx.emit(Rings(chime));
        }
    }

    /// The one that has a banner.
    pub(crate) fn now(&self) -> Option<&Kept> {
        self.queue.now.as_ref()
    }

    /// The banner has closed.
    fn has_closed(&mut self, cx: &mut Context<Self>) {
        if let Some(kept) = self.queue.now.take().filter(|kept| kept.notice.is_passing) {
            self.end(&kept, End::Expired, cx);
        }
        self.is_busy = false;
        self.go_on(cx);
    }

    fn list_live(&mut self, cx: &mut Context<Self>) {
        let active = self.live.read(cx).listed();
        let old: Vec<_> = self
            .store
            .groups()
            .iter()
            .flat_map(|group| &group.all)
            .filter(|k| matches!(k.notice.id, Id::Live(_)) && k.notice.stays)
            .map(|k| (k.notice.id.clone(), k.number))
            .collect();
        if active.is_empty() && old.is_empty() {
            return;
        }
        for (_, number) in &old {
            self.store.take(*number);
        }
        for notice in active {
            let number = old.iter().find(|(id, _)| id == &notice.id).map(|(_, n)| *n).unwrap_or_else(|| {
                self.last += 1;
                self.last
            });
            for gone in self.store.put(Kept { number, notice: Rc::new(notice), picture: None }) {
                self.end(&gone, End::Expired, cx);
            }
            self.store.read(Some(number));
        }
        cx.notify();
    }

    /// The groups of the list.
    pub(crate) fn groups(&self) -> &[Group] {
        self.store.groups()
    }

    /// Whether the clock says that there is something new.
    pub(crate) fn has_news(&self) -> bool {
        self.store.has_unread() && !self.settings.all.do_not_disturb
    }

    pub(crate) fn waiting(&self) -> usize {
        self.held.iter().filter(|n| self.store.get(**n).is_some()).count()
    }

    /// Whether the user wants none now.
    pub(crate) fn is_quiet(&self) -> bool {
        self.settings.all.do_not_disturb
    }

    /// The clock of a display is here.
    pub(crate) fn sit(&mut self, display: DisplayId, bar: &Surface, rect: Bounds<Pixels>, cx: &mut Context<Self>) {
        if self.seats.sit(display, bar, rect) {
            cx.emit(Moved);
        }
    }

    /// The user looks at the list, or no more.
    pub(crate) fn set_listed(&mut self, listed: bool, cx: &mut Context<Self>) {
        self.is_listed = listed;
        self.list_live(cx);
        self.store.read(None);
        // All of them are there to be seen.
        self.held.clear();
        if let Some(kept) = self.queue.now.take_if(|_| listed).filter(|kept| kept.notice.is_passing) {
            self.end(&kept, End::Expired, cx);
        }
        self.go_on(cx);
    }

    fn read(&mut self, number: u64, cx: &mut Context<Self>) {
        self.store.read(Some(number));
        cx.notify();
    }

    fn get(&self, number: u64) -> Option<Kept> {
        self.store.get(number).or_else(|| self.queue.get(number)).cloned()
    }

    /// Takes one out everywhere.
    fn forget(&mut self, number: u64, cx: &mut Context<Self>) {
        self.store.take(number);
        self.queue.take(number);
        self.held.retain(|held| *held != number);
        self.go_on(cx);
    }

    /// Tells who sent it that it has ended.
    fn end(&self, kept: &Kept, why: End, cx: &App) {
        let (Some(server), id, turn) = (self.server.clone(), kept.notice.id.clone(), kept.notice.turn) else { return };
        cx.background_spawn(async move { server.end(&id, turn, why).await }).detach();
    }

    /// The user puts one away.
    pub(crate) fn dismiss(&mut self, number: u64, cx: &mut Context<Self>) {
        if let Some(kept) = self.get(number) {
            self.end(&kept, End::Dismissed, cx);
            self.forget(number, cx);
        }
    }

    /// The user puts all of them away.
    pub(crate) fn clear(&mut self, cx: &mut Context<Self>) {
        for kept in self.store.clear() {
            self.end(&kept, End::Dismissed, cx);
            self.queue.take(kept.number);
        }
        self.go_on(cx);
    }

    /// Does what a press on a notice is for, or goes to its app.
    pub(crate) fn open(&mut self, number: u64, cx: &mut Context<Self>) {
        let Some(kept) = self.get(number) else { return };
        if let Id::Live(source) = &kept.notice.id
            && kept.notice.stays
        {
            self.live.update(cx, |live, cx| live.press(source, "default", cx));
            return;
        }
        if kept.notice.id == SCREENSHOT {
            self.forget(number, cx);
            if !self.desktop.read(cx).locked
                && let Some(Picture::File(path)) = &kept.notice.picture
            {
                cx.emit(EditScreenshot(path.to_path_buf()));
            }
            return;
        }
        if kept.notice.id == MISSED {
            self.forget(number, cx);
            return self.desktop.read(cx).toggle(LIST);
        }
        if let Some(act) = kept.notice.opens.clone() {
            return self.act(&kept, act, cx);
        }
        if let Some((apps, app)) = self.app_of(&kept.notice, cx) {
            apps.update(cx, |apps, cx| apps.open(&app.id, cx));
        }
        if !kept.notice.stays {
            self.dismiss(number, cx);
        }
    }

    /// Presses a button of a notice.
    pub(crate) fn press(&mut self, number: u64, button: usize, cx: &mut Context<Self>) {
        let Some(kept) = self.get(number) else { return };
        if let Id::Live(source) = &kept.notice.id
            && kept.notice.stays
        {
            self.live.update(cx, |live, cx| live.toggle_hidden(source, cx));
            return;
        }
        if let Some(button) = kept.notice.buttons.get(button) {
            self.act(&kept, button.act.clone(), cx);
        }
    }

    fn act(&mut self, kept: &Kept, act: Act, cx: &mut Context<Self>) {
        let app = kept.notice.app.as_ref().unwrap_or(&kept.notice.app_name).to_string();
        let (server, notice) = (self.server.clone(), Notice::clone(&kept.notice));
        activation_token(&app, cx, move |token, cx| {
            let answer = async move {
                if let Some(server) = server {
                    server.act(&notice, &act, token.as_deref()).await;
                }
            };
            cx.background_spawn(answer).detach();
        });
        if !kept.notice.stays {
            self.forget(kept.number, cx);
        }
    }

    fn app_of(&self, notice: &Notice, cx: &App) -> Option<(Entity<Apps>, crate::apps::Found)> {
        if notice.app.as_deref().is_some_and(|id| id.starts_with(':')) {
            return None;
        }
        let apps = self.apps.as_ref()?;
        Some((apps.clone(), apps.read(cx).find(notice.app.as_deref(), &notice.app_name)?))
    }

    /// Who sent it.
    pub(crate) fn sender(&self, notice: &Notice, cx: &App) -> Sender {
        if notice.id == SCREENSHOT {
            return Sender { name: "Screenshot".into(), icon: "camera-photo-symbolic".into(), is_installed: true };
        }
        if let Id::Own(_) = notice.id {
            return Sender {
                name: words::NOTIFICATIONS.into(),
                icon: "preferences-system-notifications-symbolic".into(),
                is_installed: true,
            };
        }
        if let Some((_, app)) = self.app_of(notice, cx) {
            return Sender { name: app.name, icon: app.icon, is_installed: true };
        }
        let id = || notice.app.as_deref().and_then(|id| id.rsplit('.').next()).unwrap_or_default().to_owned();
        let name = if notice.app_name.is_empty() { one_line(&id()) } else { one_line(&notice.app_name) };
        let name = if name.is_empty() { words::UNKNOWN_APP.into() } else { name };
        Sender { name, icon: icon(notice.app_icon.as_ref()).unwrap_or_default(), is_installed: false }
    }

    /// Looks at whether the user plays and whether they are there.
    fn look_at_desktop(&mut self, cx: &mut Context<Self>) {
        let is_locked = self.desktop.read(cx).locked;
        let was_locked = std::mem::replace(&mut self.is_locked, is_locked);
        if is_locked && let Some(number) = self.queue.number_of(&SCREENSHOT) {
            self.queue.take(number);
        }
        self.look_at_games(cx);
        if was_locked != is_locked {
            self.tell_missed(words::while_you_were_away, cx);
        }
    }

    /// Looks at whether the user plays.
    fn look_at_games(&mut self, cx: &mut Context<Self>) {
        let desktop = self.desktop.read(cx);
        let front = desktop.game();
        let is_there = |window: &u32| desktop.windows.contains_key(window);
        match (front, &mut self.plays) {
            (Some(window), _) => self.plays = Some(Plays { window, away: None }),
            (None, Some(plays)) if !is_there(&plays.window) => return self.has_played(cx),
            (None, Some(plays)) if plays.away.is_none() => {
                let time = self.times.away;
                plays.away = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(time).await;
                    this.update(cx, |this, cx| this.has_played(cx)).ok();
                }));
            }
            _ => {}
        }
        if !self.queue.is_empty() {
            self.go_on(cx);
        }
    }

    fn has_played(&mut self, cx: &mut Context<Self>) {
        self.plays = None;
        self.tell_missed(words::while_you_played, cx);
    }

    /// Tells of what came meanwhile, once the user can see it: nothing, the one there was, or how many.
    fn tell_missed(&mut self, all: fn(usize) -> String, cx: &mut Context<Self>) {
        if self.is_locked || self.plays.is_some() {
            return self.go_on(cx);
        }
        let held = std::mem::take(&mut self.held);
        let held: Vec<_> = held.into_iter().filter_map(|number| self.store.get(number).cloned()).collect();
        match &*held {
            [] => {}
            [one] => drop(self.queue.push(one.clone(), self.rule(&one.notice, cx))),
            _ => {
                let mut names = Vec::new();
                for kept in held.iter().rev() {
                    let name = self.sender(&kept.notice, cx).name;
                    if !names.contains(&name) {
                        names.push(name);
                    }
                }
                self.last += 1;
                let notice = Notice {
                    id: MISSED,
                    turn: 0,
                    app: None,
                    app_name: "".into(),
                    app_icon: None,
                    title: all(held.len()).into(),
                    body: words::list(&names).into(),
                    picture: None,
                    buttons: Vec::new(),
                    opens: None,
                    urgency: Urgency::Normal,
                    is_call: false,
                    is_passing: true,
                    stays: false,
                    progress: None,
                    chime: None,
                    at: dwerg_services::clock::now(),
                };
                let kept = Kept { number: self.last, notice: Rc::new(notice), picture: None };
                self.queue.push(kept, AppNotices::Banner);
            }
        }
        self.go_on(cx);
    }
}

/// The icon of a picture that has one: its name in the theme, or its path.
fn icon(picture: Option<&Picture>) -> Option<SharedString> {
    match picture? {
        Picture::Icon(name) => Some(name.clone().into()),
        Picture::File(file) => Some(file.to_str()?.to_owned().into()),
        _ => None,
    }
}

/// Reads a picture for GPUI, which has blue first.
fn drawn(picture: &Picture) -> Option<Arc<RenderImage>> {
    let mut pixels = RgbaImage::from_raw(SIDE, SIDE, picture.square(SIDE)?)?;
    pixels.pixels_mut().for_each(|pixel| pixel.0.swap(0, 2));
    Some(Arc::new(RenderImage::new(vec![Frame::new(pixels)])))
}

fn screenshot_notice(saved: Option<(PathBuf, bool)>) -> Notice {
    let (title, body, picture) = match saved {
        Some((path, copied)) => {
            let body = if copied { "Copied to clipboard · Click to edit" } else { "Couldn’t copy · Click to edit" };
            ("Saved to Screenshots", body, Some(Picture::File(path.into())))
        }
        None => ("Couldn’t save screenshot", "", None),
    };
    Notice {
        id: SCREENSHOT,
        turn: 0,
        app: None,
        app_name: "".into(),
        app_icon: None,
        title: title.into(),
        body: body.into(),
        picture,
        buttons: Vec::new(),
        opens: None,
        urgency: Urgency::High,
        is_call: false,
        is_passing: true,
        stays: false,
        progress: None,
        chime: None,
        at: dwerg_services::clock::now(),
    }
}

fn exit_number(store: &Store, notice: &mut Notice) -> Option<u64> {
    if !matches!(notice.id, Id::Stopped(_) | Id::Crash(_)) {
        return None;
    }
    store
        .groups()
        .iter()
        .flat_map(|group| &group.all)
        .find(|kept| crate::live::merge_exit(notice, &kept.notice))
        .map(|kept| kept.number)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_exit_and_crash_leave_a_single_message_in_either_order() {
        let app: Arc<str> = "org.example.Files".into();
        let mut crash = (*store::tests::kept(1, "Files", Urgency::Normal).notice).clone();
        crash.app = Some(app.clone());
        crash.id = Id::Crash(app);
        crash.title = "Files quit unexpectedly".into();
        let mut stopped = crash.clone();
        stopped.id = Id::Stopped(dwerg_services::live::Source::Notice(4));
        stopped.title = "Photos".into();
        stopped.body = "Stopped at 43%".into();
        for pair in [[&crash, &stopped], [&stopped, &crash]] {
            let mut store = Store::default();
            for (i, event) in pair.into_iter().enumerate() {
                let mut notice = event.clone();
                let number = exit_number(&store, &mut notice).unwrap_or(i as u64);
                store.put(Kept { number, notice: Rc::new(notice), picture: None });
            }
            assert_eq!(store.groups().len(), 1);
            let all = &store.groups()[0].all;
            assert_eq!(all.len(), 1);
            assert_eq!(all[0].notice.title, crash.title);
            assert_eq!(all[0].notice.body, stopped.body);
        }
    }

    #[test]
    fn only_a_saved_screenshot_has_a_target_and_neither_stays_in_history() {
        let path = PathBuf::from("/home/a/Pictures #1/50% ¿.png");
        let saved = screenshot_notice(Some((path.clone(), true)));
        assert!(saved.is_passing);
        assert!(matches!(saved.picture, Some(Picture::File(file)) if file.as_ref() == path.as_path()));
        let partial = screenshot_notice(Some((path, false)));
        assert_ne!(saved.body, partial.body);
        let failed = screenshot_notice(None);
        assert!(failed.is_passing && failed.picture.is_none());
    }
}
