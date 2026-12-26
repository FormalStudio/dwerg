//! `dwerg_share_v1`: what the portal shows an app of the session, after the user has said so. The list of what is shared is
//! here, and so is its end. A share that is not in the list gives no picture, whatever the portal does.

use std::time::Duration;

use dwerg_layout::{OutputId, WindowId};
use dwerg_protocol::{
    server::dwerg_desktop_v1::{Answer, DwergDesktopV1, ShareKind, SharePurpose},
    share::server::{
        dwerg_share_manager_v1::{self, DwergShareManagerV1},
        dwerg_share_v1::{self, DwergShareV1, Error, Kind, Purpose, Refusal},
    },
};
use smithay::{
    reexports::{
        wayland_protocols::ext::image_capture_source::v1::server::ext_image_capture_source_v1::ExtImageCaptureSourceV1,
        wayland_server::{Client, DataInit, DisplayHandle, New, Resource, WEnum, backend::ClientId},
    },
    wayland::{
        Dispatch2, GlobalDispatch2,
        image_capture_source::{ImageCaptureSource, ImageCaptureSourceData},
    },
};

use super::Of;
use crate::{
    State,
    access::{Access, Restricted},
    output::Identity,
};

/// How long a display can be away. One that is switched to another computer and back, or changes its cable, is.
const AWAY: Duration = Duration::from_secs(10);

/// How long the portal has for a picture that was granted, with what it asks for again when there was none.
const TAKING: Duration = Duration::from_secs(10);

/// How many things one share can be of.
const MOST: usize = 16;

/// Everything that is shared or asked for.
pub(super) struct Shares {
    all: Vec<Share>,
    last: u32,
}

impl Shares {
    pub fn new(display: &DisplayHandle, access: &Access) -> Self {
        display.create_global::<State, DwergShareManagerV1, _>(1, Global(Box::new(access.filter(Restricted::Share))));
        Self { all: Vec::new(), last: 0 }
    }

    fn get(&mut self, number: u32) -> Option<&mut Share> {
        self.all.iter_mut().find(|share| share.number == number)
    }

    fn of(&mut self, object: &DwergShareV1) -> Option<&mut Share> {
        self.all.iter_mut().find(|share| share.object == *object)
    }
}

/// The share that a source is from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct From(u32);

struct Share {
    number: u32,
    object: DwergShareV1,
    app_id: String,
    kinds: Kind,
    several: bool,
    /// What it was asked for.
    purpose: Option<Purpose>,
    restores: Vec<Restore>,
    /// What was chosen so far, or what it is of once it is granted.
    of: Vec<Part>,
    /// The piece of the one display, in its pixels.
    area: Option<[i32; 4]>,
    is_granted: bool,
}

/// What the app was allowed before.
enum Restore {
    Display(Identity),
    Window { identifier: String, app_id: String, title: String },
}

struct Part {
    of: Of,
    is: Is,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Is {
    There,
    /// The number tells one time from another.
    Away(u32),
    Gone,
    /// The one picture there was of it has been given.
    Taken,
}

impl Share {
    /// Notes that the user has chosen something.
    fn choose(&mut self, of: Of) {
        if !self.several {
            self.of.clear();
        }
        if self.of.len() < MOST && self.of.iter().all(|part| part.of != of) {
            self.of.push(Part { of, is: Is::There });
        }
    }
}

impl State {
    /// What a source from a share is of, as long as that is there and shared.
    pub(super) fn shared(&self, source: &ImageCaptureSource) -> Option<Of> {
        let From(number) = *source.user_data().get::<From>()?;
        let of = *source.user_data().get::<Of>()?;
        let share = self.protocols.shares.all.iter().find(|share| share.number == number && share.is_granted)?;
        share.of.iter().any(|part| part.of == of && part.is == Is::There).then_some(of)
    }

