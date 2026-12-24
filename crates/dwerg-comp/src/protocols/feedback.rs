//! What apps are told about the buffers they can share: which GPU to draw with, and in which layouts. On a machine with
//! two, ordinary apps are offered the integrated one and games the other. Nothing here opens a GPU: what each can read
//! comes from [`Backend::gpus`](crate::backend::Backend::gpus), and what a display's plane takes from
//! [`Backend::scanout`](crate::backend::Backend::scanout).

use std::collections::HashMap;

use dwerg_layout::{Change, OutputId};
use dwerg_render::DeviceId;
use rustix::fs::Dev;
use smithay::{
    backend::{
        allocator::{dmabuf::Dmabuf, format::FormatSet},
        renderer::ImportDma,
    },
    reexports::{
        wayland_protocols::wp::linux_dmabuf::zv1::server::zwp_linux_dmabuf_feedback_v1::TrancheFlags,
        wayland_server::{Client, protocol::wl_surface::WlSurface},
    },
    wayland::{
        compositor::{TraversalAction, with_surface_tree_upward},
        dmabuf::{
            DmabufFeedback, DmabufFeedbackBuilder, DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier,
            SurfaceDmabufFeedbackState,
        },
    },
};

use crate::{
    State,
    access::Kind,
    backend::{Gpu, Scanout},
    state::ClientState,
    surface::root_of,
};

pub(super) struct Buffers {
    state: DmabufState,
    /// What everybody but a game sees.
    everybody: Option<DmabufGlobal>,
    /// What only a game sees.
    games: Option<DmabufGlobal>,
    gpus: Vec<Gpu>,
    /// What was made for windows so far: for a GPU to draw with, one to show it, and the output that it fills.
    made: HashMap<(DeviceId, Option<DeviceId>, Option<OutputId>), DmabufFeedback>,
}

impl Buffers {
    pub fn new() -> Self {
        Self { state: DmabufState::new(), everybody: None, games: None, gpus: Vec::new(), made: HashMap::new() }
    }
}

/// The GPU a client is to draw with.
fn own(gpus: &[Gpu], game: bool) -> Option<&Gpu> {
    gpus.iter().find(|gpu| gpu.integrated != game).or(gpus.first())
}

/// The layouts for what is drawn on one GPU and shown by another, and those of them that a plane of that one takes.
fn layouts(own: &Gpu, shows: Option<&Gpu>, plane: Option<&Scanout>) -> (FormatSet, Option<(Dev, FormatSet)>) {
    let both = |a: &FormatSet, b: &FormatSet| a.intersection(b).copied().collect::<FormatSet>();
    let is_some = |formats: &FormatSet| formats.iter().next().is_some();
    if let Some(other) = shows.filter(|shows| shows.device != own.device) {
        // It is copied on the way, so no plane gets it as it is.
        let shared = Some(both(&own.formats, &other.formats)).filter(is_some);
        return (shared.unwrap_or_else(|| own.formats.clone()), None);
    }
    let direct = plane.map(|plane| (plane.node, both(&plane.formats, &own.formats)));
    (own.formats.clone(), direct.filter(|(_, formats)| is_some(formats)))
}

fn feedback(own: &Gpu, shows: Option<&Gpu>, plane: Option<&Scanout>) -> std::io::Result<DmabufFeedback> {
    let (formats, direct) = layouts(own, shows, plane);
    let mut feedback = DmabufFeedbackBuilder::new(own.node, formats);
    if let Some((node, formats)) = direct {
        feedback = feedback.add_preference_tranche(node, TrancheFlags::Scanout, formats, 4..=6);
    }
    feedback.build()
}

fn is_games(client: &Client) -> bool {
    let kind = client.get_data::<ClientState>().map(|data| &data.kind);
    matches!(kind, Some(Kind::App(program)) if program.game.get() == Some(&true))
}

