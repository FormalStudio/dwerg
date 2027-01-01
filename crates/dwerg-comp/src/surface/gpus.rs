//! On which GPUs a picture is. That of a surface is on the GPU of its own output, seen or not, and on each other one that shows
//! it. There it comes with the first frame that needs it, and goes some time after the last one.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

use dwerg_anim::Time;
use dwerg_layout::OutputId;
use dwerg_render::{DeviceId, Error, Picture};
use dwerg_scene::{ContentId, Frame, Paint};
use smithay::{
    backend::{
        allocator::{Buffer as _, Fourcc, format::has_alpha},
        renderer::{ExportMem as _, ImportMem as _, Renderer as _, Texture as _, utils::with_renderer_surface_state},
    },
    reexports::wayland_server::protocol::{wl_buffer::WlBuffer, wl_surface::WlSurface},
    utils::Rectangle,
    wayland::dmabuf::get_dmabuf,
};

use super::{across, shown, upload::Order, ways::readable};
use crate::State;

/// How long a picture stays on a GPU that shows it no more. A window that is carried over a border comes back in less.
const KEEP: Duration = Duration::from_secs(10);

/// How long after a client has let go of a buffer nothing here has it any more either.
const GONE: Duration = Duration::from_secs(1);

/// Pictures on GPUs that are not their own.
#[derive(Default)]
pub(crate) struct Guests {
    all: BTreeMap<(DeviceId, ContentId), Guest>,
    /// Whether there was a second GPU. The windows of one that is closed get to the last one later than that.
    several: bool,
    /// The thread is about to be told that buffers are gone.
    is_told: bool,
}

struct Guest {
    /// The displays whose last frame had it.
    on: BTreeSet<OutputId>,
    /// Since when that is none.
    since: Time,
}

impl Guests {
    pub(super) fn forget(&mut self, content: ContentId) {
        self.all.retain(|(_, guest), _| *guest != content);
    }

