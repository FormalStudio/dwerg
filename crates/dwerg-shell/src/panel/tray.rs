//! What apps have in the bar: their icons, and the menus of these.

use std::{
    collections::{BTreeSet, HashMap},
    rc::Rc,
    time::{Duration, Instant},
};

use dwerg_services::{
    tray::{self, CheckState, Event, Host, Icons, MenuItem, Status, Toggle},
    xembed::Bridge,
};
use dwerg_settings::{Bar, BarTray};
use dwerg_ui::gpui::{
    App, AppContext, AsyncApp, Bounds, Context, DisplayId, Entity, Pixels, SharedString, Task, WeakEntity,
};

use super::Item;
use crate::{
    dialog,
    menu::{Kind, Row, Run},
    model::Desktop,
    picture::{Picture, Source},
    popup::{Popup, Under, sheet},
    surface::{Surface, activation_token},
    words,
};

/// A menu that comes later than this after the click opens no more: the user is at something else by then.
const LATE: Duration = Duration::from_secs(3);
/// How many menus can be in each other. An app may have one that is in itself.
const DEEPEST: u8 = 4;
/// The most letters in a row.
const LONGEST: usize = 200;

/// The icons of apps.
pub struct Tray {
    /// Whether this shell is where apps put them.
    is_host: bool,
    host: Option<Task<()>>,
    icons: Option<Icons>,
    /// Points of X11 for each of the desktop's while that runs, and the tray for its old programs.
    x11: Option<f64>,
    old: Option<Bridge>,
    faces: Vec<Face>,
    /// How many icons there have been.
    count: u32,
    pub(super) popup: Entity<Popup>,
    // Keep the app menu alive until More Icons has replaced it and the compositor settles it.
    previous: Entity<Popup>,
    alternate: bool,
    open: Option<Open>,
    /// Counts what was asked for, so that only the last menu opens.
    asked: u32,
}

/// One icon.
#[derive(Clone, PartialEq)]
pub struct Face {
    /// Its number, by which it is an [`Item::App`].
    pub id: u32,
    /// What a screen reader and the menu of the other icons call it.
    pub name: SharedString,
    /// What there is to see.
    pub picture: Entity<Picture>,
    key: String,
    app: String,
    has_menu: bool,
    /// Whether a click opens the menu too.
    is_menu: bool,
    /// The window of an old program that it is.
    old: Option<u32>,
}

/// Where in the bar a menu hangs.
#[derive(Clone)]
pub struct Seat {
    /// The bar.
    pub bar: Surface,
    /// Its display.
    pub display: DisplayId,
    /// The button in it.
    pub item: Item,
    /// Its place there.
    pub rect: Bounds<Pixels>,
    /// Whether a key opened it.
    pub by_key: bool,
    /// The desktop, for the room there is.
    pub desktop: Entity<Desktop>,
}

/// The menu that is open.
struct Open {
    of: Of,
    seat: Seat,
}

enum Of {
    /// Of an app, with the menus in it that are unfolded and the pictures of its rows.
    App { key: String, unfolded: BTreeSet<i32>, pictures: HashMap<i32, Entity<Picture>> },
    /// The icons that are not in the bar.
    Others(Vec<u32>),
}

/// How many of the icons are in the bar, and whether the button for the others is.
pub fn split(count: usize, bar: &Bar, room: Option<usize>) -> (usize, bool) {
    let most = match bar.tray {
        BarTray::Shown => bar.tray_max as usize,
        BarTray::Menu | BarTray::Off => 0,
    };
    let room = room.unwrap_or(usize::MAX);
    if count <= most.min(room) { (count, false) } else { (most.min(room.saturating_sub(1)), true) }
}

