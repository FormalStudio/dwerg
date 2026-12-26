//! `dwerg_drag_items_v1`: each thing of a drag for itself. The source says where they lie and the target where they go, and
//! they are carried from the one to the other. A picture that hangs from the hand is the plain case of it.

use std::time::Duration;

use dwerg_anim::{Time, Way};
use dwerg_layout::{Point, Rect, View, WindowId};
use dwerg_protocol::items::server::{
    dwerg_drag_item_offer_v1::{self, DwergDragItemOfferV1},
    dwerg_drag_item_source_v1::{self, DwergDragItemSourceV1},
    dwerg_drag_items_manager_v1::{self, DwergDragItemsManagerV1},
};
use smithay::{
    reexports::wayland_server::{
        Client, DataInit, DisplayHandle, New, Resource,
        backend::{ClientId, GlobalId},
        protocol::{wl_data_offer::WlDataOffer, wl_data_source::WlDataSource, wl_pointer::Axis, wl_surface::WlSurface},
    },
    wayland::{Dispatch2, GlobalDispatch2, compositor::give_role},
};

use super::{Air, HANDOVER, Phase, app::Parcel, icon::Icon, middle};
use crate::{
    State,
    shell::rests_at,
    surface::{geometry, root_of},
};

/// How many things a source can say something of.
const MOST: usize = 8;
/// How long what was dropped hangs in the air until the target says where it goes.
const WAITS: Duration = Duration::from_millis(200);
/// How long the source can say where things lie that fly home. They would never arrive if it went on.
const TURNS: Duration = Duration::from_secs(1);

/// The global, and what the apps have said through it.
pub(super) struct Items {
    _global: GlobalId,
    lists: Vec<List>,
    takers: Vec<Taker>,
}

/// What a source has said before its drag.
struct List {
    object: DwergDragItemSourceV1,
    source: WlDataSource,
    items: Vec<(WlSurface, Rect)>,
}

/// An app that says more of what is over it.
struct Taker {
    object: DwergDragItemOfferV1,
    offer: WlDataOffer,
    /// The thing under the hand that takes it.
    thing: Option<Rect>,
    /// It was told that the user wants a link.
    links: bool,
}

/// The things that are carried.
pub(super) struct Load {
    object: DwergDragItemSourceV1,
    items: Vec<Item>,
    /// How long a place can still change while they fly home.
    turns_until: Option<Time>,
}

pub(super) struct Item {
    surface: WlSurface,
    /// Where it lies, in the surface that the drag began in.
    rect: Rect,
    /// Its number among the pictures that are shown.
    sheet: Option<usize>,
    is_home: bool,
}

/// What the target says after the drop.
pub(super) struct Landing {
    surface: WlSurface,
    offers: Vec<WlDataOffer>,
    places: Vec<Rect>,
    thing: Option<Rect>,
    /// The window in use right after the drop.
    used: Option<WindowId>,
}

/// Where a picture goes.
enum Spot {
    At(Rect),
    /// It cannot be seen there, or has no place of its own.
    Into((f64, f64)),
}

impl Items {
    pub fn new(display: &DisplayHandle) -> Self {
        let global = display.create_global::<State, DwergDragItemsManagerV1, _>(1, Manager);
        Self { _global: global, lists: Vec::new(), takers: Vec::new() }
    }

    /// What a drag that begins with this source has.
    pub fn begin(&mut self, source: &WlDataSource) -> Option<Load> {
        let list = self.lists.iter_mut().find(|list| list.source == *source && !list.items.is_empty())?;
        let items = std::mem::take(&mut list.items).into_iter();
        let items = items.map(|(surface, rect)| Item { surface, rect, sheet: None, is_home: false }).collect();
        Some(Load { object: list.object.clone(), items, turns_until: None })
    }

    fn of<'a>(&'a mut self, offers: &'a [WlDataOffer]) -> impl Iterator<Item = &'a mut Taker> {
        self.takers.iter_mut().filter(|taker| offers.contains(&taker.offer))
    }
}

impl Load {
    /// Chooses the ones that are shown: the first, and as many of the others as the hand holds and as can be seen where they
    /// lie.
    pub fn pictures(&mut self, clip: Rect) -> Vec<Icon> {
        let mut pictures = Vec::new();
        for item in &mut self.items {
            if pictures.is_empty() || pictures.len() < 3 && is_seen(item.rect, clip) {
                item.sheet = Some(pictures.len());
                pictures.push(Icon::of_item(item.surface.clone(), within(item.rect, clip).size()));
            }
        }
        pictures
    }

