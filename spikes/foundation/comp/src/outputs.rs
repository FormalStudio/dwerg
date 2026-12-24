//! Two outputs, 3024x1964 at 120 Hz and 2560x1440 at 144 Hz, drawn by one thread or by one each.
//!
//! `spike-outputs run <mode> <full> <seconds> <gpu ms> <out.json>` serves the real shell and, with `full` 1,
//! a client that redraws a whole 2560x1440 shm buffer for every frame. Both outputs draw on every
//! refresh, each with a blurred material over something that moves. Run it with GALLIUM_NOOP=1: Mesa
//! then does its work on the processor and the driver draws nothing. The GPU is a queue both outputs
//! share, which each frame holds for `gpu ms`.
//!
//! `spike-outputs replay <run.json>...` replays the processor costs of such runs, see `latch.rs`.
mod latch;
mod proto;
#[allow(dead_code)]
mod spring;

use std::{
    cell::RefCell,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc,
    },
    time::{Duration, Instant},
};

use latch::{Costs, MARGIN, Mode, Next, PERIODS, plan, replay};
use proto::{dwerg_shell_v1, dwerg_surface_v1};
use serde_json::{Value, json};
use smithay::{
    backend::{
        allocator::Fourcc,
        egl::{EGLContext, EGLDevice, EGLDisplay},
        input::KeyState,
        renderer::{
            Bind, Color32F, Frame as _, ImportMem, Offscreen, Renderer, Texture,
            damage::OutputDamageTracker,
            element::{Id, Kind, texture::TextureRenderElement},
            gles::{Capability, GlesRenderer, GlesTexProgram, GlesTexture, Uniform, UniformName, UniformType},
            utils::DamageBag,
        },
    },
    input::{Seat, SeatHandler, SeatState, keyboard::FilterResult, pointer::CursorImageStatus},
    output::{Mode as OutputMode, Output, PhysicalProperties, Scale as OutputScale, Subpixel},
    reexports::{
        calloop::{
            EventLoop, Interest, LoopHandle, Mode as FdMode, PostAction, RegistrationToken, channel,
            generic::Generic,
            timer::{TimeoutAction, Timer},
        },
        wayland_server::{
            Client, DataInit, Display, DisplayHandle, New, Resource,
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::{wl_buffer::WlBuffer, wl_seat::WlSeat, wl_surface::WlSurface},
        },
    },
    utils::{Buffer as BufferCoord, Logical, Physical, Point, Rectangle, SERIAL_COUNTER, Scale, Serial, Size, Transform},
    wayland::{
        Dispatch2, GlobalDispatch2,
        buffer::BufferHandler,
        compositor::{
            BufferAssignment, CompositorClientState, CompositorHandler, CompositorState, SurfaceAttributes, give_role,
            with_states,
        },
        output::{OutputHandler, OutputManagerState},
        shell::xdg::{PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState},
        shm::{ShmHandler, ShmState, shm_format_to_fourcc, with_buffer_contents},
        socket::ListeningSocketSource,
        viewporter::ViewporterState,
    },
};
use spring::Spring;

const SIZES: [(i32, i32); 2] = [(3024, 1964), (2560, 1440)];
const SCALES: [i32; 2] = [2, 1];
/// Uploads from this many bytes on go to the worker, in the mode that has one.
const LARGE: usize = 1 << 20;

fn thread_cpu() -> f64 {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::ThreadCPUTime);
    t.tv_sec as f64 * 1e3 + t.tv_nsec as f64 / 1e6
}

/// Milliseconds this thread was ready to run and had no processor.
fn run_delay() -> f64 {
    let s = std::fs::read_to_string("/proc/thread-self/schedstat").unwrap();
    s.split_whitespace().nth(1).unwrap().parse::<f64>().unwrap() / 1e6
}

/// A client's surface as the renderers see it.
struct Layer {
    surface: WlSurface,
    name: String,
    id: Id,
    pending: Option<WlBuffer>,
    texture: Option<GlesTexture>,
    /// What the worker writes next, so it never writes what an output may be reading.
    spare: Option<GlesTexture>,
    damage: DamageBag<i32, BufferCoord>,
}

impl Layer {
    fn output(&self) -> usize {
        (self.name == "full") as usize
    }
}

#[derive(Clone)]
struct Item {
    id: Id,
    texture: GlesTexture,
    at: Point<i32, Physical>,
    size: Size<i32, Physical>,
    alpha: f32,
    opaque: bool,
    damage: smithay::backend::renderer::utils::DamageSnapshot<i32, BufferCoord>,
}

/// Everything a frame is sampled from.
struct Scene {
    layers: Vec<Layer>,
    /// Pictures of the compositor's own: a wallpaper per output, two windows, a toast.
    own: Vec<(Id, GlesTexture, DamageBag<i32, BufferCoord>)>,
    popup: Spring,
}