impl State {
    /// Learns from the backend what buffers can be. Called when the outputs change, since a GPU can come or go with one.
    pub(crate) fn offer_buffers(&mut self) {
        let gpus = self.backend.gpus();
        let buffers = &mut self.protocols.buffers;
        buffers.made.clear();
        if gpus.is_empty() {
            // Without a GPU there is no device to name.
            if buffers.everybody.is_none()
                && let Some(formats) = self.readable()
            {
                let global = self.protocols.buffers.state.create_global::<Self>(&self.display, formats);
                self.protocols.buffers.everybody = Some(global);
            }
            return;
        }
        let differ = |old: &Gpu, new: &Gpu| {
            let formats = |gpu: &Gpu| gpu.formats.iter().copied().collect::<Vec<_>>();
            (old.device, old.node, old.integrated) != (new.device, new.node, new.integrated)
                || formats(old) != formats(new)
        };
        let old = std::mem::replace(&mut buffers.gpus, gpus);
        let gpus = &buffers.gpus;
        if old.len() == gpus.len() && !old.iter().zip(gpus).any(|(old, new)| differ(old, new)) {
            return self.tell_feedback_to_all();
        }
        if old.is_empty()
            && let Some(plain) = buffers.everybody.take()
        {
            buffers.state.disable_global::<Self>(&self.display, &plain);
        }
        for game in [false, true] {
            let Some(made) = own(&buffers.gpus, game).map(|own| feedback(own, None, None)) else { continue };
            let made = match made {
                Ok(made) => made,
                Err(error) => {
                    tracing::error!(%error, "apps are not told which buffers they can share");
                    continue;
                }
            };
            let global = if game { &mut buffers.games } else { &mut buffers.everybody };
            match global {
                Some(global) => buffers.state.set_default_feedback(global, &made),
                None => {
                    let sees = move |client: &Client| is_games(client) == game;
                    *global = Some(buffers.state.create_global_with_filter_and_default_feedback::<Self, _>(
                        &self.display,
                        &made,
                        sees,
                    ));
                }
            }
        }
        self.tell_feedback_to_all();
    }

    /// What the first renderer can read, or none when that is nothing.
    fn readable(&mut self) -> Option<FormatSet> {
        let device = self.backend.devices().into_iter().next()?;
        let formats = self.backend.renderer(device)?.gles().dmabuf_formats();
        formats.iter().next().is_some().then_some(formats)
    }

    fn tell_feedback_to_all(&mut self) {
        let roots: Vec<_> = self.surfaces.trees().map(|(root, _)| root.clone()).collect();
        roots.iter().for_each(|root| self.tell_feedback(root));
    }

    /// A window can have become fullscreen, or a game.
    pub(crate) fn feedback_changed(&mut self, changes: &[Change]) {
        for change in changes {
            if let Change::Window(id) = change
                && let Some(root) = self.xdg.surface(*id).cloned()
            {
                self.tell_feedback(&root);
            }
        }
    }

    /// Tells the surfaces of a tree which buffers suit the place they are at.
    pub(crate) fn tell_feedback(&mut self, root: &WlSurface) {
        let Some(feedback) = self.feedback_for(root) else { return };
        with_surface_tree_upward(
            root,
            (),
            |_, _, ()| TraversalAction::DoChildren(()),
            |_, states, ()| {
                if let Some(told) = SurfaceDmabufFeedbackState::from_states(states) {
                    told.set_feedback(&feedback);
                }
            },
            |_, _, ()| true,
        );
    }

    fn feedback_for(&mut self, root: &WlSurface) -> Option<DmabufFeedback> {
        let output = self.output_of(root);
        let shows = output.and_then(|output| self.outputs.info(output)).map(|info| info.device);
        let window = self.xdg.window(root).and_then(|id| self.desktop.layout().window(id));
        let fills = output.filter(|_| window.is_some_and(|window| window.state.fullscreen));
        let game = self.is_game(root);
        let buffers = &mut self.protocols.buffers;
        let own = own(&buffers.gpus, game)?;
        let shows = buffers.gpus.iter().find(|gpu| Some(gpu.device) == shows);
        let key = (own.device, shows.map(|gpu| gpu.device), fills);
        if let Some(made) = buffers.made.get(&key) {
            return Some(made.clone());
        }
        let plane = fills.and_then(|output| self.backend.scanout(output));
        let made = feedback(own, shows, plane.as_ref())
            .inspect_err(|error| tracing::warn!(%error, "an app is not told which buffers suit its window"));
        let made = made.ok()?;
        buffers.made.insert(key, made.clone());
        Some(made)
    }
}

