//! What apps are told about the buffers they can share: which GPU to draw with, and in which layouts. On a machine with
//! two, ordinary apps are offered the integrated one and games the other. Nothing here opens a GPU: what each can read
//! comes from [`Backend::gpus`](crate::backend::Backend::gpus), and what a display's plane takes from
//! [`Backend::plane`](crate::backend::Backend::plane).

use std::collections::{HashMap, HashSet};

use dwerg_layout::{Change, OutputId};
use dwerg_render::DeviceId;
use rustix::fs::Dev;
use smithay::{
    backend::{
        allocator::{Buffer as _, Format, Fourcc, Modifier, dmabuf::Dmabuf, format::FormatSet},
        drm::DrmNode,
        renderer::ImportDma,
    },
    reexports::{
        wayland_protocols::wp::linux_dmabuf::zv1::server::zwp_linux_dmabuf_feedback_v1::TrancheFlags,
        wayland_server::{Client, Resource as _, protocol::wl_surface::WlSurface},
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
    backend::{Gpu, Plane},
    state::ClientState,
    surface::{mapped::can_reach, root_of},
};

pub(super) struct Buffers {
    state: DmabufState,
    /// What native apps other than games see.
    everybody: Option<DmabufGlobal>,
    /// What games and Xwayland see.
    games: Option<DmabufGlobal>,
    gpus: Vec<Gpu>,
    /// The kinds of pixels that the globals were made with. A client is ended for a buffer of any other, so nothing is told
    /// of those, also when a GPU comes later that reads more.
    codes: HashSet<Fourcc>,
    /// What was made for windows so far: for a GPU to draw with, one to show it, the output that it fills, and whether it is
    /// for Xwayland.
    made: HashMap<(DeviceId, Option<DeviceId>, Option<OutputId>, bool), DmabufFeedback>,
}

impl Buffers {
    pub fn new() -> Self {
        Self {
            state: DmabufState::new(),
            everybody: None,
            games: None,
            gpus: Vec::new(),
            codes: HashSet::new(),
            made: HashMap::new(),
        }
    }
}

/// The GPU a client is to draw with.
fn own(gpus: &[Gpu], game: bool) -> Option<&Gpu> {
    gpus.iter().find(|gpu| gpu.integrated != game).or(gpus.first())
}

/// Before linux-dmabuf v6 a client cannot name the device. Only a layout exclusive to another GPU tells us
/// the client chose differently. For shared layouts we have only the global offer, even when a window later
/// becomes a game. Import can succeed on the wrong GPU and still read stale pixels.
fn maker(gpus: &[Gpu], game: bool, format: Format) -> Option<&Gpu> {
    let offered = own(gpus, game)?;
    if offered.formats.contains(&format) {
        return Some(offered);
    }
    gpus.iter().find(|gpu| gpu.formats.contains(&format)).or(Some(offered))
}

/// The layouts for what is drawn on one GPU and shown by another, and those of them that a plane of that one takes.
fn layouts(own: &Gpu, shows: Option<&Gpu>, plane: Option<&Plane>, x11: bool) -> (FormatSet, Option<(Dev, FormatSet)>) {
    let both = |a: &FormatSet, b: &FormatSet| a.intersection(b).copied().collect::<FormatSet>();
    let is_some = |formats: &FormatSet| formats.iter().next().is_some();
    let named = |formats: &FormatSet| {
        let named: FormatSet = formats.iter().filter(|it| it.modifier != Modifier::Invalid).copied().collect();
        Some(named).filter(is_some)
    };
    if let Some(other) = shows.filter(|shows| shows.device != own.device) {
        // It is copied on the way, so no plane gets it as it is. Without a word on its layout nobody else can read it.
        let shared = named(&both(&own.formats, &other.formats));
        // Xwayland has its buffers from GBM. When that makes none in the layouts it is told, it takes one in another layout
        // and does not say in which.
        let shared = shared.and_then(|shared| if x11 { named(&both(&shared, &own.drawn)) } else { Some(shared) });
        return (shared.or_else(|| named(&own.formats)).unwrap_or_else(|| own.formats.clone()), None);
    }
    // Each kind of pixels is also there without a word on its layout. Offered that, a driver takes one that suits itself,
    // so it is only offered for a plane that names no layouts at all.
    let direct = plane.map(|plane| {
        let all = both(&plane.formats, &own.formats);
        (plane.node, named(&all).unwrap_or(all))
    });
    (own.formats.clone(), direct.filter(|(_, formats)| is_some(formats)))
}

/// What a global is made with: all that the GPU reads, and what only another one does, since a client is ended for a kind
/// of pixels that is not in there, and one that turns out to be a game is told of the other GPU later.
fn everything(own: &Gpu, gpus: &[Gpu]) -> FormatSet {
    let is_own = |format: &Format| own.formats.iter().any(|own| own.code == format.code);
    let others = gpus.iter().flat_map(|gpu| gpu.formats.iter()).filter(|format| !is_own(format));
    own.formats.iter().chain(others).copied().collect()
}

fn feedback(own: &Gpu, shows: Option<&Gpu>, plane: Option<&Plane>, x11: bool) -> std::io::Result<DmabufFeedback> {
    let (formats, direct) = layouts(own, shows, plane, x11);
    let mut feedback = DmabufFeedbackBuilder::new(own.node, formats);
    if let Some((node, formats)) = direct {
        feedback = feedback.add_preference_tranche(node, TrancheFlags::Scanout, formats, 4..=6);
    }
    feedback.build()
}

/// Who is asked whether it reads a buffer. A GPU that was offered and has no output is opened by asking for its renderer,
/// so those come last.
fn readers(with_outputs: Vec<DeviceId>, offered: &[Gpu]) -> Vec<DeviceId> {
    let others = offered.iter().map(|gpu| gpu.device).filter(|device| !with_outputs.contains(device));
    let others: Vec<_> = others.collect();
    [with_outputs, others].concat()
}

fn is_games(client: &Client) -> bool {
    // Settled when it came: a global that a client has heard of and does not see any more ends it.
    // All X11 windows share a client. It opens a GPU before we know which window is a game.
    crate::x11::is_xwayland(client)
        || client.get_data::<ClientState>().is_some_and(|data| matches!(&data.kind, Kind::App(program) if program.game))
}

impl State {
    /// Learns from the backend what buffers can be. Called when the outputs change, since a GPU can come or go with one.
    pub(crate) fn offer_buffers(&mut self) {
        let mut gpus = self.backend.gpus();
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
        if buffers.codes.is_empty() {
            buffers.codes = gpus.iter().flat_map(|gpu| gpu.formats.iter().map(|format| format.code)).collect();
        }
        for gpu in &mut gpus {
            gpu.formats = gpu.formats.iter().filter(|format| buffers.codes.contains(&format.code)).copied().collect();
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
            let Some(own) = own(&buffers.gpus, game) else { continue };
            let all = DmabufFeedbackBuilder::new(own.node, everything(own, &buffers.gpus)).build();
            let (all, made) = match all.and_then(|all| Ok((all, feedback(own, None, None, game)?))) {
                Ok(both) => both,
                Err(error) => {
                    tracing::error!(%error, "apps are not told which buffers they can share");
                    continue;
                }
            };
            let global = if game { &mut buffers.games } else { &mut buffers.everybody };
            let global = global.get_or_insert_with(|| {
                let sees = move |client: &Client| is_games(client) == game;
                let state = &mut buffers.state;
                state.create_global_with_filter_and_default_feedback::<Self, _>(&self.display, &all, sees)
            });
            buffers.state.set_default_feedback(global, &made);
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
        let x11 = root.client().as_ref().is_some_and(crate::x11::is_xwayland);
        let game = x11 || self.is_game(root);
        let buffers = &mut self.protocols.buffers;
        let own = own(&buffers.gpus, game)?;
        let shows = buffers.gpus.iter().find(|gpu| Some(gpu.device) == shows);
        let key = (own.device, shows.map(|gpu| gpu.device), fills, x11);
        if let Some(made) = buffers.made.get(&key) {
            return Some(made.clone());
        }
        let plane = fills.and_then(|output| self.backend.plane(output));
        let made = feedback(own, shows, plane.as_ref(), x11)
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

    fn dmabuf_imported(&mut self, global: &DmabufGlobal, dmabuf: Dmabuf, notifier: ImportNotifier) {
        let buffers = &self.protocols.buffers;
        let mut readers = readers(self.backend.devices(), &buffers.gpus);
        let is_unnamed = dmabuf.node().is_none();
        if is_unnamed
            && buffers.gpus.len() > 1
            && let Some(gpu) = maker(&buffers.gpus, buffers.games == Some(*global), dmabuf.format())
        {
            dmabuf.set_node(DrmNode::from_dev_id(gpu.node).ok());
            readers.sort_by_key(|device| *device != gpu.device);
        }
        let mut reads = |device| {
            let renderer = self.backend.renderer(device);
            let gles = renderer.map(|renderer| renderer.gles());
            gles.is_some_and(|gles| can_reach(gles, &dmabuf) && gles.import_dmabuf(&dmabuf, None).is_ok())
        };
        let first = readers.first().copied();
        let Some(reader) = readers.into_iter().find(|device| reads(*device)) else { return notifier.failed() };
        // The client has drawn it on another GPU than it was told to.
        if is_unnamed
            && Some(reader) != first
            && let Some(gpu) = self.protocols.buffers.gpus.iter().find(|gpu| gpu.device == reader)
        {
            dmabuf.set_node(DrmNode::from_dev_id(gpu.node).ok());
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
            drawn: formats(modifiers),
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
    fn a_buffer_without_a_node_follows_the_offer_unless_its_layout_says_otherwise() {
        let both = [gpu(0, true, &[TILED, Modifier::Linear]), gpu(1, false, &[BLOCKS, Modifier::Linear])];
        let device = |game, modifier| maker(&both, game, Format { code: Fourcc::Argb8888, modifier }).unwrap().device;
        assert_eq!(device(true, Modifier::Linear), DeviceId(1));
        assert_eq!(device(false, Modifier::Linear), DeviceId(0));
        assert_eq!(device(true, TILED), DeviceId(0));
        assert_eq!(device(false, BLOCKS), DeviceId(1));
        assert_eq!(device(true, Modifier::Invalid), DeviceId(1));
    }

    #[test]
    fn a_gpu_without_an_output_is_asked_too_and_last() {
        let both = [gpu(0, false, &[]), gpu(1, true, &[])];
        assert_eq!(readers(vec![DeviceId(1)], &both), [DeviceId(1), DeviceId(0)]);
        assert_eq!(readers(vec![DeviceId(0), DeviceId(1)], &both), [DeviceId(0), DeviceId(1)]);
    }

    #[test]
    fn a_window_on_the_screen_of_the_other_gpu_gets_the_layouts_that_both_read() {
        let apps = gpu(0, true, &[TILED, Modifier::Linear]);
        let other = gpu(1, false, &[BLOCKS, Modifier::Linear]);
        let plane = Plane { node: 226 << 8, formats: formats(&[TILED, BLOCKS]) };
        let (here, direct) = layouts(&apps, Some(&apps), Some(&plane), false);
        assert_eq!(modifiers(&here), [TILED, Modifier::Linear]);
        assert_eq!(direct.map(|(node, formats)| (node, modifiers(&formats))), Some((226 << 8, vec![TILED])));
        let any = |named: &[Modifier]| {
            let gpu = gpu(0, true, &[TILED, BLOCKS, Modifier::Invalid]);
            let all: Vec<_> = named.iter().copied().chain([Modifier::Invalid]).collect();
            let plane = Plane { node: 226 << 8, formats: formats(&all) };
            layouts(&gpu, Some(&gpu), Some(&plane), false).1.map(|(_, formats)| modifiers(&formats))
        };
        assert_eq!(any(&[TILED]), Some(vec![TILED]), "the GPU would take blocks, which the plane does not show");
        assert_eq!(any(&[]), Some(vec![Modifier::Invalid]));
        let (there, direct) = layouts(&apps, Some(&other), Some(&plane), false);
        assert_eq!(modifiers(&there), [Modifier::Linear]);
        assert!(direct.is_none());
        let strange = gpu(1, false, &[BLOCKS]);
        let apps = gpu(0, true, &[TILED]);
        assert_eq!(modifiers(&layouts(&apps, Some(&strange), None, false).0), [TILED], "at least it can draw");
    }

    #[test]
    fn an_x11_window_on_the_screen_of_the_other_gpu_gets_layouts_with_a_name_that_its_own_draws_into() {
        let other = gpu(0, true, &[TILED, Modifier::Linear, Modifier::Invalid]);
        let mut own = gpu(1, false, &[BLOCKS, Modifier::Linear, Modifier::Invalid]);
        let offered = |own: &Gpu, x11| modifiers(&layouts(own, Some(&other), None, x11).0);
        assert_eq!(offered(&own, true), [Modifier::Linear]);
        own.drawn = formats(&[BLOCKS, Modifier::Invalid]);
        assert_eq!(offered(&own, true), [BLOCKS, Modifier::Linear], "NVIDIA");
        assert_eq!(offered(&own, false), [Modifier::Linear], "a driver's own buffers can be linear");
        let silent = gpu(1, false, &[Modifier::Invalid]);
        assert_eq!(offered(&silent, true), [Modifier::Invalid], "a driver without explicit layouts");
    }
}
