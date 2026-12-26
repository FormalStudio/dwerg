//! `wlr-output-management-unstable-v1`: the displays for programs that arrange them, such as `wlr-randr` and `kanshi`. What
//! one of them sets is in force until the settings say something else of displays, or the session ends.

use dwerg_layout::OutputId;
use dwerg_settings::{Display, Place, Size, Turn, Use, Vary};
use smithay::{
    reexports::{
        wayland_protocols_wlr::output_management::v1::server::{
            zwlr_output_configuration_head_v1::{self, ZwlrOutputConfigurationHeadV1},
            zwlr_output_configuration_v1::{self, ZwlrOutputConfigurationV1},
            zwlr_output_head_v1::{self, AdaptiveSyncState, ZwlrOutputHeadV1},
            zwlr_output_manager_v1::{self, ZwlrOutputManagerV1},
            zwlr_output_mode_v1::{self, ZwlrOutputModeV1},
        },
        wayland_server::{
            Client, DataInit, DisplayHandle, New, Resource, WEnum, backend::ClientId, protocol::wl_output::Transform,
        },
    },
    wayland::{Dispatch2, GlobalDispatch2},
};

use crate::{
    State,
    access::{Access, Restricted},
    backend::{Offer, OfferedMode},
    output::Shown,
};

/// What a display can be scaled by, as in the settings.
const SCALES: std::ops::RangeInclusive<f64> = 1. ..=4.;

/// How far a scale is from itself when a program gives it back, with 8 bits behind the point.
const NEAR: f64 = 0.004;

/// The programs that follow the displays, and what they are about to set.
pub(super) struct Displays {
    managers: Vec<Manager>,
    sets: Vec<Set>,
    /// Which state of the displays was told last.
    serial: u32,
}

impl Displays {
    pub fn new(display: &DisplayHandle, access: &Access) -> Self {
        let filter = Box::new(access.filter(Restricted::Displays));
        display.create_global::<State, ZwlrOutputManagerV1, _>(4, Global(filter));
        Self { managers: Vec::new(), sets: Vec::new(), serial: 0 }
    }

    fn set(&mut self, object: &ZwlrOutputConfigurationV1) -> Option<&mut Set> {
        self.sets.iter_mut().find(|set| set.object == *object)
    }
}

/// A program that follows the displays.
struct Manager {
    object: ZwlrOutputManagerV1,
    client: Client,
    heads: Vec<Head>,
}

/// A monitor as a program was told of it.
struct Head {
    object: ZwlrOutputHeadV1,
    offer: Offer,
    shown: Option<Shown>,
    modes: Vec<(OfferedMode, ZwlrOutputModeV1)>,
}

/// Displays as a program wants them.
struct Set {
    object: ZwlrOutputConfigurationV1,
    /// The state of the displays that the program had seen.
    serial: u32,
    used: bool,
    heads: Vec<Wanted>,
}

/// What it wants of one of them.
struct Wanted {
    id: OutputId,
    on: bool,
    /// Width and height in pixels and the rate in a thousand seconds. Without a rate, any.
    mode: Option<((i32, i32), Option<i32>)>,
    place: Option<(i32, i32)>,
    turned: Option<Transform>,
    scale: Option<f64>,
    varies: Option<bool>,
}

impl Wanted {
    fn new(id: OutputId, on: bool) -> Self {
        Self { id, on, mode: None, place: None, turned: None, scale: None, varies: None }
    }