impl Scene {
    fn layer(&self, name: &str) -> Option<&Layer> {
        self.layers.iter().find(|l| l.name == name)
    }

    /// Front to back. The first item lies on the material, whose rectangle is its own.
    fn sample(&mut self, output: usize, t: f64) -> Vec<Item> {
        let k = SCALES[output];
        if self.popup.done(t) {
            self.popup.retarget(t, 1.2 - self.popup.target());
        }
        let own = |i: usize, at: (i32, i32), scale: f64, opaque: bool| {
            let (id, texture, damage) = &self.own[i];
            let size = texture.size();
            let size = Size::from(((size.w as f64 * scale) as i32, (size.h as f64 * scale) as i32));
            Item { id: id.clone(), texture: texture.clone(), at: at.into(), size, alpha: 1., opaque, damage: damage.snapshot() }
        };
        let client = |name: &str, at: (i32, i32), alpha: f32, opaque: bool| {
            let l = self.layer(name)?;
            let texture = l.texture.clone()?;
            let size = texture.size();
            let size = Size::from((size.w * k, size.h * k));
            Some(Item { id: l.id.clone(), texture, at: at.into(), size, alpha, opaque, damage: l.damage.snapshot() })
        };
        let sway = (t * 3.).sin() * 200.;
        let mut out = Vec::new();
        if output == 0 {
            let p = self.popup.value(t).clamp(0., 1.);
            out.extend(client("popup", (SIZES[0].0 - 400 * k, 40 * k + (20. * p) as i32), p as f32, false));
            out.extend(client("meter", (1100 * k, 4 * k), 1., false));
            out.extend(client("panel", (0, 0), 1., true));
            out.push(own(2, (1500 + sway as i32, 300), 1., true));
            out.push(own(3, (300, 700 - sway as i32), 1., true));
            out.push(own(0, (0, 0), 1., true));
        } else {
            out.push(own(4, (SIZES[1].0 - 400, 12), 1., false));
            out.extend(client("full", (0, 0), 1., true));
            out.push(own(2, (1300 + sway as i32, 200), 1., true));
            out.push(own(3, (200, 400 - sway as i32), 1., true));
            out.push(own(1, (0, 0), 1., true));
        }
        out
    }
}

/// The GPU as a queue: the moment it is free, in milliseconds since the start.
struct Shared {
    epoch: Instant,
    scene: Mutex<Scene>,
    gpu_free: Mutex<f64>,
    gpu_ms: f64,
    next: Mutex<[Next; 2]>,
    mode: Mode,
    records: Mutex<[Vec<Record>; 2]>,
    stop: AtomicBool,
}

struct Record {
    at: f64,
    cpu: f64,
    upload: f64,
    missed: u32,
    lead: f64,
    /// Late to its latch, or off the processor while it worked.
    host_wait: f64,
}

impl Shared {
    fn now(&self) -> f64 {
        self.epoch.elapsed().as_secs_f64() * 1e3
    }
    fn at(&self, ms: f64) -> Instant {
        self.epoch + Duration::from_secs_f64(ms.max(0.) / 1e3)
    }
}

thread_local!(static COPY: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) });

fn noop() -> bool {
    std::env::var_os("GALLIUM_NOOP").is_some_and(|v| v == "1")
}

fn upload(r: &mut GlesRenderer, buffer: &WlBuffer, old: Option<GlesTexture>) -> GlesTexture {
    let texture = with_buffer_contents(buffer, |ptr, len, data| {
        let (start, bytes) = (data.offset as usize, (data.stride * data.height) as usize);
        assert!(data.stride == data.width * 4 && start + bytes <= len);
        // SAFETY: inside the mapped pool. A client that writes meanwhile tears its own picture.
        let pixels = unsafe { std::slice::from_raw_parts(ptr.add(start), bytes) };
        let size = Size::from((data.width, data.height));
        // The no-op driver does not read the pixels. A real one copies them on this thread.
        if noop() {
            COPY.with_borrow_mut(|copy| {
                copy.resize(copy.len().max(bytes), 0);
                copy[..bytes].copy_from_slice(pixels);
                std::hint::black_box(copy);
            });
        }
        match old.filter(|t| t.size() == size) {
            Some(t) => {
                r.update_memory(&t, pixels, Rectangle::from_size(size)).unwrap();
                t
            }
            None => r.import_memory(pixels, shm_format_to_fourcc(data.format).unwrap(), size, false).unwrap(),
        }
    })
    .unwrap();
    // Another context sees the upload's fence only once this one has been flushed.
    r.with_context(|gl| unsafe { gl.Flush() }).unwrap();
    buffer.release();
    texture
}

fn is_large(buffer: &WlBuffer) -> bool {
    with_buffer_contents(buffer, |_, _, d| (d.stride * d.height) as usize >= LARGE).unwrap_or(false)
}