    /// Whether a share gives one picture of each thing and no more.
    pub(super) fn gives_one(&self, From(number): From) -> bool {
        self.protocols.shares.all.iter().any(|share| share.number == number && share.purpose != Some(Purpose::Cast))
    }

    /// Whether a picture of this may go to the portal still. Its streams end with it, but there can be more than one.
    pub(super) fn may_give(&self, From(number): From, of: Of) -> bool {
        let share = self.protocols.shares.all.iter().find(|share| share.number == number);
        share.is_some_and(|share| share.of.iter().any(|part| part.of == of && part.is == Is::There))
    }

    /// The portal has the one picture of this.
    pub(super) fn given(&mut self, From(number): From, of: Of) {
        let share = self.protocols.shares.get(number);
        for part in share.into_iter().flat_map(|share| &mut share.of).filter(|part| part.of == of) {
            part.is = Is::Taken;
        }
    }

    /// Tells the shell what the user is asked.
    pub(crate) fn send_share_question(&self, to: &DwergDesktopV1, serial: u32, number: u32) {
        let Some(share) = self.protocols.shares.all.iter().find(|share| share.number == number) else { return };
        let purpose = match share.purpose {
            Some(Purpose::Area) => SharePurpose::Area,
            Some(Purpose::Colour) => SharePurpose::Colour,
            _ => SharePurpose::Cast,
        };
        let mut kinds = ShareKind::empty();
        kinds.set(ShareKind::Display, share.kinds.contains(Kind::Display));
        kinds.set(ShareKind::Window, share.kinds.contains(Kind::Window));
        to.share_question(serial, share.app_id.clone(), purpose, kinds, share.several.into());
    }

    /// Tells a shell that has just come what is shared.
    pub(crate) fn send_shares(&self, to: &DwergDesktopV1) {
        let casts = self.protocols.shares.all.iter().filter(|share| share.is_cast());
        casts.for_each(|share| to.share(share.number, share.app_id.clone()));
    }

    pub(crate) fn has_share(&self, number: u32) -> bool {
        self.protocols.shares.all.iter().any(|share| share.number == number)
    }

    /// What the shell chose is not chosen any more: it has gone before the answer, and the next one asks anew.
    pub(crate) fn forget_chosen(&mut self) {
        for share in self.protocols.shares.all.iter_mut().filter(|share| !share.is_granted) {
            (share.of, share.area) = (Vec::new(), None);
        }
    }

    /// The user has marked something in the open question.
    pub(crate) fn choose_to_share(&mut self, serial: u32, of: Of) {
        let kind = match of {
            Of::Output(output) if self.outputs.info(output).is_some() => Kind::Display,
            Of::Window(window) if self.is_listed(window) => Kind::Window,
            _ => return,
        };
        let share = self.question_of_share(serial).and_then(|number| self.protocols.shares.get(number));
        if let Some(share) = share.filter(|share| share.purpose == Some(Purpose::Cast) && share.kinds.contains(kind)) {
            share.choose(of);
        }
    }

    /// The same for a piece of a display, in its logical pixels.
    pub(crate) fn choose_area(&mut self, serial: u32, output: OutputId, [x, y, width, height]: [f64; 4]) {
        let Some(info) = self.outputs.info(output) else { return };
        let ((wide, high), scale) = (info.size, info.scale);
        let share = self.question_of_share(serial).and_then(|number| self.protocols.shares.get(number));
        let Some(share) = share.filter(|share| matches!(share.purpose, Some(Purpose::Area | Purpose::Colour))) else {
            return;
        };
        // A pixel of which a hundredth is marked is only there by the numbers of the protocol, which count 256ths.
        let first = |at: f64| (at * scale + 0.01).floor() as i32;
        let last = |at: f64| (at * scale - 0.01).ceil() as i32;
        let (left, top, right, bottom) = (first(x), first(y), last(x + width), last(y + height));
        let (left, top) = (left.clamp(0, wide - 1), top.clamp(0, high - 1));
        let area = if share.purpose == Some(Purpose::Colour) {
            [left, top, 1, 1]
        } else {
            [left, top, right.clamp(left + 1, wide) - left, bottom.clamp(top + 1, high) - top]
        };
        share.choose(Of::Output(output));
        share.area = Some(area);
    }

