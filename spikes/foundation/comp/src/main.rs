//! A headless compositor for the foundation spike: Smithay's GLES renderer on Mesa's software EGL
//! device, one 1920x1080 output with a simulated 120 Hz vblank, two client windows, and shell
//! surfaces it places and animates itself. Driven over a unix socket, one command per line.
mod proto;
mod spring;

use std::{
    cell::RefCell,
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use proto::{dwerg_shell_v1, dwerg_surface_v1};
use smithay::{
    backend::{
        allocator::Fourcc,
        egl::{EGLContext, EGLDevice, EGLDisplay},
        input::KeyState,
        renderer::{
            Bind, ExportMem, Offscreen, Texture,
            damage::OutputDamageTracker,
            element::{
                Kind, render_elements,
                solid::{SolidColorBuffer, SolidColorRenderElement},
                surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
                utils::RescaleRenderElement,
            },
            gles::{GlesRenderer, GlesTexture},
            utils::{on_commit_buffer_handler, with_renderer_surface_state},
        },
    },
    desktop::utils::{OutputPresentationFeedback, send_frames_surface_tree, take_presentation_feedback_surface_tree},
    input::{Seat, SeatHandler, SeatState, keyboard::FilterResult, pointer::CursorImageStatus},
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::{
        calloop::{
            EventLoop, Interest, LoopHandle, Mode as FdMode, PostAction,
            generic::Generic,
            timer::{TimeoutAction, Timer},
        },
        wayland_protocols::wp::presentation_time::server::wp_presentation_feedback,
        wayland_server::{
            Client, DataInit, Display, DisplayHandle, New, Resource,
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::{wl_buffer::WlBuffer, wl_seat::WlSeat, wl_surface::WlSurface},
        },
    },
    utils::{Clock, Monotonic, Physical, Point, Rectangle, SERIAL_COUNTER, Scale, Serial, Size, Transform},
    wayland::{
        Dispatch2, GlobalDispatch2,
        buffer::BufferHandler,
        compositor::{CompositorClientState, CompositorHandler, CompositorState, give_role},
        output::{OutputHandler, OutputManagerState},
        presentation::{PresentationState, Refresh},
        shell::xdg::{PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState},
        shm::{ShmHandler, ShmState},
        socket::ListeningSocketSource,
        viewporter::ViewporterState,
    },
};
use spring::Spring;

const W: i32 = 1920;
const H: i32 = 1080;
const PERIOD: Duration = Duration::from_nanos(8_333_333);

render_elements! {
    Elem<=GlesRenderer>;
    Surface=RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>,
    Solid=SolidColorRenderElement,
}

#[derive(Default)]
struct ClientState {
    compositor: CompositorClientState,
}
impl ClientData for ClientState {
    fn initialized(&self, _: ClientId) {}
    fn disconnected(&self, _: ClientId, _: DisconnectReason) {}
}

struct ShellSurface {
    role: dwerg_surface_v1::DwergSurfaceV1,
    surface: WlSurface,
    configured: bool,
    open: Spring,
}

struct RoleData {
    name: String,
    surface: WlSurface,
    size: Mutex<(u32, u32)>,
}
struct ShellGlobal;

/// One rendered frame.
struct Frame {
    at: Instant,
    cpu: Duration,
    submit: Duration,
    total: Duration,
    damage: i64,
}

struct Buffer {
    texture: GlesTexture,
    drawn: usize,
}

struct State {
    dh: DisplayHandle,
    handle: LoopHandle<'static, State>,
    compositor: CompositorState,
    xdg: XdgShellState,
    shm: ShmState,
    seats: SeatState<Self>,
    seat: Seat<Self>,
    output: Output,
    clock: Clock<Monotonic>,
    epoch: Instant,

    renderer: GlesRenderer,
    tracker: OutputDamageTracker,
    buffers: [Buffer; 2],
    frame: usize,
    background: SolidColorBuffer,

    windows: Vec<ToplevelSurface>,
    shell: HashMap<String, ShellSurface>,
    overview: Spring,
    client_anim: bool,

    /// Set from a frame's submission until its simulated vblank.
    in_flight: Option<OutputPresentationFeedback>,
    waiting: bool,
    dirty: bool,
    last_vblank: Instant,
    seq: u64,

    frames: Vec<Frame>,
    /// A key's time and what it was, until the first frame that changed anything.
    probe: Option<Instant>,
    probed: Vec<[f64; 3]>,
    /// When something was asked to open or close.
    toggles: Vec<Instant>,
    wakes: u64,
}

fn thread_cpu() -> Duration {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::ThreadCPUTime);
    Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
}