const DOWN: &str = "#version 100
//_DEFINES_
precision highp float;
uniform sampler2D tex;
uniform float alpha;
uniform vec2 texel;
varying vec2 v_coords;
void main() {
    vec4 c = texture2D(tex, v_coords) * 4.0;
    c += texture2D(tex, v_coords + texel) + texture2D(tex, v_coords - texel);
    c += texture2D(tex, v_coords + vec2(texel.x, -texel.y)) + texture2D(tex, v_coords + vec2(-texel.x, texel.y));
    gl_FragColor = c / 8.0 * alpha;
}";
const UP: &str = "#version 100
//_DEFINES_
precision highp float;
uniform sampler2D tex;
uniform float alpha;
uniform vec2 texel;
varying vec2 v_coords;
void main() {
    vec4 c = texture2D(tex, v_coords + vec2(2.0 * texel.x, 0.0)) + texture2D(tex, v_coords - vec2(2.0 * texel.x, 0.0));
    c += texture2D(tex, v_coords + vec2(0.0, 2.0 * texel.y)) + texture2D(tex, v_coords - vec2(0.0, 2.0 * texel.y));
    c += 2.0 * (texture2D(tex, v_coords + texel) + texture2D(tex, v_coords - texel));
    c += 2.0 * (texture2D(tex, v_coords + vec2(texel.x, -texel.y)) + texture2D(tex, v_coords + vec2(-texel.x, texel.y)));
    gl_FragColor = c / 12.0 * alpha;
}";

/// Draws one output.
struct Painter {
    output: usize,
    tracker: OutputDamageTracker,
    buffers: [(GlesTexture, usize); 2],
    frame: usize,
    down: GlesTexProgram,
    up: GlesTexProgram,
    levels: Vec<GlesTexture>,
    blurred: (Id, DamageBag<i32, BufferCoord>),
}

impl Painter {
    fn new(r: &mut GlesRenderer, output: usize) -> Self {
        let texel = [UniformName::new("texel", UniformType::_2f)];
        let mut buffer = || (r.create_buffer(Fourcc::Abgr8888, SIZES[output].into()).unwrap(), 0);
        Self {
            output,
            buffers: [buffer(), buffer()],
            tracker: OutputDamageTracker::new(SIZES[output], Scale::from(1.), Transform::Normal),
            frame: 0,
            down: r.compile_custom_texture_shader(DOWN, &texel).unwrap(),
            up: r.compile_custom_texture_shader(UP, &texel).unwrap(),
            levels: Vec::new(),
            blurred: (Id::new(), DamageBag::default()),
        }
    }

    /// What lies behind `rect` at a quarter of its size, two halvings down and up again.
    fn blur(&mut self, r: &mut GlesRenderer, behind: &[Item], rect: Rectangle<i32, Physical>) -> GlesTexture {
        let quarter = Size::<i32, Physical>::from((rect.size.w / 4, rect.size.h / 4));
        if self.levels.first().is_none_or(|t| t.size() != Size::from((quarter.w, quarter.h))) {
            self.levels = [1, 2, 4, 2, 1]
                .map(|d| r.create_buffer(Fourcc::Abgr8888, (quarter.w / d, quarter.h / d).into()).unwrap())
                .into();
        }
        for pass in 0..self.levels.len() {
            let source = pass.checked_sub(1).map(|i| self.levels[i].clone());
            let target = &mut self.levels[pass];
            let size = Size::<i32, Physical>::from((target.size().w, target.size().h));
            let mut fb = r.bind(target).unwrap();
            let mut frame = r.render(&mut fb, size, Transform::Normal).unwrap();
            let whole = [Rectangle::from_size(size)];
            match source {
                None => {
                    frame.clear(Color32F::BLACK, &whole).unwrap();
                    for item in behind.iter().rev() {
                        let at = item.at - rect.loc;
                        let dst = Rectangle::new((at.x / 4, at.y / 4).into(), (item.size.w / 4, item.size.h / 4).into());
                        let Some(seen) = dst.intersection(whole[0]) else { continue };
                        let damage = [Rectangle::new(seen.loc - dst.loc, seen.size)];
                        let src = Rectangle::from_size(item.texture.size().to_f64());
                        frame
                            .render_texture_from_to(&item.texture, src, dst, &damage, &[], Transform::Normal, 1., None, &[])
                            .unwrap();
                    }
                }
                Some(texture) => {
                    let from = texture.size();
                    let texel = Uniform::new("texel", (0.5 / from.w as f32, 0.5 / from.h as f32));
                    let program = if pass < 3 { &self.down } else { &self.up };
                    let src = Rectangle::from_size(from.to_f64());
                    frame
                        .render_texture_from_to(
                            &texture,
                            src,
                            whole[0],
                            &whole,
                            &[],
                            Transform::Normal,
                            1.,
                            Some(program),
                            &[texel],
                        )
                        .unwrap();
                }
            }
            let _ = frame.finish().unwrap();
        }
        self.levels.last().unwrap().clone()
    }

