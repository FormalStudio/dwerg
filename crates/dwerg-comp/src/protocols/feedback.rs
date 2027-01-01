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
        wayland_server::{Client, Resource as _, Weak, protocol::wl_surface::WlSurface},
    },
    wayland::{
        compositor::{TraversalAction, with_states, with_surface_tree_upward},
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
    /// Those from before all GPUs were gone, and whether each was for games. Nobody new sees them, but who has bound one keeps
    /// asking through it, and is told what it was told last until there is a GPU again. Smithay has no way to offer one of them
    /// again.
    former: Vec<(DmabufGlobal, bool)>,
    /// The surfaces that were told something of their own, which Smithay says again to whoever asks for it again.
    asked: Vec<Weak<WlSurface>>,
    gpus: Vec<Gpu>,
    /// The kinds of pixels that the first globals were made with, and each one after them. A client is ended for a buffer of any
    /// other, so nothing is told of those, also when a GPU comes later that reads more.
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
            former: Vec::new(),
            asked: Vec::new(),
            gpus: Vec::new(),
            codes: HashSet::new(),
            made: HashMap::new(),
        }
    }

    fn is_for_games(&self, global: &DmabufGlobal) -> bool {
        self.games == Some(*global) || self.former.contains(&(*global, true))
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

/// The layouts that an app is told of before all others: for which device, whether for its display, and which.
type First = (Dev, TrancheFlags, FormatSet);

fn is_named(format: &Format) -> bool {
    format.modifier != Modifier::Invalid
}

/// The kinds of pixels that a GPU draws in some layout with a name, and none of these.
fn lost(own: &Gpu, formats: &FormatSet) -> HashSet<Fourcc> {
    let there: HashSet<Fourcc> = formats.iter().filter(|it| own.drawn.contains(it)).map(|it| it.code).collect();
    own.drawn.iter().filter(|it| is_named(it) && !there.contains(&it.code)).map(|it| it.code).collect()
}

/// What an app on a GPU is told of the layouts that it shares with another one. NVIDIA's draws into none with its rows one
/// after the other, and lists that one all the same. Told of nothing else, its Vulkan and Xwayland take a buffer in blocks, and
/// name it a linear one or do not name it. So each kind of pixels that the GPU draws, and in none of the shared layouts, comes in
/// all its own, and those that it draws in come first. The others stay, since not everybody draws by EGL.
fn drawable(own: &Gpu, shared: &FormatSet) -> (FormatSet, Option<FormatSet>) {
    let lost = lost(own, shared);
    let more = own.formats.iter().filter(|it| is_named(it) && lost.contains(&it.code));
    let all: FormatSet = shared.iter().chain(more).copied().collect();
    let (first, others): (Vec<Format>, Vec<Format>) = all.iter().partition(|it| own.drawn.contains(it));
    let is_choice = others.iter().any(|other| first.iter().any(|it| it.code == other.code));
    (all, is_choice.then(|| first.into_iter().collect()))
}

/// The same with all that the GPU reads behind it. A program that makes its buffers in one of those alone is shown by a copy.
fn with_all_else(own: &Gpu, offered: &FormatSet) -> (FormatSet, Option<FormatSet>) {
    let others: Vec<_> = own.formats.iter().filter(|it| is_named(it) && !offered.contains(it)).collect();
    let is_drawn = |it: &Format| own.drawn.contains(it);
    let is_best = |it: &&Format| is_drawn(it) || !offered.iter().any(|other| other.code == it.code && is_drawn(other));
    let first = offered.iter().filter(is_best).copied().collect();
    (offered.iter().chain(others.iter().copied()).copied().collect(), (!others.is_empty()).then_some(first))
}

/// The layouts for what is drawn on one GPU and shown by another, and those of them that come first: what a plane of that one
/// takes, or what the first one draws into.
fn layouts(own: &Gpu, shows: Option<&Gpu>, plane: Option<&Plane>, x11: bool) -> (FormatSet, Option<First>) {
    let both = |a: &FormatSet, b: &FormatSet| a.intersection(b).copied().collect::<FormatSet>();
    let is_some = |formats: &FormatSet| formats.iter().next().is_some();
    let named = |formats: &FormatSet| {
        let named: FormatSet = formats.iter().filter(|it| is_named(it)).copied().collect();
        Some(named).filter(is_some)
    };
    if let Some(other) = shows.filter(|shows| shows.device != own.device) {
        // It is copied on the way, so no plane gets it as it is. Without a word on its layout nobody else can read it.
        let shared = named(&both(&own.formats, &other.formats));
        let Some(shared) = shared.or_else(|| named(&own.formats)) else { return (own.formats.clone(), None) };
        let (mut all, mut first) = drawable(own, &shared);
        // Xwayland has its buffers from GBM, and not all of them are drawn by EGL.
        if x11 && !shared.iter().any(|it| own.drawn.contains(it)) {
            let more = with_all_else(own, &all);
            (all, first) = (more.0, more.1.or(first));
        }
        return (all, first.map(|first| (own.node, TrancheFlags::Sampling, first)));
    }
    // Each kind of pixels is also there without a word on its layout. Offered that, a driver takes one that suits itself,
    // so it is only offered for a plane that names no layouts at all.
    let direct = plane.map(|plane| {
        let all = both(&plane.formats, &own.formats);
        let all = named(&all).unwrap_or(all);
        let lost = lost(own, &all);
        let drawn = all.iter().filter(|it| !is_named(it) || !lost.contains(&it.code)).copied().collect();
        // Xwayland leaves out a part that names another device than the main one, as the display's is where a chip of its own
        // shows what the GPU draws.
        (own.node, TrancheFlags::Scanout, drawn)
    });
    (own.formats.clone(), direct.filter(|(.., formats)| is_some(formats)))
}

/// What a global is made with: all that the GPU reads, and the kinds of pixels that only another one does, here or gone, since
/// a client is ended for one that is not in there. It can be told of the other GPU later.
fn everything(own: &Gpu, gpus: &[Gpu], codes: &HashSet<Fourcc>) -> FormatSet {
    let reads = |gpu: &Gpu, code: Fourcc| gpu.formats.iter().any(|format| format.code == code);
    let others = gpus.iter().flat_map(|gpu| gpu.formats.iter()).filter(|format| !reads(own, format.code)).copied();
    let gone = codes.iter().filter(|code| !gpus.iter().any(|gpu| reads(gpu, **code)));
    let gone = gone.map(|code| Format { code: *code, modifier: Modifier::Invalid });
    own.formats.iter().copied().chain(others).chain(gone).collect()
}

fn feedback(own: &Gpu, shows: Option<&Gpu>, plane: Option<&Plane>, x11: bool) -> std::io::Result<DmabufFeedback> {
    let (formats, first) = layouts(own, shows, plane, x11);
    let mut feedback = DmabufFeedbackBuilder::new(own.node, formats);
    if let Some((node, flags, formats)) = first {
        feedback = feedback.add_preference_tranche(node, flags, formats, 4..=6);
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
            if !std::mem::take(&mut buffers.gpus).is_empty() {
                self.withdraw_buffers();
            }
            let buffers = &self.protocols.buffers;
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
        // What was made without a GPU names none.
        if buffers.games.is_none()
            && let Some(plain) = buffers.everybody.take()
        {
            buffers.state.disable_global::<Self>(&self.display, &plain);
        }
        for game in [false, true] {
            let Some(own) = own(&buffers.gpus, game) else { continue };
            let all = DmabufFeedbackBuilder::new(own.node, everything(own, &buffers.gpus, &buffers.codes)).build();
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
            let former = buffers.former.iter().filter(|(_, of_games)| *of_games == game).map(|(global, _)| global);
            former.chain([&*global]).for_each(|global| buffers.state.set_default_feedback(global, &made));
        }
        self.tell_feedback_to_all();
    }

    /// The last GPU is gone. Who comes now is offered none. Who was told of it hears nothing, since there is no way to say so: a
    /// feedback has to name a device and a layout.
    fn withdraw_buffers(&mut self) {
        let buffers = &mut self.protocols.buffers;
        let now = [(buffers.everybody.take(), false), (buffers.games.take(), true)];
        for (global, game) in now.into_iter().filter_map(|(global, game)| Some((global?, game))) {
            buffers.state.disable_global::<Self>(&self.display, &global);
            buffers.former.push((global, game));
        }
    }

    /// What the first renderer can read, or none when that is nothing.
    fn readable(&mut self) -> Option<FormatSet> {
        let device = self.backend.devices().into_iter().next()?;
        let formats = self.backend.renderer(device)?.gles().dmabuf_formats();
        formats.iter().next().is_some().then_some(formats)
    }

    fn tell_feedback_to_all(&mut self) {
        let asked: Vec<_> = self.protocols.buffers.asked.iter().filter_map(|surface| surface.upgrade().ok()).collect();
        for surface in &asked {
            let Some(feedback) = self.feedback_for(&root_of(surface)) else { continue };
            with_states(surface, |states| {
                if let Some(told) = SurfaceDmabufFeedbackState::from_states(states) {
                    told.set_feedback(&feedback);
                }
            });
        }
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
            && let Some(gpu) = maker(&buffers.gpus, buffers.is_for_games(global), dmabuf.format())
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
        let asked = &mut self.protocols.buffers.asked;
        asked.retain(Weak::is_alive);
        asked.push(surface.downgrade());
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
        let plane = Plane { formats: formats(&[TILED, BLOCKS]) };
        let (here, direct) = layouts(&apps, Some(&apps), Some(&plane), false);
        assert_eq!(modifiers(&here), [TILED, Modifier::Linear]);
        let direct = direct.map(|(node, flags, formats)| (node, flags, modifiers(&formats)));
        assert_eq!(direct, Some((apps.node, TrancheFlags::Scanout, vec![TILED])), "Xwayland reads no other device's");
        let any = |named: &[Modifier]| {
            let gpu = gpu(0, true, &[TILED, BLOCKS, Modifier::Invalid]);
            let all: Vec<_> = named.iter().copied().chain([Modifier::Invalid]).collect();
            let plane = Plane { formats: formats(&all) };
            layouts(&gpu, Some(&gpu), Some(&plane), false).1.map(|(.., formats)| modifiers(&formats))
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

    type Kind = (Fourcc, Modifier);

    /// What a window is told that one GPU draws and another one shows: what comes first, and everything.
    fn offered(own: &Gpu, shows: &Gpu) -> (Vec<Kind>, HashSet<Kind>) {
        offered_to(false, own, shows)
    }

    fn offered_to(x11: bool, own: &Gpu, shows: &Gpu) -> (Vec<Kind>, HashSet<Kind>) {
        let pair = |format: &Format| (format.code, format.modifier);
        let (all, first) = layouts(own, Some(shows), None, x11);
        let first = first.map(|(node, flags, first)| {
            assert_eq!((node, flags), (own.node, TrancheFlags::Sampling));
            first.iter().map(pair).collect()
        });
        (first.unwrap_or_default(), all.iter().map(pair).collect())
    }

    /// A GPU that reads these and draws into those.
    fn that(number: u32, reads: &[Kind], draws: &[Kind]) -> Gpu {
        let all = |pairs: &[Kind]| -> FormatSet {
            pairs.iter().map(|(code, modifier)| Format { code: *code, modifier: *modifier }).collect()
        };
        Gpu { formats: all(reads), drawn: all(draws), ..gpu(number, number == 0, &[]) }
    }

    const PLAIN: Fourcc = Fourcc::Argb8888;
    const FILM: Fourcc = Fourcc::Nv12;
    const ROWS: Modifier = Modifier::Linear;
    const SILENT: Modifier = Modifier::Invalid;

    #[test]
    fn a_window_on_the_screen_of_the_other_gpu_gets_layouts_with_a_name_that_its_own_draws_into() {
        let other = that(0, &[(PLAIN, TILED), (PLAIN, ROWS), (PLAIN, SILENT)], &[(PLAIN, TILED), (PLAIN, ROWS)]);
        let reads = [(PLAIN, BLOCKS), (PLAIN, ROWS), (PLAIN, SILENT)];
        let all = that(1, &reads, &reads);
        assert_eq!(offered(&all, &other), (vec![], [(PLAIN, ROWS)].into()));
        let nvidia = that(1, &reads, &[(PLAIN, BLOCKS), (PLAIN, SILENT)]);
        assert_eq!(offered(&nvidia, &other), (vec![(PLAIN, BLOCKS)], [(PLAIN, BLOCKS), (PLAIN, ROWS)].into()));
        let silent = that(1, &[(PLAIN, SILENT)], &[(PLAIN, SILENT)]);
        assert_eq!(offered(&silent, &other), (vec![], [(PLAIN, SILENT)].into()), "without explicit layouts");
        assert_eq!(offered(&other, &silent).1, [(PLAIN, TILED), (PLAIN, ROWS)].into(), "nor the one that shows it");
    }

    #[test]
    fn pixels_that_only_their_own_gpu_reads_are_offered_when_it_draws_them() {
        let other = that(0, &[(PLAIN, TILED), (FILM, ROWS)], &[(PLAIN, TILED)]);
        let own = that(1, &[(PLAIN, BLOCKS), (FILM, BLOCKS), (FILM, ROWS)], &[(PLAIN, BLOCKS)]);
        assert_eq!(offered(&own, &other), (vec![], [(PLAIN, BLOCKS), (FILM, ROWS)].into()));
        assert_eq!(offered(&other, &own), (vec![], [(PLAIN, TILED), (FILM, ROWS)].into()), "the other way round");
        for gpu in [&own, &other] {
            let (all, first) = layouts(gpu, Some(gpu), None, false);
            let set = |formats: &FormatSet| formats.iter().copied().collect::<HashSet<_>>();
            assert_eq!(set(&all), set(&gpu.formats), "back on its own");
            assert!(first.is_none());
        }
    }

    /// What a program makes its buffers in may be a layout that nobody here draws into, as of a film.
    #[test]
    fn xwayland_keeps_all_layouts_of_its_gpu_behind_the_best_ones_when_it_draws_into_no_shared_one() {
        let other = that(0, &[(PLAIN, TILED), (FILM, ROWS)], &[(PLAIN, TILED)]);
        let reads = [(PLAIN, BLOCKS), (PLAIN, SILENT), (FILM, BLOCKS), (FILM, ROWS)];
        let own = that(1, &reads, &[(PLAIN, BLOCKS)]);
        let (first, all) = offered_to(true, &own, &other);
        assert_eq!(first.into_iter().collect::<HashSet<_>>(), [(PLAIN, BLOCKS), (FILM, ROWS)].into());
        assert_eq!(all, [(PLAIN, BLOCKS), (FILM, BLOCKS), (FILM, ROWS)].into());
        let both = [(PLAIN, ROWS), (PLAIN, BLOCKS), (FILM, ROWS)];
        let shared = offered_to(true, &that(1, &both, &[(PLAIN, ROWS)]), &that(0, &[(PLAIN, ROWS)], &[]));
        assert_eq!(shared, (vec![], [(PLAIN, ROWS)].into()), "one that it draws into is enough");
    }

    #[test]
    fn a_shared_layout_that_a_gpu_does_not_draw_into_stays_behind_one_that_it_does() {
        let both = [(PLAIN, ROWS), (PLAIN, TILED), (FILM, ROWS)];
        let (other, own) = (that(0, &both, &both), that(1, &both, &[(PLAIN, TILED)]));
        assert_eq!(offered(&own, &other), (vec![(PLAIN, TILED)], both.into()));
        assert_eq!(offered(&other, &own), (vec![], both.into()));
    }

    #[test]
    fn a_plane_gets_no_kind_of_pixels_first_that_the_gpu_draws_in_none_of_its_layouts() {
        let own = that(1, &[(PLAIN, BLOCKS), (PLAIN, ROWS), (FILM, ROWS)], &[(PLAIN, BLOCKS)]);
        let first = |plane: &[Kind]| {
            let plane = Plane { formats: that(1, plane, &[]).formats };
            let (_, first) = layouts(&own, Some(&own), Some(&plane), false);
            first.map(|(.., first)| first.iter().map(|it| (it.code, it.modifier)).collect::<HashSet<_>>())
        };
        assert_eq!(first(&[(PLAIN, ROWS), (FILM, ROWS)]), Some([(FILM, ROWS)].into()));
        assert_eq!(first(&[(PLAIN, ROWS)]), None);
        let all = [(PLAIN, BLOCKS), (PLAIN, ROWS), (FILM, ROWS)];
        assert_eq!(first(&all), Some(all.into()));
    }
}