fn has_buffer(surface: &WlSurface) -> bool {
    with_renderer_surface_state(surface, |s| s.buffer().is_some()).unwrap_or(false)
}

impl State {
    fn secs(&self, at: Instant) -> f64 {
        at.saturating_duration_since(self.epoch).as_secs_f64()
    }

    /// The vblank the next frame lands on.
    fn next_vblank(&self) -> Instant {
        let now = Instant::now();
        let behind = now.saturating_duration_since(self.last_vblank).as_nanos() / PERIOD.as_nanos();
        self.last_vblank + PERIOD * (behind as u32 + 1)
    }

    fn animating(&self, t: f64) -> bool {
        !self.overview.done(t) || self.shell.values().any(|s| !s.open.done(t))
    }

    fn damage(&mut self) {
        self.dirty = true;
        if !self.waiting {
            self.render();
        }
    }

    fn elements(&mut self, t: f64) -> Vec<Elem> {
        let mut out = Vec::new();
        let overview = self.overview.value(t).clamp(0., 1.);
        let renderer = &mut self.renderer;
        let mut push = |surface: &WlSurface, at: Point<i32, Physical>, scale: f64, alpha: f32| {
            let list: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                render_elements_from_surface_tree(renderer, surface, at, 1.0, alpha, Kind::Unspecified);
            out.extend(list.into_iter().map(|e| Elem::Surface(RescaleRenderElement::from_element(e, at, scale))));
        };
        if let Some(s) = self.shell.get("popup") {
            let p = s.open.value(t).clamp(0., 1.);
            if p > 0. {
                let scale = 0.9 + 0.1 * p;
                let at = (W - 12 - (388. * scale) as i32, 40);
                push(&s.surface, at.into(), scale, p as f32);
            }
        }
        if let Some(s) = self.shell.get("meter") {
            push(&s.surface, (1100, 4).into(), 1., 1.);
        }
        if let Some(s) = self.shell.get("panel") {
            push(&s.surface, (0, 0).into(), 1., 1.);
        }
        if let Some(s) = self.shell.get("dash")
            && overview > 0.
        {
            push(&s.surface, ((W - 624) / 2, H - (108. * overview) as i32).into(), 1., 1.);
        }
        for (i, w) in self.windows.iter().enumerate().rev() {
            let from = (160. + 240. * i as f64, 80. + 120. * i as f64, 1.);
            let to = (100. + 880. * i as f64, 260., 0.65);
            let at = |a: f64, b: f64| a + (b - a) * overview;
            push(w.wl_surface(), (at(from.0, to.0) as i32, at(from.1, to.1) as i32).into(), at(1., to.2), 1.);
        }
        out.push(Elem::Solid(SolidColorRenderElement::from_buffer(
            &self.background,
            (0, 0),
            1.0,
            1.0,
            Kind::Unspecified,
        )));
        out
    }