/// The pictures of an icon, the best first.
fn sources(item: &tray::Item) -> Vec<Source> {
    let named = |name: &str| {
        let named = Source::Named { name: name.to_owned(), folder: item.icon_theme_path.clone() };
        (!name.is_empty()).then_some(named)
    };
    let pixels = |all: &[tray::Pixmap]| (!all.is_empty()).then(|| Source::Pixels(all.to_vec()));
    let urgent = [named(&item.attention_icon_name), pixels(&item.attention_icon_pixmap)];
    let urgent = urgent.into_iter().filter(|_| item.status == Status::NeedsAttention);
    urgent.chain([named(&item.icon_name), pixels(&item.icon_pixmap)]).flatten().collect()
}

impl Tray {
    /// Without an icon. With `is_host` apps can put theirs here, while the settings have a place for them.
    pub fn new(is_host: bool, cx: &mut Context<Self>) -> Self {
        let popup = cx.new(|_| Popup::default());
        let previous = cx.new(|_| Popup::default());
        for menu in [&popup, &previous] {
            cx.observe(menu, |tray, popup, cx| {
                if tray.popup == popup {
                    if popup.read(cx).opened {
                        cx.notify();
                    } else if !popup.read(cx).is_open() {
                        tray.leave(None, cx);
                    }
                }
            })
            .detach();
        }
        Self {
            is_host,
            host: None,
            icons: None,
            x11: None,
            old: None,
            faces: Vec::new(),
            count: 0,
            popup,
            previous,
            alternate: false,
            open: None,
            asked: 0,
        }
    }

    /// Follows the settings. An app that finds a place for its icon can hide behind it, so without room for icons in the bar
    /// there is no such place.
    pub fn set(&mut self, bar: &Bar, cx: &mut Context<Self>) {
        let has_room = [&bar.left, &bar.center, &bar.right].into_iter().flatten().any(|item| item == "tray");
        let hosts = self.is_host && has_room && bar.tray != BarTray::Off;
        if hosts && self.host.is_none() {
            self.host = Some(cx.spawn(async move |tray, cx| {
                if let Err(error) = Self::follow(&tray, cx).await {
                    tracing::warn!("no icons of apps in the bar: {error}");
                }
            }));
        } else if !hosts && self.host.take().is_some() {
            self.popup.read(cx).close();
            self.icons = None;
            self.serve_old();
            self.faces.clear();
            cx.notify();
        }
    }

    /// Has a tray for the old programs of X11 whenever that runs.
    pub(crate) fn follow_x11(&mut self, desktop: &Entity<Desktop>, cx: &mut Context<Self>) {
        cx.observe(desktop, |tray, desktop, cx| {
            let now = desktop.read(cx).x11;
            if std::mem::replace(&mut tray.x11, now) != now {
                tray.serve_old();
            }
        })
        .detach();
    }

    fn serve_old(&mut self) {
        match (self.x11.filter(|_| self.icons.is_some()), &self.old) {
            (None, _) => self.old = None,
            (Some(scale), Some(old)) => old.set_scale(scale),
            (Some(scale), None) => match Bridge::start(scale) {
                Ok(old) => self.old = Some(old),
                Err(error) => tracing::warn!("no icons of old apps in the bar: {error}"),
            },
        }
    }

    async fn follow(tray: &WeakEntity<Self>, cx: &mut AsyncApp) -> anyhow::Result<()> {
        let mut host = Host::start().await?;
        let icons = host.icons();
        tray.update(cx, |tray, cx| {
            tray.icons = Some(icons);
            tray.serve_old();
            tray.see(cx);
        })?;
        while let Some(event) = host.next().await {
            tray.update(cx, |tray, cx| match event {
                Event::Changed { .. } => tray.see(cx),
                Event::MenuChanged { key } => {
                    let is_open = |open: &Open| matches!(&open.of, Of::App { key: of, .. } if *of == key);
                    if tray.open.as_ref().is_some_and(is_open) {
                        tray.refresh(cx);
                    }
                }
            })?;
        }
        tray.update(cx, |tray, cx| {
            tray.icons = None;
            tray.serve_old();
            tray.see(cx);
        })?;
        anyhow::bail!("the bus is gone")
    }