    /// Returns the processor time of the large uploads.
    fn frame(&mut self, r: &mut GlesRenderer, shared: &Shared, t: f64) -> f64 {
        let waiting: Vec<_> = {
            let mut scene = shared.scene.lock().unwrap();
            let mine = scene.layers.iter_mut().filter(|l| l.output() == self.output);
            mine.filter_map(|l| Some((l.surface.clone(), l.pending.take()?, l.texture.clone()))).collect()
        };
        let mut large = 0.;
        for (surface, buffer, old) in waiting {
            let (before, counts) = (thread_cpu(), is_large(&buffer));
            let texture = upload(r, &buffer, old);
            large += if counts { thread_cpu() - before } else { 0. };
            show(&mut shared.scene.lock().unwrap(), &surface, texture);
        }
        let mut items = shared.scene.lock().unwrap().sample(self.output, t);
        let grown = 32 * SCALES[self.output];
        let top = &items[0];
        let rect = Rectangle::new(top.at - Point::from((grown, grown)), (top.size.w + 2 * grown, top.size.h + 2 * grown).into());
        let texture = self.blur(r, &items[1..], rect);
        let blurred_size = texture.size();
        self.blurred.1.add([Rectangle::from_size(blurred_size)]);
        let (alpha, id, damage) = (items[0].alpha, self.blurred.0.clone(), self.blurred.1.snapshot());
        items.insert(1, Item { id, texture, at: rect.loc, size: rect.size, alpha, opaque: false, damage });

        let context = r.context_id();
        let elements: Vec<_> = items
            .into_iter()
            .map(|i| {
                let whole = Rectangle::from_size(i.texture.size());
                let size = Size::<i32, Logical>::from((i.size.w, i.size.h));
                TextureRenderElement::from_texture_with_damage(
                    i.id,
                    context.clone(),
                    i.at.to_f64(),
                    i.texture,
                    1,
                    Transform::Normal,
                    Some(i.alpha),
                    None,
                    Some(size),
                    i.opaque.then(|| vec![whole]),
                    i.damage,
                    Kind::Unspecified,
                )
            })
            .collect();
        self.frame += 1;
        let (texture, drawn) = &mut self.buffers[self.frame % 2];
        let age = if *drawn == 0 { 0 } else { self.frame - *drawn };
        *drawn = self.frame;
        let mut fb = r.bind(texture).unwrap();
        self.tracker.render_output(r, &mut fb, age, &elements, [0., 0., 0., 1.]).unwrap();
        large
    }

    /// Draws for the output's next vblank and returns the vblank it was shown at.
    fn step(&mut self, r: &mut GlesRenderer, shared: &Shared, latch: f64) -> f64 {
        let i = self.output;
        let target = shared.next.lock().unwrap()[i].target;
        let start = shared.now();
        let (cpu, delay) = (thread_cpu(), run_delay());
        let upload = self.frame(r, shared, target / 1e3);
        let (cpu, delay) = (thread_cpu() - cpu, run_delay() - delay);
        let end = {
            let mut free = shared.gpu_free.lock().unwrap();
            *free = free.max(shared.now()) + shared.gpu_ms;
            *free
        };
        let mut next = shared.next.lock().unwrap();
        let missed = next[i].done(latch, cpu, shared.gpu_ms, end);
        let host_wait = (start - latch).max(0.) + delay;
        shared.records.lock().unwrap()[i].push(Record { at: start, cpu, upload, missed, lead: target - latch, host_wait });
        next[i].release
    }
}

fn show(scene: &mut Scene, surface: &WlSurface, texture: GlesTexture) {
    if let Some(l) = scene.layers.iter_mut().find(|l| l.surface == *surface) {
        l.damage.add([Rectangle::from_size(texture.size())]);
        l.spare = l.texture.replace(texture);
    }
}

/// Runs an output on this thread for the life of the process.
fn output_thread(context: EGLContext, shared: Arc<Shared>, output: usize, flips: channel::Sender<(usize, f64)>) {
    let mut r = renderer_on(context);
    let mut painter = Painter::new(&mut r, output);
    while !shared.stop.load(Relaxed) {
        let latch = plan(&shared.next.lock().unwrap(), shared.mode)[output];
        std::thread::sleep(shared.at(latch).saturating_duration_since(Instant::now()));
        let flip = painter.step(&mut r, &shared, latch);
        flips.send((output, flip)).unwrap();
    }
}

struct Drawer {
    renderer: GlesRenderer,
    painters: [Painter; 2],
    timer: Option<RegistrationToken>,
}