    fn render(&mut self) {
        self.dirty = false;
        let start = Instant::now();
        let cpu = thread_cpu();
        let target = self.next_vblank();
        let t = self.secs(target);
        let elements = self.elements(t);
        self.frame += 1;
        let index = self.frame % 2;
        let drawn = self.buffers[index].drawn;
        let age = if drawn == 0 { 0 } else { self.frame - drawn };
        let mut fb = self.renderer.bind(&mut self.buffers[index].texture).unwrap();
        let result =
            self.tracker.render_output(&mut self.renderer, &mut fb, age, &elements, [0.1, 0.1, 0.1, 1.0]).unwrap();
        let damage = result.damage.map(|d| d.iter().map(|r| r.size.w as i64 * r.size.h as i64).sum::<i64>());
        let states = result.states;
        let submit = start.elapsed();
        let cpu = thread_cpu() - cpu;
        if damage.is_some() {
            result.sync.wait().ok();
        }
        drop(fb);
        let Some(damage) = damage else {
            // Nothing changed: the frame is not shown, and callbacks still go out at the refresh
            // rate, so a client that commits without damage cannot spin.
            self.frame -= 1;
            self.wait(target, None);
            return;
        };
        self.buffers[index].drawn = self.frame;
        self.frames.push(Frame { at: start, cpu, submit, total: start.elapsed(), damage });
        if let Some(at) = self.probe.take() {
            let ready = Instant::now();
            let mut shown = target;
            while shown < ready {
                shown += PERIOD;
            }
            self.probed.push([ms(start.saturating_duration_since(at)), ms(ready - at), ms(shown - at)]);
        }
        let mut feedback = OutputPresentationFeedback::new(&self.output);
        for surface in self.visible() {
            take_presentation_feedback_surface_tree(
                &surface,
                &mut feedback,
                |_, _| Some(self.output.clone()),
                |_, _| wp_presentation_feedback::Kind::Vsync,
            );
        }
        let _ = states;
        self.wait(target, Some(feedback));
    }

    fn visible(&self) -> Vec<WlSurface> {
        self.windows
            .iter()
            .map(|w| w.wl_surface().clone())
            .chain(
                self.shell
                    .iter()
                    .filter(|(name, s)| match name.as_str() {
                        "popup" => s.open.target() > 0. || s.open.value(self.secs(Instant::now())) > 0.,
                        _ => true,
                    })
                    .map(|(_, s)| s.surface.clone()),
            )
            .collect()
    }

    fn wait(&mut self, target: Instant, feedback: Option<OutputPresentationFeedback>) {
        self.waiting = true;
        self.in_flight = feedback;
        let deadline = target.max(Instant::now());
        self.handle
            .insert_source(Timer::from_deadline(deadline), move |_, _, state| {
                state.vblank(target);
                TimeoutAction::Drop
            })
            .unwrap();
    }

    fn vblank(&mut self, at: Instant) {
        self.waiting = false;
        self.last_vblank = at;
        self.seq += 1;
        let now = Duration::from(self.clock.now());
        if let Some(mut feedback) = self.in_flight.take() {
            feedback.presented::<_, Monotonic>(
                now,
                Refresh::fixed(PERIOD),
                self.seq,
                wp_presentation_feedback::Kind::Vsync,
            );
        }
        for surface in self.visible() {
            send_frames_surface_tree(&surface, &self.output, now, None, |_, _| Some(self.output.clone()));
        }
        if self.dirty || self.animating(self.secs(at)) {
            self.render();
        }
    }

    fn set_popup(&mut self, open: bool) {
        let t = self.secs(Instant::now());
        let instant = self.client_anim;
        if let Some(s) = self.shell.get_mut("popup") {
            if instant {
                s.open.jump(if open { 1. } else { s.open.value(t) });
            } else {
                s.open.retarget(t, if open { 1. } else { 0. });
            }
        }
        self.damage();
    }

    fn set_overview(&mut self, open: bool) {
        let t = self.secs(Instant::now());
        self.overview.retarget(t, if open { 1. } else { 0. });
        self.damage();
    }