    /// The user has answered the question of a share.
    pub(crate) fn share_answered(&mut self, number: u32, answer: Answer) {
        match answer {
            Answer::Allow => self.grant_share(number),
            _ => self.refuse_share(number, Refusal::User),
        }
    }

    fn refuse_share(&mut self, number: u32, why: Refusal) {
        let refused = self.protocols.shares.all.extract_if(.., |share| share.number == number);
        refused.for_each(|share| share.object.refused(why));
    }

    /// Something can have gone while the question was open. Then all of it is asked for again by the app.
    fn grant_share(&mut self, number: u32) {
        let Some(at) = self.protocols.shares.all.iter().position(|share| share.number == number) else { return };
        let share = &self.protocols.shares.all[at];
        let is_there = |part: &Part| match part.of {
            Of::Output(output) => self.outputs.info(output).is_some(),
            Of::Window(window) => self.is_listed(window),
        };
        if share.of.is_empty() || !share.of.iter().all(is_there) {
            return self.refuse_share(number, Refusal::Impossible);
        }
        for (index, part) in (0..).zip(&share.of) {
            match part.of {
                Of::Output(output) => {
                    let (Some(info), Some(rect)) = (self.outputs.info(output), self.outputs.rect(output)) else {
                        continue;
                    };
                    let Identity { maker, model, serial, connector } = info.identity.clone();
                    let [x, y, width, height] = [rect.x, rect.y, rect.width, rect.height].map(|at| at as i32);
                    share.object.display(index, maker, model, serial, connector, x, y, width, height);
                }
                Of::Window(window) => {
                    let info = self.xdg.info(window);
                    let size = self.window_geometry(window).unwrap_or_default();
                    let identifier = self.identifier(window).unwrap_or_default();
                    let [width, height] = [size.width, size.height].map(|side| side as i32);
                    share.object.window(index, identifier, info.app_id, info.title, width, height);
                }
            }
        }
        if let Some([x, y, width, height]) = share.area {
            share.object.area(x, y, width, height);
        }
        share.object.granted();
        let app_id = share.app_id.clone();
        let share = &mut self.protocols.shares.all[at];
        share.is_granted = true;
        if share.is_cast() {
            self.shell_desktops().for_each(|to| to.share(number, app_id.clone()));
        } else {
            self.after(TAKING, move |state| state.end_share(number));
        }
    }

    /// Ends a share. The pictures end first, and then the portal hears of it.
    pub(crate) fn end_share(&mut self, number: u32) {
        if let Some(share) = self.take_share(|share| share.number == number) {
            share.object.ended();
        }
    }

    fn take_share(&mut self, is: impl Fn(&Share) -> bool) -> Option<Share> {
        let all = &mut self.protocols.shares.all;
        let share = all.iter().position(is).map(|at| all.remove(at))?;
        self.end_shared(From(share.number));
        if share.is_cast() {
            self.shell_desktops().for_each(|to| to.share_gone(share.number));
        }
        Some(share)
    }

    /// Something that can be shared is gone, a display perhaps only for a while.
    pub(super) fn share_lost(&mut self, of: Of) {
        let shares = &mut self.protocols.shares;
        let mut waits = Vec::new();
        for share in shares.all.iter_mut().filter(|share| share.is_granted) {
            for part in share.of.iter_mut().filter(|part| part.of == of && part.is == Is::There) {
                shares.last += 1;
                part.is = Is::Away(shares.last);
                waits.push(shares.last);
            }
        }
        for away in waits {
            match of {
                Of::Window(_) => self.share_gone(away),
                Of::Output(_) => _ = self.after(AWAY, move |state| state.share_gone(away)),
            }
        }
    }