    fn shown(&self) -> impl Iterator<Item = (usize, &Item)> {
        self.items.iter().enumerate().filter(|(_, item)| item.sheet.is_some())
    }

    /// Tells the source of the ones that are home now.
    pub fn come_home(&mut self, is_there: impl Fn(&Item) -> bool) {
        for (item, number) in self.items.iter_mut().zip(0..) {
            if is_there(item) && !std::mem::replace(&mut item.is_home, true) {
                self.object.returned(number);
            }
        }
    }
}

/// Whether some of a rectangle is in another.
fn is_seen(rect: Rect, clip: Rect) -> bool {
    let overlap = |at: f64, length: f64, from: f64, all: f64| length > 0. && at < from + all && at + length > from;
    overlap(rect.x, rect.width, clip.x, clip.width) && overlap(rect.y, rect.height, clip.y, clip.height)
}

/// The nearest point of the edge of a rectangle.
fn edge((x, y): (f64, f64), of: Rect) -> (f64, f64) {
    let (right, bottom) = (of.x + of.width, of.y + of.height);
    let (x, y) = (x.clamp(of.x, right), y.clamp(of.y, bottom));
    let ways = [(x - of.x, (of.x, y)), (right - x, (right, y)), (y - of.y, (x, of.y)), (bottom - y, (x, bottom))];
    ways.into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).map_or((x, y), |(_, at)| at)
}

/// The middle of a picture stays in its app's own window, and it is no larger than that.
fn within(rect: Rect, clip: Rect) -> Rect {
    let (x, y) = middle(rect);
    let (width, height) = (rect.width.min(clip.width), rect.height.min(clip.height));
    let (x, y) = (x.clamp(clip.x, clip.x + clip.width), y.clamp(clip.y, clip.y + clip.height));
    Rect::new(x - width / 2., y - height / 2., width, height)
}

/// A place that an app has named.
fn spot(rect: Rect, clip: Rect, from: (f64, f64)) -> Spot {
    if is_seen(rect, clip) {
        return Spot::At(within(rect, clip));
    }
    // An empty one says nothing of where it would be.
    let is_empty = rect.width <= 0. || rect.height <= 0.;
    Spot::Into(edge(if is_empty { from } else { middle(rect) }, clip))
}

fn moved(rect: Rect, by: Point) -> Rect {
    Rect { x: rect.x + by.x, y: rect.y + by.y, ..rect }
}

impl State {
    /// The corner of a surface on the desktop, and the part of its window that counts.
    fn ground_of(&self, surface: &WlSurface) -> Option<(Point, Rect)> {
        let root = root_of(surface);
        Some((self.surface_corner(surface)?, moved(geometry(&root)?, self.surface_corner(&root)?)))
    }

    /// What can be seen of the window that a drag begins in, in the coordinates of that surface.
    pub(super) fn seen_of(&self, origin: &WlSurface) -> Option<Rect> {
        let (corner, clip) = self.ground_of(origin)?;
        Some(moved(clip, Point::new(-corner.x, -corner.y)))
    }

    /// The middles of the places where the things that are shown lie now.
    pub(super) fn middles(&self, load: &Load, origin: &WlSurface) -> Option<Vec<(f64, f64)>> {
        let (corner, clip) = self.ground_of(origin)?;
        Some(load.shown().map(|(_, item)| middle(within(moved(item.rect, corner), clip))).collect())
    }

    fn with_takers(&mut self, act: impl Fn(&mut Taker)) {
        let offers = self.offers_below();
        self.drag.items.of(&offers).for_each(act);
    }

    /// The thing that the target has marked.
    pub(super) fn thing_below(&mut self) -> Option<Rect> {
        let offers = self.offers_below();
        self.drag.items.of(&offers).find_map(|taker| taker.thing)
    }

    /// Whether the target knows that the user wants a link.
    pub(super) fn links(&mut self) -> bool {
        let offers = self.offers_below();
        self.drag.items.of(&offers).any(|taker| taker.links)
    }

    /// Tells the target when the user wants a link, or not any more. True when that is news.
    pub(super) fn tell_link(&mut self) -> bool {
        let keys = self.held_modifiers();
        let wants = keys.ctrl && keys.shift;
        let offers = self.offers_below();
        let news = self.drag.items.of(&offers).filter(|taker| taker.links != wants);
        news.map(|taker| {
            taker.links = wants;
            taker.object.link(wants.into());
        })
        .count()
            > 0
    }