impl DmabufHandler for State {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.protocols.buffers.state
    }

    fn dmabuf_imported(&mut self, _: &DmabufGlobal, dmabuf: Dmabuf, notifier: ImportNotifier) {
        // One that was offered and has no output is opened by asking for its renderer, so those come last.
        let offered = self.protocols.buffers.gpus.iter().map(|gpu| gpu.device);
        let mut devices = self.backend.devices();
        devices.extend(offered.filter(|device| !devices.contains(device)).collect::<Vec<_>>());
        let reads = |device| {
            let renderer = self.backend.renderer(device);
            renderer.is_some_and(|renderer| renderer.gles().import_dmabuf(&dmabuf, None).is_ok())
        };
        if !devices.into_iter().any(reads) {
            return notifier.failed();
        }
        if let Err(error) = notifier.successful::<Self>() {
            tracing::debug!(%error, "a client left while its buffer was read");
        }
    }

    fn new_surface_feedback(&mut self, surface: &WlSurface, _: &DmabufGlobal) -> Option<DmabufFeedback> {
        self.feedback_for(&root_of(surface))
    }
}

#[cfg(test)]
mod tests {
    use smithay::backend::allocator::{Format, Fourcc, Modifier};

    use super::*;

    const TILED: Modifier = Modifier::I915_y_tiled;
    const BLOCKS: Modifier = Modifier::Unrecognized(0x0300_0000_0060_6010);

    fn formats(modifiers: &[Modifier]) -> FormatSet {
        modifiers.iter().map(|modifier| Format { code: Fourcc::Argb8888, modifier: *modifier }).collect()
    }

    fn gpu(number: u32, integrated: bool, modifiers: &[Modifier]) -> Gpu {
        Gpu {
            device: DeviceId(number),
            node: 226 << 8 | u64::from(128 + number),
            integrated,
            formats: formats(modifiers),
        }
    }

    fn modifiers(formats: &FormatSet) -> Vec<Modifier> {
        formats.iter().map(|format| format.modifier).collect()
    }

    #[test]
    fn apps_are_offered_the_integrated_gpu_and_games_the_other() {
        let both = [gpu(0, false, &[]), gpu(1, true, &[])];
        assert_eq!(own(&both, false).map(|gpu| gpu.device), Some(DeviceId(1)));
        assert_eq!(own(&both, true).map(|gpu| gpu.device), Some(DeviceId(0)));
        for only in [gpu(0, true, &[]), gpu(0, false, &[])] {
            let only = [only];
            assert!([false, true].into_iter().all(|game| own(&only, game).is_some()));
        }
    }

    #[test]
    fn a_window_on_the_screen_of_the_other_gpu_gets_the_layouts_that_both_read() {
        let apps = gpu(0, true, &[TILED, Modifier::Linear]);
        let other = gpu(1, false, &[BLOCKS, Modifier::Linear]);
        let plane = Scanout { node: 226 << 8, formats: formats(&[TILED, BLOCKS]) };
        let (here, direct) = layouts(&apps, Some(&apps), Some(&plane));
        assert_eq!(modifiers(&here), [TILED, Modifier::Linear]);
        assert_eq!(direct.map(|(node, formats)| (node, modifiers(&formats))), Some((226 << 8, vec![TILED])));
        let (there, direct) = layouts(&apps, Some(&other), Some(&plane));
        assert_eq!(modifiers(&there), [Modifier::Linear]);
        assert!(direct.is_none());
        let strange = gpu(1, false, &[BLOCKS]);
        let apps = gpu(0, true, &[TILED]);
        assert_eq!(modifiers(&layouts(&apps, Some(&strange), None).0), [TILED], "at least it can draw");
    }
}