    fn key(&mut self, code: u32) {
        let keyboard = self.seat.get_keyboard().unwrap();
        for state in [KeyState::Pressed, KeyState::Released] {
            let time = self.epoch.elapsed().as_millis() as u32;
            let serial = SERIAL_COUNTER.next_serial();
            let bound = keyboard.input::<(), _>(self, (code + 8).into(), state, serial, time, |_, _, _| {
                // Super opens the overview, f4 the popup, without asking the shell.
                if code == 125 || code == 62 { FilterResult::Intercept(()) } else { FilterResult::Forward }
            });
            if bound.is_some() && state == KeyState::Pressed {
                match code {
                    125 => self.set_overview(self.overview.target() == 0.),
                    _ => self.set_popup(self.shell.get("popup").is_some_and(|s| s.open.target() == 0.)),
                }
            }
        }
    }

    fn command(&mut self, line: &str) -> String {
        let mut words = line.split_whitespace();
        let word = words.next().unwrap_or_default();
        let arg = words.next().unwrap_or_default();
        match word {
            // `key <code> <CLOCK_MONOTONIC ns the driver sent it at>`
            "key" => {
                let sent = words.next().and_then(|s| s.parse::<u64>().ok());
                let now = Duration::from(self.clock.now()).as_nanos() as u64;
                let lag = Duration::from_nanos(sent.map_or(0, |s| now.saturating_sub(s)));
                self.probe = Some(Instant::now() - lag);
                let code = arg.parse().unwrap();
                if matches!(code, 125 | 60 | 62) {
                    self.toggles.push(Instant::now());
                }
                self.key(code);
            }
            "popup" => self.set_popup(arg == "1"),
            "overview" => self.set_overview(arg == "1"),
            "progress" => {
                self.overview.jump(arg.parse().unwrap());
                self.damage();
            }
            "client-anim" => self.client_anim = arg == "1",
            "ready" => {
                let shell = self.shell.values().filter(|s| has_buffer(&s.surface)).count();
                let windows = self.windows.iter().filter(|w| has_buffer(w.wl_surface())).count();
                return format!("{{\"shell\":{shell},\"windows\":{windows}}}");
            }
            "reset" => {
                self.frames.clear();
                self.probed.clear();
                self.toggles.clear();
                self.probe = None;
                self.wakes = 0;
            }
            "stats" => return self.stats(),
            "shot" => self.shot(arg),
            "quit" => std::process::exit(0),
            _ => return "{\"error\":\"unknown\"}".into(),
        }
        "{}".into()
    }

    /// The longest time without a new frame in the 250 ms after something was asked to move.
    fn stall(&self, from: Instant) -> f64 {
        let end = from + Duration::from_millis(250);
        let mut last = from;
        let mut worst = Duration::ZERO;
        for at in self.frames.iter().map(|f| f.at).filter(|at| (from..end).contains(at)).chain([end]) {
            worst = worst.max(at - last);
            last = at;
        }
        ms(worst)
    }

    fn stats(&self) -> String {
        let pick = |mut v: Vec<f64>| {
            v.sort_by(f64::total_cmp);
            let q = |q: f64| v.get(((v.len().max(1) - 1) as f64 * q).round() as usize).copied().unwrap_or(0.);
            serde_json::json!({"n": v.len(), "p50": q(0.5), "p95": q(0.95), "max": q(1.)})
        };
        let of = |f: fn(&Frame) -> Duration| pick(self.frames.iter().map(|x| ms(f(x))).collect());
        serde_json::json!({
            "cpu_ms": of(|f| f.cpu),
            "submit_ms": of(|f| f.submit),
            "total_ms": of(|f| f.total),
            "interval_ms": pick(self.frames.windows(2).map(|w| ms(w[1].at - w[0].at)).filter(|d| *d < 1000.).collect()),
            "damage_mpx": pick(self.frames.iter().map(|f| f.damage as f64 / 1e6).collect()),
            "key_to_start_ms": pick(self.probed.iter().map(|p| p[0]).collect()),
            "key_to_ready_ms": pick(self.probed.iter().map(|p| p[1]).collect()),
            "key_to_scanout_ms": pick(self.probed.iter().map(|p| p[2]).collect()),
            "stall_ms": pick(self.toggles.iter().map(|t| self.stall(*t)).collect()),
            "loop_wakes": self.wakes,
        })
        .to_string()
    }