    /// What was away does not come back.
    fn share_gone(&mut self, away: u32) {
        let mut over = None;
        for share in &mut self.protocols.shares.all {
            let Some(index) = share.of.iter().position(|part| part.is == Is::Away(away)) else { continue };
            share.of[index].is = Is::Gone;
            share.object.gone(index as u32);
            over = share.of.iter().all(|part| part.is == Is::Gone).then_some(share.number);
        }
        over.into_iter().for_each(|number| self.end_share(number));
    }

    /// A display is there, new or again. It has the number it had when its monitor is the same.
    pub(crate) fn share_found(&mut self, output: OutputId) {
        for share in &mut self.protocols.shares.all {
            for (index, part) in (0..).zip(&mut share.of) {
                if part.of == Of::Output(output) && matches!(part.is, Is::Away(_)) {
                    part.is = Is::There;
                    share.object.back(index);
                }
            }
        }
    }

    fn is_listed(&self, window: WindowId) -> bool {
        self.desktop.layout().window(window).is_some_and(|window| window.standing.is_listed())
    }

    /// What the app was allowed before, if all of it is there and nothing else could be meant.
    fn restored(&self, share: &Share) -> Option<Vec<Of>> {
        let displays = self
            .desktop
            .layout()
            .outputs()
            .filter_map(|output| Some((output.id, self.outputs.info(output.id)?.identity.clone())));
        let displays: Vec<_> = displays.collect();
        let found = |restore: &Restore| match restore {
            Restore::Display(identity) => {
                share.kinds.contains(Kind::Display).then(|| identity.among(&displays)).flatten().map(Of::Output)
            }
            Restore::Window { identifier, app_id, title } => {
                let is = |id: &WindowId| {
                    let info = self.xdg.info(*id);
                    (&info.app_id, &info.title) == (app_id, title)
                };
                let listed = self.desktop.layout().windows().map(|window| window.id).filter(|id| self.is_listed(*id));
                let listed: Vec<_> = listed.collect();
                let is_same = |id: &&WindowId| {
                    self.identifier(**id).as_ref() == Some(identifier) && self.xdg.info(**id).app_id == *app_id
                };
                let same = listed.iter().find(is_same);
                let mut alike = listed.iter().filter(|id| is(id));
                let window = same.or_else(|| alike.next().filter(|_| alike.next().is_none()));
                window.filter(|_| share.kinds.contains(Kind::Window)).copied().map(Of::Window)
            }
        };
        let all = share.restores.iter().map(found).collect::<Option<Vec<_>>>()?;
        (!all.is_empty() && (share.several || all.len() == 1)).then_some(all)
    }

    fn ask_to_share(&mut self, object: &DwergShareV1, purpose: Purpose, client: &Client) {
        let Some(at) = self.protocols.shares.all.iter().position(|share| share.object == *object) else { return };
        let share = &self.protocols.shares.all[at];
        let number = share.number;
        if share.purpose.is_some() {
            return object.post_error(Error::AlreadyAsked, "it was asked for before");
        }
        let known = match purpose {
            Purpose::Cast => self.restored(share),
            // It would be of a moment that nobody asked for when it came after the lock.
            Purpose::Picture if self.is_locked() => return self.refuse_share(number, Refusal::Impossible),
            Purpose::Picture => Some(self.desktop.layout().outputs().map(|output| Of::Output(output.id)).collect()),
            _ => None,
        };
        let share = &mut self.protocols.shares.all[at];
        share.purpose = Some(purpose);
        match known {
            Some(all) => {
                share.of = all.into_iter().map(|of| Part { of, is: Is::There }).collect();
                self.grant_share(number);
            }
            None => {
                let app_id = share.app_id.clone();
                if !self.ask_about_share(number, app_id, client) {
                    self.refuse_share(number, Refusal::User);
                }
            }
        }
    }
}

impl Share {
    /// Whether the bar shows it.
    fn is_cast(&self) -> bool {
        self.is_granted && self.purpose == Some(Purpose::Cast)
    }
}

struct Global(Box<dyn Fn(&Client) -> bool + Send + Sync>);

impl GlobalDispatch2<DwergShareManagerV1, State> for Global {
    fn bind(
        &self,
        _: &mut State,
        _: &DisplayHandle,
        _: &Client,
        resource: New<DwergShareManagerV1>,
        init: &mut DataInit<'_, State>,
    ) {
        init.init(resource, Object);
    }

