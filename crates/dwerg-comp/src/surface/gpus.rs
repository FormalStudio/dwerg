//! On which GPUs a picture is. That of a surface is on the GPU of its own output, seen or not, and on each other one that shows
//! it. There it comes with the first frame that needs it, and goes some time after the last one.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use dwerg_anim::Time;
use dwerg_layout::OutputId;
use dwerg_render::{DeviceId, Error, Picture};
use dwerg_scene::{ContentId, Frame, Paint};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{ExportMem as _, ImportMem as _, Renderer as _, Texture as _},
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::Rectangle,
};

use crate::State;

/// How long a picture stays on a GPU that shows it no more. A window that is carried over a border comes back in less.
const KEEP: Duration = Duration::from_secs(10);

/// Pictures on GPUs that are not their own.
#[derive(Default)]
pub(crate) struct Guests(BTreeMap<(DeviceId, ContentId), Guest>);

struct Guest {
    /// The displays whose last frame had it.
    on: BTreeSet<OutputId>,
    /// Since when that is none.
    since: Time,
}

impl Guests {
    pub(super) fn forget(&mut self, content: ContentId) {
        self.0.retain(|(_, guest), _| *guest != content);
    }

    /// Says whether one of them is on no display any more.
    fn note(&mut self, output: OutputId, device: Option<DeviceId>, shown: &BTreeSet<ContentId>, now: Time) -> bool {
        let mut left = false;
        for ((on, content), guest) in &mut self.0 {
            if Some(*on) == device && shown.contains(content) {
                guest.on.insert(output);
            } else if guest.on.remove(&output) && guest.on.is_empty() {
                (guest.since, left) = (now, true);
            }
        }
        left
    }
}

impl State {
    /// The GPU of the output that a tree of surfaces is on.
    fn home_gpu(&self, root: &WlSurface) -> Option<DeviceId> {
        Some(self.outputs.info(self.output_of(root)?)?.device)
    }

    /// The GPUs that are to have a new picture of a surface.
    pub(super) fn gpus_for(&mut self, root: &WlSurface, content: ContentId) -> Vec<DeviceId> {
        let mut all = self.backend.devices();
        if all.len() > 1 {
            let home = self.home_gpu(root).filter(|home| all.contains(home)).or(all.first().copied());
            let has = |state: &mut Self, device| {
                state.backend.renderer(device).is_some_and(|renderer| renderer.picture(content).is_some())
            };
            all.retain(|device| Some(*device) == home || has(self, *device));
        }
        all
    }

    /// Has everything that a frame shows on the GPU that draws it. Called before that.
    pub(crate) fn bring_pictures(&mut self, frame: &Frame) {
        if self.backend.devices().len() < 2 {
            return;
        }
        let Some(device) = self.outputs.info(frame.output).map(|info| info.device) else { return };
        let of = |paint: &Paint| match paint {
            Paint::Picture { id, .. } | Paint::Wallpaper { id, .. } => Some(*id),
            _ => None,
        };
        let shown: BTreeSet<_> = frame.quads.iter().filter_map(|quad| of(&quad.paint)).collect();
        for content in &shown {
            let renderer = self.backend.renderer(device);
            if renderer.is_none_or(|renderer| renderer.picture(*content).is_some()) {
                continue;
            }
            let of_tree = self.surfaces.of_content(*content);
            let picture = match &of_tree {
                Some((_, surface)) => self.picture_on(device, surface),
                None => self.read_over(device, *content),
            };
            let Some((picture, renderer)) = picture.zip(self.backend.renderer(device)) else { continue };
            renderer.set_picture(*content, picture);
            if of_tree.is_none_or(|(root, _)| self.home_gpu(&root) != Some(device)) {
                let guest = Guest { on: BTreeSet::new(), since: self.now() };
                self.surfaces.guests.0.insert((device, *content), guest);
            }
        }
        self.note_guests(frame.output, Some(device), &shown);
    }

    /// Nothing is on this display any more.
    pub(crate) fn guests_leave(&mut self, output: OutputId) {
        self.note_guests(output, None, &BTreeSet::new());
    }

    fn note_guests(&mut self, output: OutputId, device: Option<DeviceId>, shown: &BTreeSet<ContentId>) {
        let now = self.now();
        if self.surfaces.guests.note(output, device, shown, now) {
            self.at(now + KEEP, Self::send_guests_off);
        }
    }

    /// A tree has another output than before, and its pictures stay behind on the GPU of that one.
    pub(super) fn home_moves(&mut self, root: &WlSurface) {
        let (devices, home) = (self.backend.devices(), self.home_gpu(root));
        if devices.len() < 2 {
            return;
        }
        let now = self.now();
        let contents = self.surfaces.contents(root);
        let mut stays = false;
        for (device, content) in devices.into_iter().flat_map(|device| contents.iter().map(move |it| (device, *it))) {
            let renderer = self.backend.renderer(device);
            if Some(device) == home {
                self.surfaces.guests.0.remove(&(device, content));
            } else if renderer.is_some_and(|renderer| renderer.picture(content).is_some()) {
                stays = true;
                let guest = || Guest { on: BTreeSet::new(), since: now };
                self.surfaces.guests.0.entry((device, content)).or_insert_with(guest);
            }
        }
        if stays {
            self.at(now + KEEP, Self::send_guests_off);
        }
    }

    fn send_guests_off(&mut self) {
        let now = self.now();
        let is_over = |_: &_, guest: &mut Guest| guest.on.is_empty() && now >= guest.since + KEEP;
        let over: Vec<_> = self.surfaces.guests.0.extract_if(.., is_over).map(|(key, _)| key).collect();
        for (device, content) in over {
            if let Some(renderer) = self.backend.renderer(device) {
                renderer.remove_picture(content);
            }
        }
    }

    /// A picture that no client has any more, or never had, from the GPU that has it. That one is waited for.
    fn read_over(&mut self, to: DeviceId, content: ContentId) -> Option<Picture> {
        let from = self.backend.devices().into_iter().find_map(|device| {
            let picture = self.backend.renderer(device)?.picture(content)?.clone();
            Some((device, picture))
        });
        let (from, picture) = from?;
        let size = picture.texture.size();
        let gles = self.backend.renderer(from)?.gles();
        let read = gles.copy_texture(&picture.texture, Rectangle::from_size(size), Fourcc::Abgr8888);
        let read = read.and_then(|mapping| gles.map_texture(&mapping).map(<[u8]>::to_vec));
        let there = read.map_err(Error::from).and_then(|pixels| {
            let gles = self.backend.renderer(to).ok_or_else(|| Error::Device("it is gone".into()))?.gles();
            let texture = gles.import_memory(&pixels, Fourcc::Abgr8888, size, picture.texture.is_y_inverted())?;
            Ok(Picture { texture, context: gles.context_id(), ..picture })
        });
        there.inspect_err(|error| tracing::warn!(%error, ?from, ?to, "a picture could not be taken over")).ok()
    }
}