struct State {
    dh: DisplayHandle,
    handle: LoopHandle<'static, State>,
    compositor: CompositorState,
    xdg: XdgShellState,
    shm: ShmState,
    seats: SeatState<Self>,
    seat: Seat<Self>,
    toplevels: Vec<ToplevelSurface>,
    roles: Vec<(dwerg_surface_v1::DwergSurfaceV1, bool)>,
    shared: Arc<Shared>,
    /// With one thread, the drawing happens here.
    drawer: Option<Drawer>,
    worker: Option<mpsc::Sender<(WlSurface, WlBuffer, Option<GlesTexture>)>>,
    expected: usize,
    key_sent: bool,
    recording: Option<Instant>,
    /// Processor time of each wakeup of this thread that was not a frame.
    other: Vec<f64>,
    meter_commits: u32,
}

impl State {
    fn arm(&mut self) {
        let latches = plan(&self.shared.next.lock().unwrap(), self.shared.mode);
        let Some(drawer) = &mut self.drawer else { return };
        if let Some(old) = drawer.timer.take() {
            self.handle.remove(old);
        }
        let i = (latches[1] < latches[0]) as usize;
        let latch = latches[i];
        let timer = Timer::from_deadline(self.shared.at(latch));
        let token = self.handle.insert_source(timer, move |_, _, state| {
            let drawer = state.drawer.as_mut().unwrap();
            drawer.timer = None;
            let flip = drawer.painters[i].step(&mut drawer.renderer, &state.shared, latch);
            state.flip_at(i, flip);
            state.arm();
            TimeoutAction::Drop
        });
        self.drawer.as_mut().unwrap().timer = Some(token.unwrap());
    }

    fn flip_at(&mut self, output: usize, flip: f64) {
        let timer = Timer::from_deadline(self.shared.at(flip));
        self.handle
            .insert_source(timer, move |_, _, state| {
                state.not_a_frame(|state| state.flipped(output));
                TimeoutAction::Drop
            })
            .unwrap();
    }

    fn not_a_frame<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let before = thread_cpu();
        let r = f(self);
        if self.recording.is_some() {
            self.other.push(thread_cpu() - before);
        }
        r
    }

    fn flipped(&mut self, output: usize) {
        let now = self.shared.now() as u32;
        let scene = self.shared.scene.lock().unwrap();
        for l in scene.layers.iter().filter(|l| l.output() == output) {
            with_states(&l.surface, |s| {
                for callback in s.cached_state.get::<SurfaceAttributes>().current().frame_callbacks.drain(..) {
                    callback.done(now);
                }
            });
        }
        let shown = |name: &str| scene.layer(name).is_some_and(|l| l.texture.is_some());
        let ready = scene.layers.iter().filter(|l| l.texture.is_some()).count();
        let press = shown("panel") && !self.key_sent;
        drop(scene);
        if press {
            // f6 starts the shell's spectrum in a surface of its own.
            self.key_sent = true;
            let keyboard = self.seat.get_keyboard().unwrap();
            for state in [KeyState::Pressed, KeyState::Released] {
                let serial = SERIAL_COUNTER.next_serial();
                keyboard.input::<(), _>(self, (64u32 + 8).into(), state, serial, now, |_, _, _| FilterResult::Forward);
            }
        }
        if ready == self.expected && self.recording.is_none() {
            self.recording = Some(Instant::now() + Duration::from_secs(1));
        }
    }
}

impl CompositorHandler for State {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor
    }
    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<ClientState>().unwrap().0
    }
    fn commit(&mut self, surface: &WlSurface) {
        let assigned = with_states(surface, |s| s.cached_state.get::<SurfaceAttributes>().current().buffer.take());
        let Some(BufferAssignment::NewBuffer(buffer)) = assigned else {
            if let Some(w) = self.toplevels.iter().find(|w| w.wl_surface() == surface) {
                w.send_configure();
            }
            if let Some((role, configured)) =
                self.roles.iter_mut().find(|(r, _)| r.data::<RoleData>().unwrap().surface == *surface)
                && !std::mem::replace(configured, true)
            {
                let data = role.data::<RoleData>().unwrap();
                let (w, h) = *data.size.lock().unwrap();
                role.configure(SERIAL_COUNTER.next_serial().into(), w, h, 1);
                if data.name == "panel" {
                    let keyboard = self.seat.get_keyboard().unwrap();
                    keyboard.set_focus(self, Some(surface.clone()), SERIAL_COUNTER.next_serial());
                }
            }
            return;
        };
        let mut scene = self.shared.scene.lock().unwrap();
        let Some(layer) = scene.layers.iter_mut().find(|l| l.surface == *surface) else { return };
        self.meter_commits += (layer.name == "meter" && self.recording.is_some()) as u32;
        match &self.worker {
            Some(worker) if is_large(&buffer) => {
                worker.send((surface.clone(), buffer, layer.spare.take())).unwrap();
            }
            _ => {
                if let Some(unseen) = layer.pending.replace(buffer) {
                    unseen.release();
                }
            }
        }
    }
}