    /// Takes over which icons there are.
    fn see(&mut self, cx: &mut Context<Self>) {
        let mut items = self.icons.as_ref().map(Icons::all).unwrap_or_default();
        items.retain(|item| item.status != Status::Passive);
        // In the order in which they come the first ones would be others after each login.
        items.sort_by_cached_key(|item| (item.id.to_lowercase(), item.key.clone()));
        let mut before = std::mem::take(&mut self.faces);
        for item in items {
            let title = [&item.title, &item.tooltip.title, &item.id].into_iter().find(|text| !text.is_empty());
            let name = dialog::plain(title.map_or("", |text| text));
            let at = before.iter().position(|face| face.key == item.key);
            let (id, picture) = match at.map(|at| before.swap_remove(at)) {
                Some(face) => {
                    face.picture.update(cx, |picture, cx| picture.set(sources(&item), cx));
                    (face.id, face.picture)
                }
                None => {
                    self.count += 1;
                    (self.count, cx.new(|cx| Picture::new(sources(&item), cx)))
                }
            };
            let has_menu = item.has_menu();
            let is_menu = has_menu && item.item_is_menu;
            let old = tray::old_window(&item);
            self.faces.push(Face { id, name, picture, key: item.key, app: item.id, has_menu, is_menu, old });
        }
        let is_gone = |key: &str| !self.faces.iter().any(|face| face.key == key);
        match self.open.as_ref().map(|open| &open.of) {
            Some(Of::App { key, .. }) if is_gone(key) => self.popup.read(cx).close(),
            Some(Of::Others(_)) => self.refresh(cx),
            _ => {}
        }
        cx.notify();
    }

    /// The icons, in their order.
    pub fn faces(&self) -> &[Face] {
        &self.faces
    }

    /// The button whose menu is open on a display.
    pub fn open_on(&self, display: DisplayId) -> Option<Item> {
        self.open.as_ref().filter(|open| open.seat.display == display).map(|open| open.seat.item)
    }

    fn face(&self, id: u32) -> Option<&Face> {
        self.faces.iter().find(|face| face.id == id)
    }

    /// Closes the menu that is open. True when that is what a press on this button is for.
    fn closes(&mut self, seat: &Seat, cx: &App) -> bool {
        self.asked += 1;
        let is_its = self.open_on(seat.display) == Some(seat.item);
        self.popup.read(cx).close();
        is_its
    }

    /// Does what a click on an icon is for.
    pub fn press(&mut self, id: u32, seat: Seat, cx: &mut Context<Self>) {
        let (Some(face), Some(icons)) = (self.face(id).cloned(), self.icons.clone()) else { return };
        if face.is_menu {
            return self.open_menu(id, seat, cx);
        }
        if self.closes(&seat, cx) {
            return;
        }
        if face.old.is_some() {
            let press = async move |at| icons.press(&face.key, None, at).await.map(drop);
            return ask_at(&seat, face.name, face.old, press, cx);
        }
        let (tray, asked) = (cx.weak_entity(), self.asked);
        activation_token(&face.app, cx, move |token, cx| {
            cx.spawn(async move |cx| match icons.press(&face.key, token, (0, 0)).await {
                Ok(true) => {}
                Ok(false) if face.has_menu => {
                    let menu = |tray: &mut Self, cx: &mut Context<Self>| {
                        if tray.asked == asked {
                            tray.open_menu(id, seat, cx);
                        }
                    };
                    tray.update(cx, menu).ok();
                }
                Ok(false) => tracing::debug!("the icon of {} does nothing", face.name),
                Err(error) => tracing::warn!("the icon of {} does nothing: {error}", face.name),
            })
            .detach();
        });
    }