    fn can_view(&self, client: &Client) -> bool {
        (self.0)(client)
    }
}

struct Object;

impl Dispatch2<DwergShareManagerV1, State> for Object {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        _: &DwergShareManagerV1,
        request: dwerg_share_manager_v1::Request,
        _: &DisplayHandle,
        init: &mut DataInit<'_, State>,
    ) {
        if let dwerg_share_manager_v1::Request::CreateShare { id } = request {
            let shares = &mut state.protocols.shares;
            shares.last += 1;
            shares.all.push(Share {
                number: shares.last,
                object: init.init(id, Self),
                app_id: String::new(),
                kinds: Kind::Display | Kind::Window,
                several: false,
                purpose: None,
                restores: Vec::new(),
                of: Vec::new(),
                area: None,
                is_granted: false,
            });
        }
    }
}

impl Dispatch2<DwergShareV1, State> for Object {
    fn request(
        &self,
        state: &mut State,
        client: &Client,
        object: &DwergShareV1,
        request: dwerg_share_v1::Request,
        _: &DisplayHandle,
        init: &mut DataInit<'_, State>,
    ) {
        use dwerg_share_v1::Request;
        let share = state.protocols.shares.of(object);
        match request {
            Request::SetApp { app_id } => share.into_iter().for_each(|share| share.app_id.clone_from(&app_id)),
            Request::SetKinds { kinds, several } => {
                let WEnum::Value(kinds) = kinds else {
                    return object.post_error(Error::InvalidValue, "not a kind of thing to share");
                };
                share.into_iter().for_each(|share| (share.kinds, share.several) = (kinds, several != 0));
            }
            Request::RestoreDisplay { make, model, serial, connector } => {
                let identity = Identity { maker: make, model, serial, connector };
                share.into_iter().for_each(|share| share.restore(Restore::Display(identity.clone())));
            }
            Request::RestoreWindow { identifier, app_id, title } => {
                if let Some(share) = share {
                    share.restore(Restore::Window { identifier, app_id, title });
                }
            }
            Request::Ask { purpose: WEnum::Value(purpose) } => state.ask_to_share(object, purpose, client),
            Request::Ask { .. } => object.post_error(Error::InvalidValue, "not a purpose"),
            Request::GetSource { id, index } => state.source_of(object, id, index as usize, init),
            _ => {}
        }
    }

    fn destroyed(&self, state: &mut State, _: ClientId, object: &DwergShareV1) {
        state.take_share(|share| share.object == *object);
        state.look_at_questions();
    }
}

impl Share {
    /// One too many would have nothing restored, since there can not be so many.
    fn restore(&mut self, what: Restore) {
        if self.restores.len() <= MOST {
            self.restores.push(what);
        }
    }
}

impl State {
    fn source_of(
        &mut self,
        object: &DwergShareV1,
        id: New<ExtImageCaptureSourceV1>,
        index: usize,
        init: &mut DataInit<'_, Self>,
    ) {
        let source = ImageCaptureSource::new();
        source.add_instance(&init.init(id, ImageCaptureSourceData { source: source.clone() }));
        let share = self.protocols.shares.of(object).filter(|share| share.is_granted);
        if let Some((number, of)) = share.and_then(|share| Some((share.number, share.of.get(index)?.of))) {
            source.user_data().insert_if_missing_threadsafe(|| From(number));
            source.user_data().insert_if_missing_threadsafe(|| of);
        }
    }
}