    /// The wheel turned or two fingers moved while the pointer has something.
    pub(crate) fn drag_scrolls(&mut self, (x, y): (f64, f64)) {
        if !self.pointer_holds() {
            return;
        }
        self.with_takers(|taker| {
            for (axis, by) in [(Axis::HorizontalScroll, x), (Axis::VerticalScroll, y)] {
                if by != 0. {
                    taker.object.scroll(axis, by);
                }
            }
        });
    }

    /// It was given to a surface. An app that can say where it goes is waited for.
    pub(super) fn wait_for_places(&mut self, surface: WlSurface, offers: Vec<WlDataOffer>) {
        let mut thing = None;
        let mut waits = false;
        for taker in self.drag.items.of(&offers) {
            waits = true;
            thing = thing.or(taker.thing);
        }
        let used = self.desktop.layout().focus();
        let Some(parcel) = self.parcel_mut() else { return };
        parcel.landing = Some(Landing { surface, offers, places: Vec::new(), thing, used });
        if waits { self.wait_a_while() } else { self.set_down_pictures() }
    }

    fn wait_a_while(&mut self) {
        let timer = self.after(WAITS, Self::set_down_pictures);
        self.enter_phase(Phase::Waits(Air::Until(timer)));
        self.refresh_pointer();
    }

    /// Whether what was dropped with this offer hangs in the air. With `true` when it does until somebody says something.
    fn waits_for(&self, offer: &WlDataOffer) -> Option<bool> {
        let Phase::Waits(air) = &self.drag.held.as_ref()?.phase else { return None };
        let landing = self.parcel()?.landing.as_ref()?;
        landing.offers.contains(offer).then_some(matches!(air, Air::Open))
    }

    /// Whether what was dropped hangs in the air.
    pub(super) fn waits(&self) -> bool {
        self.drag.held.as_ref().is_some_and(|drag| matches!(drag.phase, Phase::Waits(_)))
    }

    /// Has what hangs in the air go into its target when the user goes somewhere else, or it would lie over that.
    pub(super) fn look_at_air(&mut self) {
        let Some(Phase::Waits(Air::Open)) = self.drag.held.as_ref().map(|drag| &drag.phase) else { return };
        let Some(landing) = self.parcel().and_then(|parcel| parcel.landing.as_ref()) else { return };
        let now = self.desktop.layout().focus();
        let is_of_target = now
            .and_then(|window| self.xdg.surface(window))
            .is_some_and(|surface| surface.id().same_client_as(&landing.surface.id()));
        if now != landing.used && !is_of_target || self.desktop.view() != View::Desktop {
            self.set_down_pictures();
        }
    }

    fn add_place(&mut self, offer: &WlDataOffer, rect: Rect) {
        let Some(is_held) = self.waits_for(offer) else { return };
        let Some(parcel) = self.parcel_mut() else { return };
        let Some(landing) = &mut parcel.landing else { return };
        landing.places.push(rect);
        let wants = parcel.load.as_ref().and_then(|load| load.shown().last()).map_or(1, |(last, _)| last + 1);
        if landing.places.len() >= wants {
            self.set_down_pictures();
        } else if is_held {
            self.wait_a_while();
        }
    }

    /// What was dropped goes to its places, into the thing that takes it, or into the pointer.
    pub(super) fn set_down_pictures(&mut self) {
        let Some(landing) = self.parcel().and_then(|parcel| parcel.landing.as_ref()) else { return };
        if !landing.places.is_empty() {
            return self.fly_to_spots();
        }
        let into = landing.thing.zip(self.ground_of(&landing.surface)).map(|(thing, (corner, clip))| {
            let (x, y) = middle(moved(thing, corner));
            (x.clamp(clip.x, clip.x + clip.width), y.clamp(clip.y, clip.y + clip.height))
        });
        let (now, still) = (self.now(), self.settings.motion.reduced);
        let Some(drag) = &mut self.drag.held else { return };
        let gone = if still {
            self.fade(0.)
        } else {
            drag.carry.release(now, Way::SetDown, into.as_slice());
            drag.shrink(now, 200)
        };
        self.fly(gone, Self::end_drag);
    }