    /// Does what a click on an icon with the middle button is for.
    pub fn press_middle(&self, id: u32, seat: &Seat, cx: &mut App) {
        let (Some(face), Some(icons)) = (self.face(id).cloned(), self.icons.clone()) else { return };
        ask_at(seat, face.name, face.old, async move |at| icons.press_middle(&face.key, at).await, cx);
    }

    /// Opens the menu of an icon, or closes it.
    pub fn open_menu(&mut self, id: u32, seat: Seat, cx: &mut Context<Self>) {
        let (Some(face), Some(icons)) = (self.face(id).cloned(), self.icons.clone()) else { return };
        if self.closes(&seat, cx) {
            return;
        }
        if !face.has_menu {
            return ask_at(&seat, face.name, face.old, async move |at| icons.context_menu(&face.key, at).await, cx);
        }
        let (asked, since) = (self.asked, Instant::now());
        cx.spawn(async move |tray, cx| {
            let there = icons.open_menu(&face.key).await;
            if let Err(error) = &there {
                tracing::warn!("no menu of {}: {error}", face.name);
            }
            let shows = |tray: &mut Self, cx: &mut Context<Self>| {
                let has_rows = there.is_ok_and(|menu| menu.visible_children().next().is_some());
                let shows = has_rows && tray.asked == asked && since.elapsed() < LATE;
                if shows {
                    let (unfolded, pictures) = (BTreeSet::new(), HashMap::new());
                    let of = Of::App { key: face.key.clone(), unfolded, pictures };
                    tray.show(of, face.name.clone(), seat, cx);
                }
                shows
            };
            if !tray.update(cx, shows).unwrap_or(false) {
                icons.close_menu(&face.key).await;
            }
        })
        .detach();
    }

    /// Opens the menu of the icons that are not in the bar, or closes it.
    pub fn open_others(&mut self, others: Vec<u32>, seat: Seat, cx: &mut Context<Self>) {
        if self.open_on(seat.display) == Some(seat.item) {
            self.closes(&seat, cx);
            return;
        }
        self.asked += 1;
        let asked = self.asked;
        let tray = cx.weak_entity();
        // The bar's window has the press now, and the menu is measured in it.
        cx.defer(move |cx| {
            let show = |tray: &mut Self, cx: &mut Context<Self>| {
                if tray.asked != asked {
                    return;
                }
                if tray.popup.read(cx).is_open() {
                    std::mem::swap(&mut tray.popup, &mut tray.previous);
                    tray.alternate = !tray.alternate;
                }
                tray.show(Of::Others(others), words::MORE_ICONS.into(), seat, cx);
            };
            tray.update(cx, show).ok();
        });
    }

    fn show(&mut self, of: Of, name: SharedString, seat: Seat, cx: &mut Context<Self>) {
        let key = if let Of::App { key, .. } = &of { Some(key.clone()) } else { None };
        self.leave(key.as_deref(), cx);
        let (window, desktop, by_key) = (seat.bar.window(), seat.desktop.clone(), seat.by_key);
        let under = Under { bar: seat.bar.clone(), display: seat.display, rect: seat.rect };
        self.open = Some(Open { of, seat });
        let rows = self.rows(cx);
        let opened = window.update(cx, |_, window, cx| sheet(rows, &desktop, window, cx)).and_then(|sheet| {
            self.popup.update(cx, |popup, cx| {
                popup.open(if self.alternate { "tray-alt" } else { "tray" }, name, sheet, Some(under), by_key, cx)
            })
        });
        if let Err(error) = opened {
            tracing::error!("no menu in the bar: {error:#}");
            self.leave(None, cx);
        }
        cx.notify();
    }

    /// Lets go of the menu that was open, and tells its app, unless that has the next one too.
    fn leave(&mut self, next: Option<&str>, cx: &mut Context<Self>) {
        let Some(open) = self.open.take() else { return };
        cx.notify();
        if let (Of::App { key, .. }, Some(icons)) = (open.of, self.icons.clone())
            && Some(&*key) != next
        {
            cx.spawn(async move |_, _| icons.close_menu(&key).await).detach();
        }
    }