struct ClientState(CompositorClientState);
impl ClientData for ClientState {
    fn initialized(&self, _: ClientId) {}
    fn disconnected(&self, _: ClientId, _: DisconnectReason) {}
}
impl BufferHandler for State {
    fn buffer_destroyed(&mut self, _: &WlBuffer) {}
}
impl ShmHandler for State {
    fn shm_state(&self) -> &ShmState {
        &self.shm
    }
}
impl OutputHandler for State {}
impl SeatHandler for State {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;
    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seats
    }
    fn cursor_image(&mut self, _: &Seat<Self>, _: CursorImageStatus) {}
    fn focus_changed(&mut self, _: &Seat<Self>, _: Option<&WlSurface>) {}
}
impl XdgShellHandler for State {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg
    }
    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        self.add_layer(surface.wl_surface().clone(), "full".into());
        self.toplevels.push(surface);
    }
    fn new_popup(&mut self, _: PopupSurface, _: PositionerState) {}
    fn grab(&mut self, _: PopupSurface, _: WlSeat, _: Serial) {}
    fn reposition_request(&mut self, _: PopupSurface, _: PositionerState, _: u32) {}
}

impl State {
    fn add_layer(&mut self, surface: WlSurface, name: String) {
        self.shared.scene.lock().unwrap().layers.push(Layer {
            surface,
            name,
            id: Id::new(),
            pending: None,
            texture: None,
            spare: None,
            damage: DamageBag::default(),
        });
    }
}

struct ShellGlobal;
struct RoleData {
    name: String,
    surface: WlSurface,
    size: Mutex<(u32, u32)>,
}
impl GlobalDispatch2<dwerg_shell_v1::DwergShellV1, State> for ShellGlobal {
    fn bind(
        &self,
        _: &mut State,
        _: &DisplayHandle,
        _: &Client,
        resource: New<dwerg_shell_v1::DwergShellV1>,
        init: &mut DataInit<'_, State>,
    ) {
        init.init(resource, ShellGlobal);
    }
}
impl Dispatch2<dwerg_shell_v1::DwergShellV1, State> for ShellGlobal {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        _: &dwerg_shell_v1::DwergShellV1,
        request: dwerg_shell_v1::Request,
        _: &DisplayHandle,
        init: &mut DataInit<'_, State>,
    ) {
        if let dwerg_shell_v1::Request::GetSurface { id, surface, role } = request {
            give_role(&surface, "dwerg_surface_v1").unwrap();
            state.add_layer(surface.clone(), role.clone());
            let role = init.init(id, RoleData { name: role, surface, size: Mutex::new((0, 0)) });
            state.roles.push((role, false));
        }
    }
}
impl Dispatch2<dwerg_surface_v1::DwergSurfaceV1, State> for RoleData {
    fn request(
        &self,
        _: &mut State,
        _: &Client,
        _: &dwerg_surface_v1::DwergSurfaceV1,
        request: dwerg_surface_v1::Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, State>,
    ) {
        if let dwerg_surface_v1::Request::SetSize { width, height } = request {
            *self.size.lock().unwrap() = (width, height);
        }
    }
}
smithay::delegate_dispatch2!(State);

/// A renderer stays on the thread that made it, its context can be handed to one.
fn renderer_on(context: EGLContext) -> GlesRenderer {
    // SAFETY: the context is current on no other thread.
    unsafe {
        let mut capabilities = GlesRenderer::supported_capabilities(&context).unwrap();
        // Mesa's no-op driver has no fences and crashes on them.
        if noop() {
            capabilities.retain(|c| !matches!(c, Capability::ExportFence | Capability::Fencing));
        }
        GlesRenderer::with_capabilities(context, capabilities).unwrap()
    }
}

fn gradient(r: &mut GlesRenderer, size: (i32, i32)) -> (Id, GlesTexture, DamageBag<i32, BufferCoord>) {
    let pixels: Vec<u8> = (0..size.0 * size.1)
        .flat_map(|n| [(n % size.0 * 255 / size.0) as u8, (n / size.0 * 255 / size.1) as u8, 90, 255])
        .collect();
    (Id::new(), r.import_memory(&pixels, Fourcc::Abgr8888, size.into(), false).unwrap(), DamageBag::default())
}