    /// Where the pictures belong, each with its own speed: the places of the target, or those where the things lay. None when
    /// their window is gone.
    fn spots(&self) -> Option<Vec<Spot>> {
        let (drag, parcel, now) = (self.drag.held.as_ref()?, self.parcel()?, self.now());
        let at = |sheet: usize| {
            let sheet = drag.carry.sheet(sheet, now);
            (sheet.x, sheet.y)
        };
        let Some(landing) = &parcel.landing else {
            let (corner, clip) = self.ground_of(&parcel.origin)?;
            let shown = parcel.load.as_ref()?.shown();
            let of = |(sheet, (_, item)): (usize, (usize, &Item))| spot(moved(item.rect, corner), clip, at(sheet));
            return Some(shown.enumerate().map(of).collect());
        };
        let (corner, clip) = self.ground_of(&landing.surface)?;
        let last = *landing.places.last()?;
        let place = |number: usize, sheet: usize| match landing.places.get(number) {
            Some(place) => spot(moved(*place, corner), clip, at(sheet)),
            None => match spot(moved(last, corner), clip, at(sheet)) {
                Spot::At(rect) => Spot::Into(middle(rect)),
                into => into,
            },
        };
        Some(match &parcel.load {
            Some(load) => load.shown().enumerate().map(|(sheet, (number, _))| place(number, sheet)).collect(),
            None => vec![place(0, 0)],
        })
    }

    /// Has each picture go where it belongs now.
    fn fly_to_spots(&mut self) {
        if self.spots().is_none() {
            let now = self.now();
            let Some(drag) = &mut self.drag.held else { return };
            let gone = drag.shrink(now, 240);
            return self.fly(gone, Self::end_drag);
        }
        if self.settings.motion.reduced {
            let gone = self.fade(0.);
            return self.fly(gone, |state| {
                if !state.send_pictures() {
                    return state.end_drag();
                }
                let there = state.fade(1.);
                state.fly(there, Self::arrive);
            });
        }
        self.send_pictures();
        self.arrive();
    }

    /// False when they have nowhere to go any more.
    fn send_pictures(&mut self) -> bool {
        let (Some(spots), now, still) = (self.spots(), self.now(), self.settings.motion.reduced) else { return false };
        let Some(drag) = &mut self.drag.held else { return false };
        let is_home = drag.parcel().is_some_and(|parcel| parcel.landing.is_none());
        let way = if is_home { Way::Home } else { Way::SetDown };
        // A drag without an icon lands as well, and its target hears of it.
        let mut pictures = drag.pictures_mut().iter_mut();
        let to: Vec<_> = spots
            .into_iter()
            .map(|spot| match (spot, pictures.next()) {
                (Spot::At(rect), Some(picture)) => picture.fits(now, rect, way, still),
                (Spot::At(rect), None) => middle(rect),
                (Spot::Into(at), picture) => {
                    if let Some(picture) = picture {
                        picture.vanishes(now, still);
                    }
                    at
                }
            })
            .collect();
        drag.carry.release(now, way, &to);
        drag.regain(now);
        true
    }

    /// Tells of the pictures that have arrived, and waits for the others and then for what the app draws in their places.
    fn arrive(&mut self) {
        let now = self.now();
        let Some(drag) = &mut self.drag.held else { return };
        let carry = drag.carry;
        let ways = (0..carry.sheets()).filter(|sheet| !carry.has_landed(*sheet, now));
        let next = ways.map(|sheet| rests_at(now, |time| carry.has_landed(sheet, time))).min();
        let Some(parcel) = drag.parcel_mut() else { return };
        if parcel.landing.is_none()
            && let Some(load) = &mut parcel.load
        {
            load.come_home(|item| item.sheet.map_or(next.is_none(), |sheet| carry.has_landed(sheet, now)));
        }
        if let Some(next) = next {
            return self.fly(next, Self::arrive);
        }
        if let Some(landing) = &parcel.landing {
            let offers = landing.offers.clone();
            self.drag.items.of(&offers).for_each(|taker| taker.object.landed());
        }
        let timer = self.after(HANDOVER, Self::end_drag);
        self.enter_phase(Phase::Landed(timer));
    }

    /// The pictures are gone. An app that waits for one that was still on its way has to draw the thing itself now.
    pub(super) fn tell_of_end(&mut self, parcel: &mut Parcel, has_landed: bool) {
        match (&parcel.landing, &mut parcel.load) {
            (Some(landing), _) if !has_landed && !landing.places.is_empty() => {
                self.drag.items.of(&landing.offers).for_each(|taker| taker.object.landed());
            }
            (None, Some(load)) => load.come_home(|_| true),
            _ => {}
        }
    }