    fn shot(&mut self, path: &str) {
        let texture = &mut self.buffers[self.frame % 2].texture;
        let size = texture.size();
        let fb = self.renderer.bind(texture).unwrap();
        let map = self.renderer.copy_framebuffer(&fb, Rectangle::from_size(size), Fourcc::Abgr8888).unwrap();
        let bytes = self.renderer.map_texture(&map).unwrap();
        let file = std::fs::File::create(path).unwrap();
        let mut png = png::Encoder::new(file, W as u32, H as u32);
        png.set_color(png::ColorType::Rgba);
        png.write_header().unwrap().write_image_data(bytes).unwrap();
    }
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.
}

impl CompositorHandler for State {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor
    }
    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<ClientState>().unwrap().compositor
    }
    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        if let Some(w) = self.windows.iter().find(|w| w.wl_surface() == surface)
            && !has_buffer(surface)
        {
            w.send_configure();
            return;
        }
        if let Some(s) = self.shell.values_mut().find(|s| s.surface == *surface)
            && !s.configured
        {
            s.configured = true;
            let (w, h) = *s.role.data::<RoleData>().unwrap().size.lock().unwrap();
            s.role.configure(SERIAL_COUNTER.next_serial().into(), w, h, 1);
            if s.role.data::<RoleData>().unwrap().name == "panel" {
                let keyboard = self.seat.get_keyboard().unwrap();
                keyboard.set_focus(self, Some(surface.clone()), SERIAL_COUNTER.next_serial());
            }
            return;
        }
        if self.visible().contains(surface) {
            self.damage();
        }
    }
    fn destroyed(&mut self, surface: &WlSurface) {
        self.windows.retain(|w| w.wl_surface() != surface);
        self.shell.retain(|_, s| s.surface != *surface);
        self.damage();
    }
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
        self.windows.push(surface);
    }
    fn new_popup(&mut self, _: PopupSurface, _: PositionerState) {}
    fn grab(&mut self, _: PopupSurface, _: WlSeat, _: Serial) {}
    fn reposition_request(&mut self, _: PopupSurface, _: PositionerState, _: u32) {}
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
            let data = RoleData { name: role.clone(), surface: surface.clone(), size: Mutex::new((0, 0)) };
            let id = init.init(id, data);
            let open = Spring::at_rest(if role == "popup" { 0. } else { 1. });
            state.shell.insert(role, ShellSurface { role: id, surface, configured: false, open });
        }
    }
}
impl Dispatch2<dwerg_surface_v1::DwergSurfaceV1, State> for RoleData {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        _: &dwerg_surface_v1::DwergSurfaceV1,
        request: dwerg_surface_v1::Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, State>,
    ) {
        match request {
            dwerg_surface_v1::Request::SetSize { width, height } => *self.size.lock().unwrap() = (width, height),
            dwerg_surface_v1::Request::SetVisible { visible } => state.set_popup(visible != 0),
            _ => {}
        }
    }
    fn destroyed(&self, state: &mut State, _: ClientId, _: &dwerg_surface_v1::DwergSurfaceV1) {
        state.shell.retain(|_, s| s.surface != self.surface);
        state.damage();
    }
}
smithay::delegate_dispatch2!(State);

fn renderer() -> GlesRenderer {
    let device = EGLDevice::enumerate().unwrap().find(EGLDevice::is_software).expect("Mesa's software EGL device");
    // SAFETY: the device outlives the display, and the context is current on this thread only.
    unsafe { GlesRenderer::new(EGLContext::new(&EGLDisplay::new(device).unwrap()).unwrap()).unwrap() }
}