fn run(mode: Mode, full: bool, seconds: f64, gpu_ms: f64, out: String) {
    let device = EGLDevice::enumerate().unwrap().find(EGLDevice::is_software).expect("Mesa's software EGL device");
    // SAFETY: no other display is made from this device, and each context below stays on one thread.
    let egl = unsafe { EGLDisplay::new(device).unwrap() };
    let context = EGLContext::new(&egl).unwrap();
    let count = if mode.threaded() { 2 } else { (mode == Mode::JointWorker) as usize };
    let mut others: Vec<EGLContext> = (0..count).map(|_| EGLContext::new_shared(&egl, &context).unwrap()).collect();
    let mut renderer = renderer_on(context);
    let own = [SIZES[0], SIZES[1], (1280, 800), (1280, 800), (388, 440)].map(|s| gradient(&mut renderer, s)).into();
    renderer.with_context(|gl| unsafe { gl.Flush() }).unwrap();

    let mut event_loop = EventLoop::<State>::try_new().unwrap();
    let handle = event_loop.handle();
    let display = Display::<State>::new().unwrap();
    let dh = display.handle();
    for (i, size) in SIZES.into_iter().enumerate() {
        let output = Output::new(
            format!("HEADLESS-{i}"),
            PhysicalProperties {
                size: (600, 340).into(),
                subpixel: Subpixel::None,
                make: "Dwerg".into(),
                model: "Headless".into(),
                serial_number: i.to_string(),
            },
        );
        output.create_global::<State>(&dh);
        let mode = OutputMode { size: size.into(), refresh: (1e6 / PERIODS[i]) as i32 };
        output.change_current_state(Some(mode), None, Some(OutputScale::Integer(SCALES[i])), Some((0, 0).into()));
    }
    let mut seats = SeatState::new();
    let mut seat = seats.new_wl_seat(&dh, "seat0");
    seat.add_keyboard(Default::default(), 400, 30).unwrap();
    let _outputs = OutputManagerState::new_with_xdg_output::<State>(&dh);
    let _viewporter = ViewporterState::new::<State>(&dh);
    dh.create_global::<State, dwerg_shell_v1::DwergShellV1, _>(1, ShellGlobal);

    let socket = ListeningSocketSource::with_name("dwerg-spike").unwrap();
    handle
        .insert_source(socket, |stream, _, state| {
            state.dh.insert_client(stream, Arc::new(ClientState(Default::default()))).unwrap();
        })
        .unwrap();
    handle
        .insert_source(Generic::new(display, Interest::READ, FdMode::Level), |_, display, state| {
            // SAFETY: the display is never dropped.
            state.not_a_frame(|state| unsafe { display.get_mut().dispatch_clients(state) })?;
            Ok(PostAction::Continue)
        })
        .unwrap();
    let (flips, flipped) = channel::channel();
    handle
        .insert_source(flipped, |event, _, state| {
            if let channel::Event::Msg((output, flip)) = event {
                state.flip_at(output, flip);
            }
        })
        .unwrap();

    let shared = Arc::new(Shared {
        epoch: Instant::now(),
        scene: Mutex::new(Scene { layers: Vec::new(), own, popup: Spring::at_rest(0.2) }),
        gpu_free: Mutex::new(0.),
        gpu_ms,
        next: Mutex::new([0, 1].map(|i| Next::new(PERIODS[i], 100. + 1.3 * i as f64))),
        mode,
        records: Default::default(),
        stop: AtomicBool::new(false),
    });
    let mut worker = None;
    if mode == Mode::JointWorker {
        let (send, jobs) = mpsc::channel::<(WlSurface, WlBuffer, Option<GlesTexture>)>();
        let (context, shared) = (others.pop().unwrap(), shared.clone());
        std::thread::spawn(move || {
            let mut r = renderer_on(context);
            for (surface, buffer, spare) in jobs {
                let texture = upload(&mut r, &buffer, spare);
                show(&mut shared.scene.lock().unwrap(), &surface, texture);
            }
        });
        worker = Some(send);
    }
    let mut state = State {
        compositor: CompositorState::new::<State>(&dh),
        xdg: XdgShellState::new::<State>(&dh),
        shm: ShmState::new::<State>(&dh, vec![]),
        dh,
        handle,
        seats,
        seat,
        toplevels: Vec::new(),
        roles: Vec::new(),
        shared: shared.clone(),
        drawer: None,
        worker,
        expected: 3 + full as usize,
        key_sent: false,
        recording: None,
        other: Vec::new(),
        meter_commits: 0,
    };
    // The shell's popup is what the material on the first output lies under.
    let ready = |state: &mut State| state.shared.scene.lock().unwrap().layer("popup").is_some_and(|l| l.pending.is_some());
    while !ready(&mut state) {
        event_loop.dispatch(Some(Duration::from_millis(20)), &mut state).unwrap();
        state.dh.flush_clients().unwrap();
    }
    let now = shared.now();
    *shared.next.lock().unwrap() = [0, 1].map(|i| Next::new(PERIODS[i], now + 1.3 * i as f64));
    let mut threads = Vec::new();
    if mode.threaded() {
        for (i, context) in others.drain(..).enumerate() {
            let (shared, flips) = (shared.clone(), flips.clone());
            let output = std::thread::Builder::new().name(format!("output-{i}"));
            threads.push(output.spawn(move || output_thread(context, shared, i, flips)).unwrap());
        }
    } else {
        let painters = [Painter::new(&mut renderer, 0), Painter::new(&mut renderer, 1)];
        state.drawer = Some(Drawer { renderer, painters, timer: None });
        state.arm();
    }
    while state.recording.is_none_or(|from| from.elapsed().as_secs_f64() < seconds) {
        event_loop.dispatch(Some(Duration::from_millis(20)), &mut state).unwrap();
        state.dh.flush_clients().unwrap();
    }
    let from = state.recording.unwrap().duration_since(shared.epoch).as_secs_f64() * 1e3;
    let records = shared.records.lock().unwrap();
    let of = |i: usize| records[i].iter().filter(move |r| r.at >= from);
    let list = |i: usize, f: fn(&Record) -> f64| of(i).map(f).collect::<Vec<f64>>();
    let quantiles = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        let q = |q: f64| v.get(((v.len().max(1) - 1) as f64 * q).round() as usize).copied().unwrap_or(0.);
        json!({"n": v.len(), "p50": q(0.5), "p95": q(0.95), "p99": q(0.99), "max": q(1.)})
    };
    let result = json!({
        "outputs": Vec::from([0, 1].map(|i| json!({
            "frames": of(i).count(),
            "missed": of(i).map(|r| r.missed).sum::<u32>(),
            "missed_with_no_wait_for_the_host": of(i).filter(|r| r.host_wait < 0.3).map(|r| r.missed).sum::<u32>(),
            "frames_with_no_wait_for_the_host": of(i).filter(|r| r.host_wait < 0.3).count(),
            "cpu_ms": quantiles(list(i, |r| r.cpu)),
            "large_upload_ms": quantiles(list(i, |r| r.upload)),
            "latch_before_vblank_ms": quantiles(list(i, |r| r.lead)),
            "host_wait_ms": quantiles(list(i, |r| r.host_wait)),
        }))),
        "main_thread_besides_frames_ms": quantiles(state.other.clone()),
        "spectrum_commits_per_s": state.meter_commits as f64 / (seconds + 1.),
        "samples": {
            "frame": Vec::from([0, 1].map(|i| list(i, |r| r.cpu - r.upload))),
            "upload": Vec::from([0, 1].map(|i| list(i, |r| r.upload))),
            "other": state.other,
            "other_per_s": state.other.len() as f64 / (seconds + 1.),
        },
    });
    std::fs::write(out, result.to_string()).unwrap();
    // Mesa's own clean-up at exit must not meet a thread that still draws.
    drop(records);
    shared.stop.store(true, Relaxed);
    threads.into_iter().for_each(|t| t.join().unwrap());
    std::process::exit(0);
}