    /// Has the things go home. False when each of them has no place of its own there.
    pub(super) fn items_go_home(&mut self) -> bool {
        let until = self.now() + TURNS;
        let Some(parcel) = self.parcel_mut() else { return false };
        parcel.landing = None;
        let Some(load) = &mut parcel.load else { return false };
        load.turns_until = Some(until);
        self.fly_to_spots();
        true
    }

    fn set_origin(&mut self, object: &DwergDragItemSourceV1, number: usize, rect: Rect) {
        let now = self.now();
        let Some(drag) = &mut self.drag.held else { return };
        let flies = matches!(drag.phase, Phase::Flying(_));
        let Some(load) = drag.parcel_mut().and_then(|parcel| parcel.load.as_mut()) else { return };
        if load.object != *object || load.turns_until.is_some_and(|until| now > until) {
            return;
        }
        let goes_home = flies && load.turns_until.is_some();
        let Some(item) = load.items.get_mut(number).filter(|item| !item.is_home) else { return };
        if item.rect != rect {
            item.rect = rect;
            if goes_home && !self.settings.motion.reduced {
                self.fly_to_spots();
            }
        }
    }

    /// A surface has another picture. What has arrived in it is in that picture.
    pub(crate) fn pictures_handed_over(&mut self, surface: &WlSurface) {
        let Some(drag) = &mut self.drag.held else { return };
        let has_landed = matches!(drag.phase, Phase::Landed(_));
        let Some(parcel) = drag.parcel_mut() else { return };
        if let Some(landing) = &parcel.landing {
            if has_landed && landing.surface == *surface {
                self.end_drag();
            }
            return;
        }
        let Some(load) = parcel.load.as_ref().filter(|_| parcel.origin == *surface) else { return };
        for ((_, item), picture) in load.shown().zip(&mut parcel.pictures) {
            picture.is_gone = item.is_home;
        }
        if parcel.pictures.iter().all(|picture| picture.is_gone) {
            self.end_drag();
        }
    }
}

struct Manager;

impl GlobalDispatch2<DwergDragItemsManagerV1, State> for Manager {
    fn bind(
        &self,
        _: &mut State,
        _: &DisplayHandle,
        _: &Client,
        resource: New<DwergDragItemsManagerV1>,
        init: &mut DataInit<'_, State>,
    ) {
        init.init(resource, Manager);
    }
}

impl Dispatch2<DwergDragItemsManagerV1, State> for Manager {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        manager: &DwergDragItemsManagerV1,
        request: dwerg_drag_items_manager_v1::Request,
        _: &DisplayHandle,
        init: &mut DataInit<'_, State>,
    ) {
        let items = &mut state.drag.items;
        match request {
            dwerg_drag_items_manager_v1::Request::GetSource { id, source } => {
                let object = init.init(id, Gives);
                if state.drag.begun.contains(&source) || items.lists.iter().any(|list| list.source == source) {
                    let error = dwerg_drag_items_manager_v1::Error::Used;
                    return manager.post_error(error, "the source is used already");
                }
                items.lists.push(List { object, source, items: Vec::new() });
            }
            dwerg_drag_items_manager_v1::Request::GetOffer { id, offer } => {
                let object = init.init(id, Takes);
                items.takers.push(Taker { object, offer, thing: None, links: false });
            }
            _ => {}
        }
    }
}

struct Gives;