    /// Says whether one of them is on no display any more.
    fn note(&mut self, output: OutputId, device: Option<DeviceId>, shown: &BTreeSet<ContentId>, now: Time) -> bool {
        let mut left = false;
        for ((on, content), guest) in &mut self.all {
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
    pub(super) fn home_gpu(&self, root: &WlSurface) -> Option<DeviceId> {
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
        let Some(device) = self.outputs.info(frame.output).map(|info| info.device) else { return };
        if let Some((shown, _)) = self.bring_onto(device, frame) {
            self.note_guests(frame.output, Some(device), &shown);
        }
    }

    /// The same for a picture that no display shows, which another program takes or which is looked at here.
    pub(crate) fn bring_for_reading(&mut self, device: DeviceId, frame: &Frame) {
        if let Some((_, true)) = self.bring_onto(device, frame) {
            self.at(self.now() + KEEP, Self::send_guests_off);
        }
    }

    /// Says what the frame shows, and whether a picture has come as a guest. None on a machine that has had one GPU only.
    fn bring_onto(&mut self, device: DeviceId, frame: &Frame) -> Option<(BTreeSet<ContentId>, bool)> {
        self.surfaces.guests.several |= self.backend.devices().len() > 1;
        if !self.surfaces.guests.several {
            return None;
        }
        let mut came = false;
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
                None => self.bring_kept(device, *content).or_else(|| self.read_over(device, *content)),
            };
            let Some((picture, renderer)) = picture.zip(self.backend.renderer(device)) else { continue };
            renderer.set_picture(*content, picture);
            if of_tree.is_none_or(|(root, _)| self.home_gpu(&root) != Some(device)) {
                let guest = Guest { on: BTreeSet::new(), since: self.now() };
                self.surfaces.guests.all.insert((device, *content), guest);
                came = true;
            }
        }
        Some((shown, came))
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
                self.surfaces.guests.all.remove(&(device, content));
            } else if renderer.is_some_and(|renderer| renderer.picture(content).is_some()) {
                stays = true;
                let guest = || Guest { on: BTreeSet::new(), since: now };
                self.surfaces.guests.all.entry((device, content)).or_insert_with(guest);
            }
        }
        if stays {
            self.at(now + KEEP, Self::send_guests_off);
        }
    }

    fn send_guests_off(&mut self) {
        let now = self.now();
        let is_over = |_: &_, guest: &mut Guest| guest.on.is_empty() && now >= guest.since + KEEP;
        let over: Vec<_> = self.surfaces.guests.all.extract_if(.., is_over).map(|(key, _)| key).collect();
        let is_any = !over.is_empty();
        for (device, content) in over {
            if let Some(renderer) = self.backend.renderer(device) {
                renderer.remove_picture(content);
            }
            if let Some((_, surface)) = self.surfaces.of_content(content) {
                across::leave(&surface, device);
            }
        }
        if is_any && let Some(thread) = &self.surfaces.uploads.thread {
            thread.push(Order::Clean);
        }
    }

    /// A buffer goes, or a surface that may have the last one. The thread keeps the memory of what it copied until it looks
    /// again, which without another picture it would not do.
    pub(super) fn buffers_go(&mut self) {
        if self.surfaces.guests.several && !self.surfaces.guests.is_told {
            self.surfaces.guests.is_told = true;
            self.after(GONE, |state| {
                state.surfaces.guests.is_told = false;
                if let Some(thread) = &state.surfaces.uploads.thread {
                    thread.push(Order::Rest);
                }
            });
        }
    }

    /// A GPU is closed, or gone from the machine, and all pictures that were on it. For the backend.
    pub fn gpu_closed(&mut self, device: DeviceId) {
        self.surfaces.guests.all.retain(|(on, _), _| *on != device);
        self.forget_papers_on(device);
        self.end_context(device);
        for shown in self.surfaces.trees.iter().flat_map(|tree| &tree.surfaces) {
            across::leave(&shown.surface, device);
        }
    }

    /// The GPU that what a surface shows was drawn on. None when that is not known, as of ordinary memory.
    pub(crate) fn drawn_on(&self, surface: &WlSurface) -> Option<DeviceId> {
        let buffer = with_renderer_surface_state(surface, |state| state.buffer().map(|it| WlBuffer::clone(it)));
        self.maker(&buffer.flatten()?)
    }

    /// The GPU that a client's buffer was drawn on, if it is open: the one that the client was told to draw on, or the first.
    pub(super) fn maker(&self, buffer: &WlBuffer) -> Option<DeviceId> {
        let node = get_dmabuf(buffer).ok()?.node().map(|node| node.dev_id());
        let own = self.backend.gpus().into_iter().find(|gpu| Some(gpu.node) == node).map(|gpu| gpu.device);
        let devices = self.backend.devices();
        own.filter(|own| devices.contains(own)).or_else(|| if node.is_none() { devices.first().copied() } else { None })
    }

    /// What a surface shows, on a GPU. A buffer that another one can read is never drawn from as it is, for it may be read
    /// wrongly without an error.
    pub(super) fn picture_on(&mut self, device: DeviceId, surface: &WlSurface) -> Option<Picture> {
        if let Some(texture) = self.taken_over(surface, device) {
            let context = self.backend.renderer(device)?.context();
            let picture = with_renderer_surface_state(surface, |state| shown(state, texture, context)).flatten();
            return picture.map(|picture| Picture { buffer: None, ..picture });
        }
        let buffer =
            with_renderer_surface_state(surface, |state| state.buffer().map(|it| WlBuffer::clone(it))).flatten();
        let maker = buffer.and_then(|buffer| self.maker(&buffer)).filter(|maker| *maker != device);
        if maker.is_none()
            && let Some(own) = self.read_on(device, surface)
        {
            return Some(own);
        }
        let mut others = self.others_to_read(device);
        others.sort_by_key(|other| Some(*other) != maker);
        let read = others.into_iter().find_map(|other| Some((other, self.read_on(other, surface)?)));
        let Some((other, picture)) = read else { return maker.and_then(|_| self.read_on(device, surface)) };
        let buffer = picture.buffer.clone();
        let copy = self.copy_across(other, device, picture)?;
        buffer.into_iter().for_each(|buffer| across::note(surface, device, &buffer));
        Some(copy)
    }

    /// The GPUs from which this one can have a picture. None hangs, for it would be waited for.
    fn others_to_read(&mut self, to: DeviceId) -> Vec<DeviceId> {
        let mut others = self.backend.devices();
        let uploads = &self.surfaces.uploads;
        others.retain(|other| *other != to && !uploads.is_hung(*other) && !uploads.is_hung(to));
        others
    }

    /// A picture that no client has any more, or never had, from the GPU that has it.
    fn read_over(&mut self, to: DeviceId, content: ContentId) -> Option<Picture> {
        let from = self.others_to_read(to).into_iter().find_map(|device| {
            let picture = self.backend.renderer(device)?.picture(content)?.clone();
            Some((device, picture))
        });
        let (from, picture) = from?;
        self.copy_across(from, to, picture)
    }

    /// Takes a picture from one GPU to another through ordinary memory. The first one is waited for.
    fn copy_across(&mut self, from: DeviceId, to: DeviceId, picture: Picture) -> Option<Picture> {
        let (began, size) = (Instant::now(), picture.texture.size());
        let faults = self.surfaces.faults;
        let gles = self.backend.renderer(from)?.gles();
        let dmabuf = picture.buffer.as_ref().and_then(|buffer| get_dmabuf(buffer).ok().cloned());
        let is_sampled = dmabuf.as_ref().is_some_and(|dmabuf| faults.is_sampled(gles, from, dmabuf));
        let source = readable(gles, &picture.texture, is_sampled).map_err(|error| Error::Device(error.to_string()));
        let read = source.and_then(|source| {
            let mapping = gles.copy_texture(&source, Rectangle::from_size(size), Fourcc::Abgr8888)?;
            Ok((gles.map_texture(&mapping)?.to_vec(), source.is_y_inverted()))
        });
        let there = read.and_then(|(pixels, is_turned)| {
            let gles = self.backend.renderer(to).ok_or_else(|| Error::Device("it is gone".into()))?.gles();
            // What a client leaves in the fourth byte of such a buffer is not to be seen through.
            let is_opaque = picture.texture.format().is_some_and(|format| !has_alpha(format));
            let format = if is_opaque { Fourcc::Xbgr8888 } else { Fourcc::Abgr8888 };
            let texture = gles.import_memory(&pixels, format, size, is_turned)?;
            // Nothing here reads the client's buffer.
            Ok(Picture { texture, context: gles.context_id(), buffer: None, ..picture })
        });
        let format = dmabuf.map(|dmabuf| dmabuf.format());
        tracing::trace!(?from, ?to, ?size, took = ?began.elapsed(), "a picture was taken over on the main thread");
        there.inspect_err(|error| tracing::warn!(%error, ?from, ?to, ?format, "a picture could not be taken over")).ok()
    }
}