    /// The record that has the display this way, from the one it has now. What stays as it is shown is not written, or what
    /// follows the monitor by itself would be fixed. None for what no record can say.
    fn onto(&self, mut record: Display, offer: &Offer, shown: Option<&Shown>, mirrors: bool) -> Option<Display> {
        if !self.on {
            return Some(Display { r#use: Some(Use::Off), ..record });
        }
        let now = offer.mode.and_then(|at| offer.modes.get(at));
        if let Some((size, rate)) = self.mode
            && now.is_none_or(|now| now.size != size || rate.is_some_and(|rate| rate != now.refresh))
        {
            record.mode = Some(Size { width: size.0.try_into().ok()?, height: size.1.try_into().ok()? });
            record.rate = rate.map(|rate| f64::from(rate) / 1000.);
        }
        if let Some(turned) = self.turned.filter(|turned| shown.is_none_or(|shown| shown.transform != (*turned).into()))
        {
            record.transform = Some(turn(turned)?);
        }
        if let Some(varies) = self.varies.filter(|varies| *varies != can_vary(offer)) {
            record.vrr = Some(if varies { Vary::Always } else { Vary::Off });
        }
        // It was told the scale and the place of the display it mirrors, and has its own again afterwards.
        if mirrors {
            return Some(Display { r#use: Some(Use::Mirror), ..record });
        }
        if let Some(scale) = self.scale.filter(|scale| shown.is_none_or(|shown| (shown.scale - scale).abs() > NEAR)) {
            if !SCALES.contains(&scale) {
                return None;
            }
            record.scale = Some(scale);
        }
        // For each of them, since one without a place goes to the right of all others.
        record.place = self.at(shown).map(|(x, y)| Place(x, y)).or(record.place);
        Some(Display { r#use: Some(Use::Extend), ..record })
    }

    /// Where it is to be, which is where it is unless the program says something else.
    fn at(&self, shown: Option<&Shown>) -> Option<(i32, i32)> {
        self.place.or(shown.map(|shown| (shown.rect.x as i32, shown.rect.y as i32)))
    }
}

/// Whether a display waits for a late picture at any time, as far as a program can be told.
fn can_vary(offer: &Offer) -> bool {
    offer.vary != Vary::Off && offer.can_vary != Some(false)
}

/// What the settings call it.
fn turn(transform: Transform) -> Option<Turn> {
    Some(match transform {
        Transform::Normal => Turn::Normal,
        Transform::_90 => Turn::Quarter,
        Transform::_180 => Turn::Half,
        Transform::_270 => Turn::ThreeQuarters,
        Transform::Flipped => Turn::Flipped,
        Transform::Flipped90 => Turn::FlippedQuarter,
        Transform::Flipped180 => Turn::FlippedHalf,
        Transform::Flipped270 => Turn::FlippedThreeQuarters,
        _ => return None,
    })
}

/// As `wl_output` has it.
fn described(offer: &Offer) -> String {
    let or_unknown = |text: &str| if text.is_empty() { "Unknown".to_string() } else { text.into() };
    format!("{} - {} - {}", or_unknown(&offer.identity.maker), or_unknown(&offer.identity.model), offer.name)
}

impl Head {
    /// Says all that stays, and nothing of what can change.
    fn new(manager: &ZwlrOutputManagerV1, client: &Client, display: &DisplayHandle, offer: &Offer) -> Option<Self> {
        let object = client.create_resource::<_, _, State>(display, manager.version(), Of(offer.id)).ok()?;
        manager.head(&object);
        object.name(offer.name.clone());
        object.description(described(offer));
        let (width, height) = offer.millimetres;
        if width > 0 && height > 0 {
            object.physical_size(width, height);
        }
        if object.version() >= zwlr_output_head_v1::EVT_MAKE_SINCE {
            let said = |text: &String| Some(text.clone()).filter(|text| !text.is_empty());
            said(&offer.identity.maker).into_iter().for_each(|text| object.make(text));
            said(&offer.identity.model).into_iter().for_each(|text| object.model(text));
            said(&offer.identity.serial).into_iter().for_each(|text| object.serial_number(text));
        }
        let nothing = Offer { modes: Vec::new(), mode: None, ..offer.clone() };
        Some(Self { object, offer: nothing, shown: None, modes: Vec::new() })
    }

    /// Whether it is the same monitor, so that only what can change can be different.
    fn is_of(&self, offer: &Offer) -> bool {
        let whole = |offer: &Offer| (offer.id, offer.name.clone(), offer.identity.clone(), offer.millimetres);
        whole(&self.offer) == whole(offer)
    }

    /// Says what is different from what it said before.
    fn tell(&mut self, client: &Client, display: &DisplayHandle, offer: &Offer, shown: Option<Shown>, fresh: bool) {
        // The program has let go of it, and wants to hear no more.
        if !self.object.is_alive() {
            return;
        }
        let gone = self.modes.extract_if(.., |(mode, _)| !offer.modes.contains(mode));
        gone.for_each(|(_, object)| object.finished());
        for mode in &offer.modes {
            if self.modes.iter().any(|(known, _)| known == mode) {
                continue;
            }
            let version = self.object.version();
            let made = client.create_resource::<_, _, State>(display, version, Mode(offer.id, *mode));
            let Ok(object) = made else { return };
            self.object.mode(&object);
            object.size(mode.size.0, mode.size.1);
            object.refresh(mode.refresh);
            if mode.preferred {
                object.preferred();
            }
            self.modes.push((*mode, object));
        }
        let was = self.shown;
        if fresh || was.is_some() != shown.is_some() {
            self.object.enabled(shown.is_some().into());
        }
        if let Some(now) = shown {
            let mode = |offer: &Offer| offer.mode.and_then(|at| offer.modes.get(at)).copied();
            if was.is_none() || mode(&self.offer) != mode(offer) {
                let object = self.modes.iter().find(|(known, _)| Some(*known) == mode(offer)).map(|(_, object)| object);
                object.filter(|object| object.is_alive()).into_iter().for_each(|mode| self.object.current_mode(mode));
            }
            if was.is_none_or(|was| was.rect != now.rect) {
                self.object.position(now.rect.x as i32, now.rect.y as i32);
            }
            if was.is_none_or(|was| was.transform != now.transform) {
                self.object.transform(now.transform.into());
            }
            if was.is_none_or(|was| was.scale != now.scale) {
                self.object.scale(now.scale);
            }
            if self.object.version() >= zwlr_output_head_v1::EVT_ADAPTIVE_SYNC_SINCE
                && (was.is_none() || can_vary(&self.offer) != can_vary(offer))
            {
                let state = if can_vary(offer) { AdaptiveSyncState::Enabled } else { AdaptiveSyncState::Disabled };
                self.object.adaptive_sync(state);
            }
        }
        (self.offer, self.shown) = (offer.clone(), shown);
    }

    fn end(self) {
        self.modes.into_iter().for_each(|(_, mode)| mode.finished());
        self.object.finished();
    }
}

impl Manager {
    fn tell(&mut self, display: &DisplayHandle, offers: &[(Offer, Option<Shown>)], serial: u32) {
        let gone = self.heads.extract_if(.., |head| !offers.iter().any(|(offer, _)| head.is_of(offer)));
        gone.for_each(Head::end);
        for (offer, shown) in offers {
            let known = self.heads.iter_mut().find(|head| head.is_of(offer));
            if let Some(head) = known {
                head.tell(&self.client, display, offer, *shown, false);
            } else if let Some(mut head) = Head::new(&self.object, &self.client, display, offer) {
                head.tell(&self.client, display, offer, *shown, true);
                self.heads.push(head);
            }
        }
        self.object.done(serial);
    }
}

impl State {
    /// Tells the programs that follow the displays what is different.
    pub(crate) fn tell_managers(&mut self) {
        let offers = self.offers();
        let displays = &mut self.protocols.displays;
        displays.serial = displays.serial.wrapping_add(1);
        displays.managers.iter_mut().for_each(|manager| manager.tell(&self.display, &offers, displays.serial));
    }

    /// The records that a program's set comes to, one for each monitor. None when it cannot be had.
    fn records_of(&self, wanted: &[Wanted]) -> Option<Vec<Display>> {
        let offers = self.offers();
        let both = offers.iter().filter_map(|(offer, shown)| {
            Some((wanted.iter().find(|wanted| wanted.id == offer.id)?, offer, shown.as_ref()))
        });
        let both: Vec<_> = both.collect();
        let on = || both.iter().filter(|(wanted, ..)| wanted.on);
        let primary = self.desktop.layout().primary_output();
        let primary = on().find(|(wanted, ..)| Some(wanted.id) == primary).or_else(|| on().next());
        let records = both.iter().zip(self.records_for(&offers)).map(|((wanted, offer, shown), record)| {
            // Two in one place show the same.
            let mirrors = primary.is_some_and(|(primary, _, there)| {
                primary.id != wanted.id && primary.at(*there).is_some_and(|at| wanted.at(*shown) == Some(at))
            });
            wanted.onto(record, offer, *shown, mirrors)
        });
        records.collect()
    }

    /// Has the displays as a program wants them, or only asks whether that can be.
    fn use_set(&mut self, object: &ZwlrOutputConfigurationV1, test: bool) {
        use zwlr_output_configuration_v1::Error;
        let offers = self.offers();
        let displays = &mut self.protocols.displays;
        let now = displays.serial;
        let Some(set) = displays.set(object) else { return };
        if std::mem::replace(&mut set.used, true) {
            return object.post_error(Error::AlreadyUsed, "it was applied or tested before");
        }
        if set.serial != now {
            return object.cancelled();
        }
        let wanted = std::mem::take(&mut set.heads);
        if offers.iter().any(|(offer, _)| !wanted.iter().any(|wanted| wanted.id == offer.id)) {
            return object.post_error(Error::UnconfiguredHead, "it says nothing of one of the displays");
        }
        let Some(records) = self.records_of(&wanted) else { return object.failed() };
        let object = object.clone();
        self.try_displays(records, test, move |_, result| match result {
            Ok(()) => object.succeeded(),
            Err(why) => {
                tracing::debug!(%why, "a program's displays are refused");
                object.failed();
            }
        });
    }
}

struct Global(Box<dyn Fn(&Client) -> bool + Send + Sync>);

impl GlobalDispatch2<ZwlrOutputManagerV1, State> for Global {
    fn bind(
        &self,
        state: &mut State,
        display: &DisplayHandle,
        client: &Client,
        resource: New<ZwlrOutputManagerV1>,
        init: &mut DataInit<'_, State>,
    ) {
        let mut manager = Manager { object: init.init(resource, Managing), client: client.clone(), heads: Vec::new() };
        let offers = state.offers();
        let displays = &mut state.protocols.displays;
        manager.tell(display, &offers, displays.serial);
        displays.managers.push(manager);
    }

    fn can_view(&self, client: &Client) -> bool {
        (self.0)(client)
    }
}

struct Managing;

impl Dispatch2<ZwlrOutputManagerV1, State> for Managing {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        manager: &ZwlrOutputManagerV1,
        request: zwlr_output_manager_v1::Request,
        _: &DisplayHandle,
        init: &mut DataInit<'_, State>,
    ) {
        use zwlr_output_manager_v1::Request;
        match request {
            Request::CreateConfiguration { id, serial } => {
                let object = init.init(id, Setting);
                state.protocols.displays.sets.push(Set { object, serial, used: false, heads: Vec::new() });
            }
            Request::Stop => {
                manager.finished();
            }
            _ => {}
        }
    }

    fn destroyed(&self, state: &mut State, _: ClientId, manager: &ZwlrOutputManagerV1) {
        state.protocols.displays.managers.retain(|known| known.object != *manager);
    }
}

/// Which monitor a head or a mode is of.
struct Of(OutputId);

impl Dispatch2<ZwlrOutputHeadV1, State> for Of {
    fn request(
        &self,
        _: &mut State,
        _: &Client,
        _: &ZwlrOutputHeadV1,
        _: zwlr_output_head_v1::Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, State>,
    ) {
    }
}

/// A mode, with what it is, since its monitor can be gone when a program names it.
struct Mode(OutputId, OfferedMode);

impl Dispatch2<ZwlrOutputModeV1, State> for Mode {
    fn request(
        &self,
        _: &mut State,
        _: &Client,
        _: &ZwlrOutputModeV1,
        _: zwlr_output_mode_v1::Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, State>,
    ) {
    }
}

struct Setting;

impl Dispatch2<ZwlrOutputConfigurationV1, State> for Setting {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        object: &ZwlrOutputConfigurationV1,
        request: zwlr_output_configuration_v1::Request,
        _: &DisplayHandle,
        init: &mut DataInit<'_, State>,
    ) {
        use zwlr_output_configuration_v1::{Error, Request};
        let (head, new) = match request {
            Request::EnableHead { id, head } => (head, Some(id)),
            Request::DisableHead { head } => (head, None),
            Request::Apply => return state.use_set(object, false),
            Request::Test => return state.use_set(object, true),
            _ => return,
        };
        let Some(&Of(id)) = head.data::<Of>() else { return };
        let on = new.is_some();
        if let Some(new) = new {
            init.init(new, OfSet(object.clone(), id));
        }
        let Some(set) = state.protocols.displays.set(object) else { return };
        if set.used {
            object.post_error(Error::AlreadyUsed, "it was applied or tested before");
        } else if set.heads.iter().any(|wanted| wanted.id == id) {
            object.post_error(Error::AlreadyConfiguredHead, "it says two things of one display");
        } else {
            set.heads.push(Wanted::new(id, on));
        }
    }

    fn destroyed(&self, state: &mut State, _: ClientId, object: &ZwlrOutputConfigurationV1) {
        state.protocols.displays.sets.retain(|set| set.object != *object);
    }
}

/// A display in a program's set.
struct OfSet(ZwlrOutputConfigurationV1, OutputId);

/// Notes something that can be said once.
fn once<T>(object: &ZwlrOutputConfigurationHeadV1, place: &mut Option<T>, value: T) {
    if place.replace(value).is_some() {
        object.post_error(zwlr_output_configuration_head_v1::Error::AlreadySet, "it was said before");
    }
}

impl Dispatch2<ZwlrOutputConfigurationHeadV1, State> for OfSet {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        object: &ZwlrOutputConfigurationHeadV1,
        request: zwlr_output_configuration_head_v1::Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, State>,
    ) {
        use zwlr_output_configuration_head_v1::{Error, Request};
        let Self(set, id) = self;
        let set = state.protocols.displays.set(set);
        let Some(wanted) = set.and_then(|set| set.heads.iter_mut().find(|wanted| wanted.id == *id)) else { return };
        match request {
            Request::SetMode { mode } => match mode.data::<Mode>() {
                Some(Mode(of, mode)) if of == id => once(object, &mut wanted.mode, (mode.size, Some(mode.refresh))),
                _ => object.post_error(Error::InvalidMode, "the mode is another display's"),
            },
            Request::SetCustomMode { width, height, refresh } => {
                if width <= 0 || height <= 0 || refresh < 0 {
                    return object.post_error(Error::InvalidCustomMode, "no display has such a mode");
                }
                once(object, &mut wanted.mode, ((width, height), Some(refresh).filter(|rate| *rate > 0)));
            }
            Request::SetPosition { x, y } => once(object, &mut wanted.place, (x, y)),
            Request::SetTransform { transform: WEnum::Value(turned) } => once(object, &mut wanted.turned, turned),
            Request::SetTransform { .. } => object.post_error(Error::InvalidTransform, "there is no such transform"),
            Request::SetScale { scale } if scale > 0. => once(object, &mut wanted.scale, scale),
            Request::SetScale { .. } => object.post_error(Error::InvalidScale, "a scale is more than 0"),
            Request::SetAdaptiveSync { state: WEnum::Value(state) } => {
                once(object, &mut wanted.varies, state == AdaptiveSyncState::Enabled);
            }
            Request::SetAdaptiveSync { .. } => {
                object.post_error(Error::InvalidAdaptiveSyncState, "there is no such state");
            }
            _ => {}
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use dwerg_layout::Rect;

    use super::*;
    use crate::output::Identity;

    #[test]
    fn what_a_program_says_as_it_was_told_is_not_written() {
        let mode = OfferedMode { size: (1920, 1080), refresh: 59_940, preferred: true };
        let id = OutputId::new(1).unwrap();
        let offer = Offer {
            id,
            name: "DP-1".into(),
            identity: Identity::default(),
            builtin: false,
            millimetres: (0, 0),
            modes: vec![mode, OfferedMode { refresh: 60_000, ..mode }],
            mode: Some(0),
            can_vary: None,
            vary: Vary::Games,
        };
        // As `wl_fixed` has it.
        let (exact, told) = (4. / 3., 341. / 256.);
        let shown = Shown { scale: exact, rect: Rect::new(10., 20., 1440., 810.), transform: Transform::_180.into() };
        let told = Wanted {
            mode: Some((mode.size, Some(mode.refresh))),
            place: Some((10, 20)),
            turned: Some(Transform::_180),
            scale: Some(told),
            varies: Some(true),
            ..Wanted::new(id, true)
        };
        let record = |wanted: &Wanted| wanted.onto(Display::default(), &offer, Some(&shown), false).unwrap();
        let stays = Display { r#use: Some(Use::Extend), place: Some(Place(10, 20)), ..Display::default() };
        assert_eq!(record(&told), stays);
        // The mode without a rate is the one it has.
        assert_eq!(record(&Wanted { mode: Some((mode.size, None)), ..told }), stays);
        let other = Wanted {
            mode: Some((mode.size, Some(60_000))),
            scale: Some(1.5),
            varies: Some(false),
            turned: Some(Transform::Normal),
            ..Wanted::new(id, true)
        };
        let size = Size { width: 1920, height: 1080 };
        let (transform, vrr) = (Some(Turn::Normal), Some(Vary::Off));
        let changed = Display { mode: Some(size), rate: Some(60.), scale: Some(1.5), transform, vrr, ..stays };
        assert_eq!(record(&other), changed);
    }
}