impl Dispatch2<DwergDragItemSourceV1, State> for Gives {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        object: &DwergDragItemSourceV1,
        request: dwerg_drag_item_source_v1::Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, State>,
    ) {
        use dwerg_drag_item_source_v1::{Error, Request};

        let items = &mut state.drag.items;
        let Some(list) = items.lists.iter_mut().find(|list| list.object == *object) else { return };
        let has_begun = state.drag.begun.contains(&list.source);
        match request {
            Request::AddItem { surface, x, y, width, height, radius } => {
                let refused = if has_begun {
                    Some((Error::Started, "the drag has begun"))
                } else if list.items.len() >= MOST {
                    Some((Error::TooMany, "there are 8 items already"))
                } else if width <= 0. || height <= 0. || radius < 0. {
                    Some((Error::InvalidSize, "an item has a width and a height, and a radius of 0 or more"))
                } else if list.items.iter().any(|(of, _)| *of == surface)
                    || give_role(&surface, "dwerg_drag_item").is_err()
                {
                    Some((Error::Role, "the surface is something else already"))
                } else {
                    None
                };
                match refused {
                    Some((error, why)) => object.post_error(error, why),
                    None => list.items.push((surface, Rect::new(x, y, width, height))),
                }
            }
            Request::SetOrigin { item, x, y, width, height } => {
                let number = item as usize;
                let carried = state.parcel().and_then(|parcel| parcel.load.as_ref());
                let carried = carried.filter(|load| load.object == *object).map(|load| load.items.len());
                let Some(list) = state.drag.items.lists.iter_mut().find(|list| list.object == *object) else { return };
                if width < 0. || height < 0. {
                    return object.post_error(Error::InvalidSize, "a width and a height are 0 or more");
                }
                // Of a drag that is over nobody knows any more how many there were.
                if number >= carried.unwrap_or(if has_begun { MOST } else { list.items.len() }) {
                    return object.post_error(Error::InvalidItem, format!("there is no item {item}"));
                }
                let rect = Rect::new(x, y, width, height);
                if let Some((_, before)) = list.items.get_mut(number) {
                    *before = rect;
                }
                state.set_origin(object, number, rect);
            }
            // Nothing shows the number yet.
            Request::SetCount { .. } | Request::Destroy => {}
            _ => {}
        }
    }

    fn destroyed(&self, state: &mut State, _: ClientId, object: &DwergDragItemSourceV1) {
        state.drag.items.lists.retain(|list| list.object != *object);
    }
}

struct Takes;

impl Dispatch2<DwergDragItemOfferV1, State> for Takes {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        object: &DwergDragItemOfferV1,
        request: dwerg_drag_item_offer_v1::Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, State>,
    ) {
        use dwerg_drag_item_offer_v1::{Error, Request};

        let Some(taker) = state.drag.items.takers.iter_mut().find(|taker| taker.object == *object) else { return };
        let refuse = || object.post_error(Error::InvalidSize, "no size is below 0");
        match request {
            Request::SetTarget { x, y, width, height } => {
                if width < 0. || height < 0. {
                    return refuse();
                }
                taker.thing = (width > 0. && height > 0.).then(|| Rect::new(x, y, width, height));
                state.forget_verdict();
            }
            Request::AddPlace { x, y, width, height, radius } => {
                if width < 0. || height < 0. || radius < 0. {
                    return refuse();
                }
                let offer = taker.offer.clone();
                state.add_place(&offer, Rect::new(x, y, width, height));
            }
            Request::Hold => {
                let offer = taker.offer.clone();
                let has_place = |landing: &Landing| !landing.places.is_empty();
                let is_told = state.parcel().and_then(|parcel| parcel.landing.as_ref()).is_some_and(has_place);
                if !is_told && state.waits_for(&offer) == Some(false) {
                    state.enter_phase(Phase::Waits(Air::Open));
                }
            }
            _ => {}
        }
    }

    fn destroyed(&self, state: &mut State, _: ClientId, object: &DwergDragItemOfferV1) {
        let takers = &mut state.drag.items.takers;
        let Some(at) = takers.iter().position(|taker| taker.object == *object) else { return };
        let Taker { offer, thing, links, .. } = takers.swap_remove(at);
        if thing.is_some() || links {
            state.forget_verdict();
        }
        if state.waits_for(&offer) == Some(true) {
            state.set_down_pictures();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Rect = Rect { x: 100., y: 100., width: 200., height: 100. };

    #[test]
    fn the_middle_of_a_place_is_in_the_window_and_it_is_no_larger() {
        let at = |rect: Rect| match spot(rect, WINDOW, (290., 150.)) {
            Spot::At(rect) => Ok((rect.x, rect.y, rect.width, rect.height)),
            Spot::Into(at) => Err(at),
        };
        assert_eq!(at(Rect::new(120., 110., 40., 20.)), Ok((120., 110., 40., 20.)));
        assert_eq!(at(Rect::new(70., 110., 40., 20.)), Ok((80., 110., 40., 20.)), "its middle is at the edge");
        assert_eq!(at(Rect::new(-900., -900., 2000., 2000.)), Ok((0., 50., 200., 100.)));
        assert_eq!(at(Rect::new(120., 400., 40., 20.)), Err((140., 200.)), "below the window");
        assert_eq!(at(Rect::default()), Err((300., 150.)), "the edge that is nearest to what flies");
    }
}