fn control(handle: &LoopHandle<'static, State>, path: &str) {
    std::fs::remove_file(path).ok();
    let listener = UnixListener::bind(path).unwrap();
    handle
        .insert_source(Generic::new(listener, Interest::READ, FdMode::Level), |_, listener, state| {
            let (stream, _) = listener.accept()?;
            let reader = RefCell::new(BufReader::new(stream.try_clone()?));
            let source = Generic::new(stream, Interest::READ, FdMode::Level);
            state
                .handle
                .insert_source(source, move |_, stream, state| {
                    let mut line = String::new();
                    if reader.borrow_mut().read_line(&mut line)? == 0 {
                        return Ok(PostAction::Remove);
                    }
                    let reply = state.command(&line);
                    let mut out: &UnixStream = stream;
                    writeln!(out, "{reply}")?;
                    Ok(PostAction::Continue)
                })
                .unwrap();
            Ok(PostAction::Continue)
        })
        .unwrap();
}

fn main() {
    let mut event_loop = EventLoop::<State>::try_new().unwrap();
    let handle = event_loop.handle();
    let display = Display::<State>::new().unwrap();
    let dh = display.handle();

    let mut gles = renderer();
    let size: Size<i32, Physical> = (W, H).into();
    let mut buffer = || Buffer { texture: gles.create_buffer(Fourcc::Abgr8888, (W, H).into()).unwrap(), drawn: 0 };
    let buffers = [buffer(), buffer()];

    let output = Output::new(
        "HEADLESS-1".into(),
        PhysicalProperties {
            size: (600, 340).into(),
            subpixel: Subpixel::None,
            make: "Dwerg".into(),
            model: "Headless".into(),
            serial_number: "0".into(),
        },
    );
    output.create_global::<State>(&dh);
    let mode = Mode { size, refresh: 120_000 };
    output.change_current_state(Some(mode), Some(Transform::Normal), None, Some((0, 0).into()));
    output.set_preferred(mode);

    let clock = Clock::new();
    let mut seats = SeatState::new();
    let mut seat = seats.new_wl_seat(&dh, "seat0");
    seat.add_keyboard(Default::default(), 400, 30).unwrap();
    seat.add_pointer();
    let _outputs = OutputManagerState::new_with_xdg_output::<State>(&dh);
    let _viewporter = ViewporterState::new::<State>(&dh);
    let _presentation = PresentationState::new::<State>(&dh, clock.id() as u32);
    dh.create_global::<State, dwerg_shell_v1::DwergShellV1, _>(1, ShellGlobal);

    let socket = ListeningSocketSource::with_name("dwerg-spike").unwrap();
    handle
        .insert_source(socket, |stream, _, state| {
            state.dh.insert_client(stream, Arc::new(ClientState::default())).unwrap();
        })
        .unwrap();
    handle
        .insert_source(Generic::new(display, Interest::READ, FdMode::Level), |_, display, state| {
            // SAFETY: the display is never dropped.
            unsafe { display.get_mut().dispatch_clients(state)? };
            Ok(PostAction::Continue)
        })
        .unwrap();
    control(&handle, &std::env::args().nth(1).expect("control socket path"));

    let mut state = State {
        compositor: CompositorState::new::<State>(&dh),
        xdg: XdgShellState::new::<State>(&dh),
        shm: ShmState::new::<State>(&dh, vec![]),
        dh,
        handle,
        seats,
        seat,
        output,
        clock,
        epoch: Instant::now(),
        renderer: gles,
        tracker: OutputDamageTracker::new(size, Scale::from(1.0), Transform::Normal),
        buffers,
        frame: 0,
        background: SolidColorBuffer::new((W, H), [0.12, 0.16, 0.24, 1.0]),
        windows: Vec::new(),
        shell: HashMap::new(),
        overview: Spring::at_rest(0.),
        client_anim: false,
        in_flight: None,
        waiting: false,
        dirty: false,
        last_vblank: Instant::now(),
        seq: 0,
        frames: Vec::new(),
        probe: None,
        probed: Vec::new(),
        toggles: Vec::new(),
        wakes: 0,
    };
    event_loop
        .run(None, &mut state, |state| {
            state.wakes += 1;
            state.dh.flush_clients().ok();
        })
        .unwrap();
}