    /// Offers what there is now in the menu that is open.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let rows = self.rows(cx);
        let Some(open) = &self.open else { return };
        if rows.iter().all(Vec::is_empty) {
            return self.popup.read(cx).close();
        }
        let desktop = open.seat.desktop.clone();
        self.popup.update(cx, |popup, cx| popup.set(rows, &desktop, cx));
    }

    fn rows(&mut self, cx: &mut Context<Self>) -> Vec<Vec<Row>> {
        let tray = cx.weak_entity();
        let Some(open) = &mut self.open else { return Vec::new() };
        match &mut open.of {
            Of::App { key, unfolded, pictures } => {
                let Some(menu) = self.icons.as_ref().and_then(|icons| icons.menu(key)) else { return Vec::new() };
                let mut rows =
                    Rows { tray, unfolded, before: std::mem::take(pictures), pictures, all: vec![Vec::new()] };
                rows.add(&menu, 0, cx);
                rows.all
            }
            Of::Others(others) => {
                let there = others.iter().filter_map(|id| self.faces.iter().find(|face| face.id == *id));
                let row = |face: &Face| {
                    let id = face.id;
                    let does = |does: fn(&mut Self, u32, Seat, &mut Context<Self>)| {
                        let (tray, seat) = (tray.clone(), open.seat.clone());
                        move |cx: &mut App| {
                            // Its own menu opens in the place of this one, and is no second press on the button of it.
                            let run = |tray: &mut Self, cx: &mut Context<Self>| {
                                tray.leave(None, cx);
                                does(tray, id, seat.clone(), cx);
                            };
                            tray.update(cx, run).ok();
                        }
                    };
                    let row = Row::new(face.name.clone(), does(Self::press));
                    let menu = Some(Rc::new(does(Self::open_menu)) as Run);
                    Row { picture: Some(face.picture.clone()), menu, ..row }
                };
                vec![there.map(row).collect()]
            }
        }
    }

    fn fold(&mut self, row: i32, cx: &mut Context<Self>) {
        let Some(Open { of: Of::App { key, unfolded, .. }, .. }) = &mut self.open else { return };
        if unfolded.remove(&row) {
            return self.refresh(cx);
        }
        unfolded.insert(row);
        let (key, icons) = (key.clone(), self.icons.clone());
        cx.spawn(async move |tray, cx| {
            if let Some(Err(error)) = async { Some(icons?.unfold(&key, row).await) }.await {
                tracing::debug!("an app has nothing more for its menu: {error}");
            }
            tray.update(cx, |tray, cx| tray.refresh(cx)).ok();
        })
        .detach();
    }

    fn choose(&mut self, row: i32, cx: &mut Context<Self>) {
        let (Some(Open { of: Of::App { key, .. }, .. }), Some(icons)) = (&self.open, self.icons.clone()) else {
            return;
        };
        let Some(face) = self.faces.iter().find(|face| face.key == *key).cloned() else { return };
        activation_token(&face.app, cx, move |token, cx| {
            cx.spawn(async move |_| {
                if let Err(error) = icons.choose(&face.key, row, token).await {
                    tracing::warn!("a row in the menu of {} does nothing: {error}", face.name);
                }
            })
            .detach();
        });
    }
}

/// Asks an app for something of its own at its icon. One of X11 is told where that is. What an old program opens comes to be
/// there.
fn ask_at<T, E>(seat: &Seat, name: SharedString, old: Option<u32>, ask: T, cx: &mut App)
where
    T: AsyncFnOnce((i32, i32)) -> Result<(), E> + 'static,
    E: std::fmt::Display,
{
    let Bounds { origin, size } = seat.rect;
    let at = [origin.x + size.width / 2., origin.y + size.height].map(|at| f64::from(at.as_f32()));
    let then = move |at, cx: &mut App| {
        cx.spawn(async move |_| {
            if let Err(error) = ask(at).await {
                tracing::debug!("the icon of {name} does nothing: {error}");
            }
        })
        .detach();
    };
    seat.desktop.update(cx, |desktop, cx| desktop.place_x11(seat.bar.role(), at.into(), old, then, cx));
}