/// The costs of all runs in one pool. The drawing is the same code in every mode, so a run that the host
/// disturbed more must not count against its mode. The worker's run has no uploads on an output's thread.
fn costs(runs: &[(&str, &str)]) -> Costs {
    let mut all = Costs::default();
    for (name, path) in runs {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let list = |v: &Value| v.as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect::<Vec<_>>();
        let s = &v["samples"];
        for i in 0..2 {
            all.frame[i].extend(list(&s["frame"][i]));
            if *name != "joint-worker" {
                all.upload[i].extend(list(&s["upload"][i]));
            }
        }
        all.other.extend(list(&s["other"]));
        all.other_per_s += s["other_per_s"].as_f64().unwrap() / runs.len() as f64;
    }
    all
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let mode = |name: &str| Mode::ALL.iter().find(|m| m.0 == name).expect("a mode").1;
    match words[..] {
        ["run", name, full, seconds, gpu, out] => {
            run(mode(name), full == "1", seconds.parse().unwrap(), gpu.parse().unwrap(), out.into())
        }
        ["replay", minutes, ref runs @ ..] => {
            // Each argument is `<mode>=<run.json>`.
            let mut modes = serde_json::Map::new();
            let runs: Vec<_> = runs.iter().map(|r| r.split_once('=').unwrap()).collect();
            let all = costs(&runs);
            let calm = all.without_the_slowest(0.01);
            for (name, _) in &runs {
                let mut rows = Vec::new();
                for (costs, slowest) in [(&all, "kept"), (&calm, "left out")] {
                    for cpu in [1., 2.] {
                        for gpu in [0.75, 1.5, 2.5] {
                            let r = replay(costs, mode(name), [gpu; 2], cpu, minutes.parse().unwrap());
                            rows.push(json!({"slowest_1_percent": slowest, "gpu_ms": gpu, "cpu_times": cpu, "result": r}));
                        }
                    }
                }
                modes.insert(name.to_string(), rows.into());
            }
            println!("{}", json!({"margin_ms": MARGIN, "replay": modes}));
        }
        _ => panic!("run <mode> <full> <seconds> <gpu ms> <out.json> | replay <minutes> <mode>=<run.json>..."),
    }
}