/// Makes the rows of an app's menu, with those of each menu in it that is unfolded below its own.
struct Rows<'a> {
    tray: WeakEntity<Tray>,
    unfolded: &'a BTreeSet<i32>,
    before: HashMap<i32, Entity<Picture>>,
    pictures: &'a mut HashMap<i32, Entity<Picture>>,
    all: Vec<Vec<Row>>,
}

impl Rows<'_> {
    fn add(&mut self, of: &MenuItem, depth: u8, cx: &mut App) {
        for item in of.visible_children() {
            if item.separator {
                self.all.push(Vec::new());
                continue;
            }
            let is_open = self.unfolded.contains(&item.id);
            let row = self.row(item, depth, is_open, cx);
            self.all.last_mut().into_iter().for_each(|section| section.push(row.clone()));
            if item.has_children && is_open && depth < DEEPEST {
                self.add(item, depth + 1, cx);
            }
        }
    }

    fn row(&mut self, item: &MenuItem, depth: u8, is_open: bool, cx: &mut App) -> Row {
        let label = dialog::clean(&item.label, LONGEST);
        if item.section {
            return Row { depth, ..Row::heading(label) };
        }
        let (tray, id) = (self.tray.clone(), item.id);
        let does: fn(&mut Tray, i32, &mut Context<Tray>) = if item.has_children { Tray::fold } else { Tray::choose };
        let run = move |cx: &mut App| {
            let tray = tray.clone();
            // The menu is in use while it calls this.
            cx.defer(move |cx| drop(tray.update(cx, |tray, cx| does(tray, id, cx))));
        };
        let kind = match item.toggle {
            _ if item.has_children => Kind::Menu,
            Toggle::Radio => Kind::OneOf,
            _ => Kind::Item,
        };
        let on = match kind {
            Kind::Menu => Some(is_open),
            _ => (item.toggle != Toggle::None).then_some(item.check == CheckState::Checked),
        };
        let picture = self.picture(item, cx);
        Row { enabled: item.enabled, on, kind, depth, picture, ..Row::new(label, run) }
    }

    fn picture(&mut self, item: &MenuItem, cx: &mut App) -> Option<Entity<Picture>> {
        let source = match &*item.icon_name {
            _ if !item.icon_png.is_empty() => Source::File(item.icon_png.clone()),
            "" => return None,
            name => Source::Named { name: name.to_owned(), folder: String::new() },
        };
        let picture = match self.before.remove(&item.id) {
            Some(picture) => {
                picture.update(cx, |picture, cx| picture.set(vec![source], cx));
                picture
            }
            None => cx.new(|cx| Picture::new(vec![source], cx)),
        };
        self.pictures.insert(item.id, picture.clone());
        Some(picture)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_has_no_room_in_the_bar_is_behind_a_button_that_has_room() {
        let shown = Bar::default();
        assert_eq!(
            [0, 5, 6, 12].map(|count| split(count, &shown, None)),
            [(0, false), (5, false), (5, true), (5, true)]
        );
        assert_eq!([4, 3, 0].map(|room| split(4, &shown, Some(room))), [(4, false), (2, true), (0, true)]);
        assert_eq!(split(12, &shown, Some(3)), (2, true));
        let none = Bar { tray_max: 0, ..Bar::default() };
        let menu = Bar { tray: BarTray::Menu, ..Bar::default() };
        assert_eq!([&none, &menu].map(|bar| split(1, bar, None)), [(0, true); 2]);
        assert_eq!([&none, &menu].map(|bar| split(0, bar, None)), [(0, false); 2]);
    }
}
