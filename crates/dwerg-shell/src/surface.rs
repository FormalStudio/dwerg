//! GPUI windows with a role of `dwerg_shell_v1`.
//!
//! [`open_surface`] makes one. GPUI draws it, and the size, the acknowledgements, the visibility and menus go by
//! themselves. What a part of the shell wants to know beyond that comes to its listener as a [`SurfaceEvent`], and what
//! it wants to say goes through [`Surface::role`], the protocol's own object. `docs/PROTOCOL.md` has the rules.
//!
//! The model of the desktop comes from [`desktop`].

pub(crate) mod clipboard;

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    fmt,
    future::poll_fn,
    os::fd::OwnedFd,
    rc::Rc,
    sync::Arc,
    task::{Context, Poll},
};

use anyhow::{Context as _, anyhow};
use dwerg_protocol::client::{
    dwerg_desktop_v1::DwergDesktopV1,
    dwerg_drag_v1::DwergDragV1,
    dwerg_input_method_v1::DwergInputMethodV1,
    dwerg_lock_v1::{DwergLockV1, Event as LockEvent},
    dwerg_shell_v1::DwergShellV1,
    dwerg_surface_v1::{self, DwergSurfaceV1, Visibility},
};
use dwerg_protocol::origin::client::{
    dwerg_open_origin_manager_v1::DwergOpenOriginManagerV1, dwerg_open_origin_v1::DwergOpenOriginV1,
};
use dwerg_ui::gpui::{
    AnyWindowHandle, App, AsyncApp, Bounds, DisplayId, Entity, Global, Pixels, Point, Render, SharedString, Size,
    Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, WindowVisibility, point, px, size,
};
use nd_gpui::gpui_linux::{SurfaceRoleContext, SurfaceRoleEvents, SurfaceRoleObject, surface_role};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
    backend::{Backend, ObjectData, ObjectId, protocol::Message},
    delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_callback::{self, WlCallback},
        wl_display,
        wl_registry::WlRegistry,
        wl_seat::WlSeat,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::{
    ext::idle_notify::v1::client::{
        ext_idle_notification_v1::{self, ExtIdleNotificationV1},
        ext_idle_notifier_v1::ExtIdleNotifierV1,
    },
    xdg::{
        activation::v1::client::{
            xdg_activation_token_v1::{self, XdgActivationTokenV1},
            xdg_activation_v1::XdgActivationV1,
        },
        shell::client::xdg_popup::XdgPopup,
    },
};

use crate::parts::{self, Part};

pub use dwerg_protocol::client::{
    dwerg_desktop_v1::Event as DesktopEvent,
    dwerg_drag_v1::Event as DragEvent,
    dwerg_input_method_v1::{Event as TypingEvent, KeyState, Modifiers, Purpose, Way},
    dwerg_shell_v1::Role,
    dwerg_surface_v1::{Placement, Reason, State},
};

/// What a new surface is.
#[derive(Clone, Debug)]
pub struct SurfaceOptions {
    /// Its role.
    pub role: Role,
    /// Its name among those of the role, or empty for a role with one surface on each output.
    pub name: SharedString,
    /// The output it stays on, or nothing for one that goes with the output in use.
    pub display: Option<DisplayId>,
    /// The size to ask for. 0 is as much as there is room for, like a panel's width.
    pub size: Size<Pixels>,
}

/// What the compositor says about a surface. What GPUI takes care of is not among it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SurfaceEvent {
    /// The largest size it can have.
    Bounds(Size<Pixels>),
    /// The part of a panel that the display does not show, in the panel's coordinates.
    Notch(Bounds<Pixels>),
    /// It is about to open and needs a current picture, which [`Surface::ready`] with this number announces.
    Update(u32),
    /// It has begun to open.
    Opened(Reason),
    /// It has begun to close.
    Closed(Reason),
    /// The motion is over.
    Settled(State),
    /// A number of `set_track` is at its value.
    Arrived(u32),
    /// Where it came to rest among the outputs.
    Position(i32, i32),
    /// Whether it can be seen, which it can not behind the lock or on a display that is off.
    Seen(bool),
}

/// A window with a role. A clone is the same surface, and the window lives until it is removed or its output is gone.
#[derive(Clone)]
pub struct Surface {
    window: AnyWindowHandle,
    role: DwergSurfaceV1,
    surface: WlSurface,
    asked: Rc<Cell<Size<Pixels>>>,
}

impl fmt::Debug for Surface {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.role.id().fmt(f)
    }
}

impl Surface {
    pub(crate) fn wayland(&self) -> &WlSurface {
        &self.surface
    }

    pub(crate) fn child(
        &self,
        cx: &App,
    ) -> anyhow::Result<
        impl Fn(&WlSurface) -> anyhow::Result<wayland_client::protocol::wl_subsurface::WlSubsurface> + use<>,
    > {
        let link = cx.global::<Link>().0.borrow();
        let wayland = link.wayland.as_ref().context("the parent window is gone")?;
        let queue = wayland.queue.clone();
        let globals = wayland.globals.clone();
        let parent = self.surface.clone();
        Ok(move |child: &WlSurface| {
            let compositor: wayland_client::protocol::wl_subcompositor::WlSubcompositor =
                globals.bind(&queue, 1..=1, ())?;
            let sub = compositor.get_subsurface(child, &parent, &queue, ());
            compositor.destroy();
            sub.set_desync();
            Ok(sub)
        })
    }

    /// GPUI's window.
    pub fn window(&self) -> AnyWindowHandle {
        self.window
    }

    /// The protocol's object, for requests that have no method here. `set_size` and `ack_configure` are GPUI's, which
    /// sends the first when the window is resized.
    pub fn role(&self) -> &DwergSurfaceV1 {
        &self.role
    }

    /// Opens it with the picture it has. A view that changed first opens itself from `Window::on_next_frame`.
    pub fn open(&self) {
        self.role.open();
        self.surface.commit();
    }

    /// Closes it.
    pub fn close(&self) {
        self.role.close();
    }

    /// Closes a dialog that the user has not answered, who may still be writing in it.
    pub fn withdraw(&self) {
        self.role.withdraw();
    }

    /// Says that the picture GPUI draws next has everything that was known before an [`SurfaceEvent::Update`].
    pub fn ready(&self, serial: u32) {
        self.role.ready(serial);
    }

    /// Takes the keyboard while visible, or releases it. For the panel, dash, banner and headphones chip.
    pub fn set_keyboard(&self, on: bool) {
        self.role.set_keyboard(on.into());
        wayland_flush(&self.role);
    }

    /// The compositor may still be answering an earlier request, or have less room than this.
    pub(crate) fn asked(&self) -> Size<Pixels> {
        self.asked.get()
    }

    pub(crate) fn fit(&self, window: &mut Window, wanted: Size<Pixels>) -> bool {
        let room = viewport(wanted);
        if self.asked() == room {
            return false;
        }
        window.resize(room);
        true
    }

    /// Asks for another height, and for all the width there is. With `skips` the size that comes next is still for the
    /// height before, and nothing is drawn for it.
    pub fn ask_height(&self, height: Pixels, skips: bool, cx: &App) {
        let wanted = viewport(size(px(0.), height));
        if self.asked.replace(wanted) == wanted {
            return;
        }
        if let Some(known) = cx.global::<Link>().0.borrow_mut().surfaces.get_mut(&self.role.id()) {
            known.skips = skips;
        }
        send_size(&self.role, wanted);
        self.surface.commit();
        wayland_flush(&self.role);
    }

    /// Has it shown in these pieces from now on, without a frame of GPUI.
    pub fn show_parts(&self, parts: &[Part]) {
        parts::set(&self.role, parts);
        self.surface.commit();
        wayland_flush(&self.role);
    }

    /// Says from which rectangle of a panel or a bar item it opens. For a surface that goes with the output in use,
    /// once for the panel of each.
    pub fn set_anchor(&self, parent: &Surface, rect: Bounds<Pixels>) {
        let [x, y] = [rect.origin.x, rect.origin.y].map(f64::from);
        let [width, height] = [rect.size.width, rect.size.height].map(f64::from);
        self.role.set_anchor(&parent.role, x, y, width, height);
    }

    /// Has a popup get the keys and type into the app that has the focus, which keeps it. The listener hears the keys.
    pub fn input_method(
        &self,
        cx: &mut App,
        listener: impl Fn(TypingEvent, &mut App) + 'static,
    ) -> Option<InputMethod> {
        let link = cx.default_global::<Link>().clone();
        let mut shared = link.0.borrow_mut();
        let object = self.role.get_input_method(&shared.wayland.as_ref()?.queue, ());
        shared.typing.insert(object.id(), Rc::new(listener));
        wayland_flush(&object);
        drop(shared);
        Some(InputMethod { object, link })
    }

    /// Has the pointer carry the picture of `icon`, a surface with that role, from the last press on this one. The press
    /// was at `held` in it. The listener hears what becomes of it, up to [`DragEvent::Landed`].
    pub fn start_drag(
        &self,
        icon: &Surface,
        held: Point<Pixels>,
        cx: &mut App,
        listener: impl Fn(DragEvent, &mut App) + 'static,
    ) -> Option<Drag> {
        let link = cx.default_global::<Link>().clone();
        let mut shared = link.0.borrow_mut();
        let serial = shared.surfaces.get(&self.role.id())?.window.press_serial()?;
        let queue = &shared.wayland.as_ref()?.queue;
        let object = self.role.start_drag(&icon.role, held.x.into(), held.y.into(), serial, queue, ());
        shared.drags.insert(object.id(), Rc::new(listener));
        wayland_flush(&object);
        drop(shared);
        Some(Drag { object, link })
    }
}

/// The way from a popup into the app that has the focus. The popup takes the focus itself when this is dropped.
pub struct InputMethod {
    object: DwergInputMethodV1,
    link: Link,
}

impl InputMethod {
    /// Puts text at the caret of the app. The listener hears what became of it.
    pub fn commit(&self, text: String) {
        self.object.commit(text);
        wayland_flush(&self.object);
    }

    /// Removes the last text from there again, back to when the popup opened.
    pub fn take_back(&self) {
        self.object.take_back();
        wayland_flush(&self.object);
    }
}

impl Drop for InputMethod {
    fn drop(&mut self) {
        self.link.0.borrow_mut().typing.remove(&self.object.id());
        self.object.destroy();
        wayland_flush(&self.object);
    }
}

/// Something that the pointer carries. It flies back when this is dropped before it was let go.
pub struct Drag {
    object: DwergDragV1,
    link: Link,
}

impl Drag {
    /// Answers [`DragEvent::Dropped`]: it lies in this rectangle of the surface below, or goes into it when that is empty,
    /// or belongs back where it came from.
    pub fn finish(&self, place: Option<Bounds<Pixels>>) {
        let Bounds { origin, size } = place.unwrap_or_default();
        let [x, y, width, height] = [origin.x, origin.y, size.width, size.height].map(f64::from);
        self.object.finish(place.is_some().into(), x, y, width, height);
        wayland_flush(&self.object);
    }

    /// Says where in the picture of the surface it came from its place is now, or with an empty rectangle at which edge
    /// that is out of sight.
    pub fn set_home(&self, Bounds { origin, size }: Bounds<Pixels>) {
        let [x, y, width, height] = [origin.x, origin.y, size.width, size.height].map(f64::from);
        self.object.set_home(x, y, width, height);
        wayland_flush(&self.object);
    }
}

impl Drop for Drag {
    fn drop(&mut self) {
        self.link.0.borrow_mut().drags.remove(&self.object.id());
        self.object.destroy();
        wayland_flush(&self.object);
    }
}

pub(crate) struct Origin(DwergOpenOriginV1);

impl Origin {
    pub fn place(&self, bounds: Option<Bounds<Pixels>>) {
        if !self.0.is_alive() {
            return;
        }
        if let Some(Bounds { origin, size }) = bounds {
            self.0.set_rectangle(origin.x.into(), origin.y.into(), size.width.into(), size.height.into(), 4.);
        } else {
            self.0.unset();
        }
        wayland_flush(&self.0);
    }
}

impl Drop for Origin {
    fn drop(&mut self) {
        if self.0.is_alive() {
            self.0.destroy();
            wayland_flush(&self.0);
        }
    }
}

impl Surface {
    pub(crate) fn prepare_file(&self, area: Option<Bounds<Pixels>>, cx: &App) {
        let shared = cx.global::<Link>().0.borrow();
        let Some(manager) = shared.wayland.as_ref().and_then(|wayland| wayland.origins.as_ref()) else { return };
        let Bounds { origin, size } = area.unwrap_or_default();
        manager.prepare(&self.surface, origin.x.into(), origin.y.into(), size.width.into(), size.height.into(), 4.);
        wayland_flush(manager);
    }

    pub(crate) fn file_origin(&self, token: &str, cx: &App) -> Option<Origin> {
        let shared = cx.global::<Link>().0.borrow();
        let wayland = shared.wayland.as_ref()?;
        Some(Origin(wayland.origins.as_ref()?.get_origin(&self.surface, token.to_owned(), &wayland.queue, ())))
    }

    pub(crate) fn file_token(&self, cx: &mut App, then: impl FnOnce(Option<String>, &mut App) + 'static) {
        let link = cx.default_global::<Link>().clone();
        let mut shared = link.0.borrow_mut();
        if let Some(wayland) = &shared.wayland
            && let Some(activation) = &wayland.activation
        {
            let token = activation.get_activation_token(&wayland.queue, ());
            token.set_surface(&self.surface);
            token.commit();
            wayland_flush(&token);
            shared.tokens.insert(token.id(), Box::new(then));
        } else {
            drop(shared);
            then(None, cx);
        }
    }
}

/// What GPUI is told of every surface and popup of the shell.
pub fn window(kind: WindowKind, size: Size<Pixels>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: point(px(0.), px(0.)), size })),
        titlebar: None,
        focus: false,
        kind,
        window_background: WindowBackgroundAppearance::Transparent,
        // To GPUI hardly any of them is ever in use, and it would draw them 30 times a second.
        inactive_frame_interval: None,
        ..Default::default()
    }
}

/// Opens a window with a role. It is shown when its role says so: a panel at once, a popup when it is opened.
///
/// The listener hears the surface's events in order, each outside of any window's update.
pub fn open_surface<V: Render>(
    cx: &mut App,
    options: SurfaceOptions,
    listener: impl Fn(SurfaceEvent, &mut App) + 'static,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V>,
) -> anyhow::Result<Surface> {
    let link = cx.default_global::<Link>().clone();
    let made = Rc::new(RefCell::new(None));
    let listener: Listener<SurfaceEvent> = Rc::new(listener);
    let (role, display) = (options.role, options.display);
    let first = viewport(options.size).map(|length| length.max(px(1.)));
    let kind = surface_role(format!("{role:?}"), {
        let (link, made) = (link.clone(), made.clone());
        move |context| {
            let object = link.give_role(&options, context, listener.clone())?;
            *made.borrow_mut() = Some((object.role.clone(), object.surface.clone(), object.asked.clone()));
            Ok(Box::new(object))
        }
    });
    // GPUI sets a viewport of this size when it learns the scale, which is before the first configure, and a viewport
    // of 0 is an error.
    let asked = WindowOptions { display_id: display, ..window(kind, first) };
    // The next opening shows what a closed surface has, and the first frame after a lock the bar as it was behind it, so
    // GPUI may not stop drawing them.
    let is_seen_again = role != Role::Lock;
    let window = cx.open_window(asked, |window, cx| {
        window.set_prewarmed(is_seen_again);
        build(window, cx)
    })?;
    link.listen(cx);
    let (role, surface, asked) = made.borrow_mut().take().context("GPUI made a window without its role")?;
    Ok(Surface { window: window.into(), role, surface, asked })
}

/// The model of the desktop: outputs, workspaces, windows, the overview. All of it follows at once, up to `Done`, and
/// then what changes. There must be a surface first, since its window opens the connection.
pub fn desktop(cx: &mut App, listener: impl Fn(DesktopEvent, &mut App) + 'static) -> anyhow::Result<DwergDesktopV1> {
    let link = cx.default_global::<Link>().clone();
    let mut link = link.0.borrow_mut();
    let wayland = link.wayland.as_ref().context("the first surface has to be opened before this")?;
    let desktop = wayland.shell.get_desktop(&wayland.queue, ());
    link.desktops.insert(desktop.id(), Rc::new(listener));
    wayland_flush(&desktop);
    Ok(desktop)
}

/// The way to end the lock, for the process that the compositor started for it. There must be a surface first here too.
pub fn lock(cx: &mut App, listener: impl Fn(LockEvent, &mut App) + 'static) -> anyhow::Result<DwergLockV1> {
    let link = cx.default_global::<Link>().clone();
    let mut link = link.0.borrow_mut();
    let wayland = link.wayland.as_ref().context("the first surface has to be opened before this")?;
    let lock = wayland.shell.get_lock(&wayland.queue, ());
    link.locks.insert(lock.id(), Rc::new(listener));
    wayland_flush(&lock);
    Ok(lock)
}

/// Asks for what lets the first window of an app that is about to start take the focus, and then calls `then`: at once
/// and with nothing from a compositor that has no such tokens.
pub fn activation_token(app_id: &str, cx: &mut App, then: impl FnOnce(Option<String>, &mut App) + 'static) {
    activation_token_from(app_id, None, cx, then);
}

/// The same for an app that is started in a surface, on whose display that window is to open.
pub(crate) fn activation_token_from(
    app_id: &str,
    from: Option<&WlSurface>,
    cx: &mut App,
    then: impl FnOnce(Option<String>, &mut App) + 'static,
) {
    let link = cx.default_global::<Link>().clone();
    let mut shared = link.0.borrow_mut();
    match shared.wayland.as_ref().and_then(|wayland| wayland.ask_token(app_id, from)) {
        Some(token) => drop(shared.tokens.insert(token, Box::new(then))),
        None => {
            drop(shared);
            then(None, cx);
        }
    }
}

/// How long the user can have done nothing and still be there, in milliseconds.
const STILL_THERE: u32 = 1000;

/// Waits for the user. It ends when this is dropped.
pub struct Waits(ExtIdleNotificationV1, Link);

impl Drop for Waits {
    fn drop(&mut self) {
        self.1.0.borrow_mut().waits.remove(&self.0.id());
        self.0.destroy();
        wayland_flush(&self.0);
    }
}

/// Calls `then` when the user does something, or right away when they did so in the last second or nobody can tell.
pub fn when_somebody_is_there(cx: &mut App, then: impl FnOnce(&mut App) + 'static) -> Option<Waits> {
    let link = cx.default_global::<Link>().clone();
    let mut shared = link.0.borrow_mut();
    let Some(asked) = shared.wayland.as_ref().and_then(Wayland::ask_for_somebody) else {
        drop(shared);
        then(cx);
        return None;
    };
    shared.waits.insert(asked.id(), Waiting { is_away: false, then: Box::new(then) });
    drop(shared);
    Some(Waits(asked, link))
}

/// Opens a popup of the shell for an app that hands over this token. Whether it opens is for the compositor to say, which
/// knows the press that the token is of.
pub fn open_for_app(surface: &Surface, token: String, cx: &mut App) {
    let link = cx.default_global::<Link>().clone();
    let shared = link.0.borrow();
    if let Some(activation) = shared.wayland.as_ref().and_then(|wayland| wayland.activation.as_ref()) {
        activation.activate(token, &surface.surface);
        wayland_flush(activation);
    }
}

/// GPUI flushes what its own windows send. A request made outside of one waits for the next time without this.
pub(crate) fn wayland_flush(object: &impl Proxy) {
    if let Some(backend) = object.backend().upgrade() {
        // An error here is the compositor's end, which GPUI sees as well and ends the process for.
        backend.flush().ok();
    }
}

type Listener<E> = Rc<dyn Fn(E, &mut App)>;
type Then = Box<dyn FnOnce(Option<String>, &mut App)>;

/// What is called when somebody is there.
struct Waiting {
    /// Whether the compositor has said that nobody is.
    is_away: bool,
    then: Box<dyn FnOnce(&mut App)>,
}

struct Known {
    window: SurfaceRoleEvents,
    /// The next size is out of date.
    skips: bool,
    listener: Listener<SurfaceEvent>,
}

pub(crate) fn capture_source(cx: &App) -> Option<crate::capture::Source> {
    let link = cx.global::<Link>().0.borrow();
    let wayland = link.wayland.as_ref()?;
    Some((wayland.connection.clone(), wayland.globals.clone(), wayland.shm.clone()?))
}

struct Wayland {
    globals: Arc<wayland_client::globals::GlobalList>,
    shm: Option<wayland_client::protocol::wl_shm::WlShm>,
    shell: DwergShellV1,
    activation: Option<XdgActivationV1>,
    origins: Option<DwergOpenOriginManagerV1>,
    idle: Option<(ExtIdleNotifierV1, WlSeat)>,
    virtual_keys: Option<(ZwpVirtualKeyboardManagerV1, WlSeat)>,
    connection: Connection,
    queue: QueueHandle<Heard>,
    /// Until the first window is there and something can read it.
    unread: Option<(Connection, EventQueue<Heard>)>,
}

impl Wayland {
    /// Names no press, for the compositor takes the shell's word that there was one.
    fn ask_token(&self, app_id: &str, from: Option<&WlSurface>) -> Option<ObjectId> {
        let token = self.activation.as_ref()?.get_activation_token(&self.queue, ());
        token.set_app_id(app_id.to_owned());
        if let Some(from) = from.filter(|from| from.is_alive()) {
            token.set_surface(from);
        }
        token.commit();
        wayland_flush(&token);
        Some(token.id())
    }

    /// The compositor says at once that nobody is there, so before it answers the second request, or it says nothing.
    fn ask_for_somebody(&self) -> Option<ExtIdleNotificationV1> {
        let (notifier, seat) = self.idle.as_ref()?;
        let asked = notifier.get_input_idle_notification(STILL_THERE, seat, &self.queue, ());
        self.connection.display().sync(&self.queue, asked.id());
        wayland_flush(&asked);
        Some(asked)
    }
}

#[derive(Default)]
struct Shared {
    wayland: Option<Wayland>,
    surfaces: HashMap<ObjectId, Known>,
    desktops: HashMap<ObjectId, Listener<DesktopEvent>>,
    locks: HashMap<ObjectId, Listener<LockEvent>>,
    drags: HashMap<ObjectId, Listener<DragEvent>>,
    clipboard: Option<clipboard::Control>,
    typing: HashMap<ObjectId, Listener<TypingEvent>>,
    tokens: HashMap<ObjectId, Then>,
    waits: HashMap<ObjectId, Waiting>,
}

#[derive(Clone, Default)]
struct Link(Rc<RefCell<Shared>>);

impl Global for Link {}

impl Link {
    fn give_role(
        &self,
        options: &SurfaceOptions,
        context: SurfaceRoleContext,
        listener: Listener<SurfaceEvent>,
    ) -> anyhow::Result<RoleObject> {
        let mut shared = self.0.borrow_mut();
        if shared.wayland.is_none() {
            let backend = context.surface.backend().upgrade().context("GPUI has no connection")?;
            shared.wayland = Some(connect(&Connection::from_backend(backend))?);
        }
        let wayland = shared.wayland.as_ref().context("just connected")?;
        let name = options.name.to_string();
        let role = wayland.shell.get_surface(
            &context.surface,
            options.role,
            name,
            context.output.as_ref(),
            &wayland.queue,
            (),
        );
        let first = viewport(options.size);
        send_size(&role, first);
        shared.surfaces.insert(role.id(), Known { window: context.events, skips: false, listener });
        Ok(RoleObject { role, surface: context.surface, link: self.clone(), asked: Rc::new(Cell::new(first)) })
    }

    /// Reads the events in a task of its own, once.
    fn listen(&self, cx: &mut App) {
        let mut shared = self.0.borrow_mut();
        let Some((connection, queue)) = shared.wayland.as_mut().and_then(|wayland| wayland.unread.take()) else {
            return;
        };
        let link = self.clone();
        cx.spawn(async move |cx| {
            if let Err(error) = link.read(connection, queue, cx).await {
                tracing::error!("the connection to the compositor ended: {error}");
            }
        })
        .detach();
    }

    async fn read(
        &self,
        connection: Connection,
        mut queue: EventQueue<Heard>,
        cx: &mut AsyncApp,
    ) -> anyhow::Result<()> {
        let mut heard = Heard::default();
        loop {
            poll_fn(|context| hear(&connection, &mut queue, context, &mut heard)).await?;
            for event in heard.0.drain(..) {
                cx.update(|cx| self.deliver(event, cx));
            }
        }
    }

    /// Calls a listener. Nothing is borrowed then, since listeners open and close surfaces.
    fn deliver(&self, event: Event, cx: &mut App) {
        match event {
            Event::Desktop(id, event) => {
                let listener = self.0.borrow().desktops.get(&id).cloned();
                if let Some(listener) = listener {
                    listener(event, cx);
                }
            }
            Event::Lock(id, event) => {
                let listener = self.0.borrow().locks.get(&id).cloned();
                if let Some(listener) = listener {
                    listener(event, cx);
                }
            }
            Event::Drag(id, event) => {
                let listener = self.0.borrow().drags.get(&id).cloned();
                if let Some(listener) = listener {
                    listener(event, cx);
                }
            }
            Event::Clipboard(event) => clipboard::deliver(self, event, cx),
            Event::Typing(id, event) => {
                let listener = self.0.borrow().typing.get(&id).cloned();
                if let Some(listener) = listener {
                    listener(event, cx);
                }
            }
            Event::Surface(id, event) => {
                let mut shared = self.0.borrow_mut();
                let Some(known) = shared.surfaces.get_mut(&id) else { return };
                if matches!(event, dwerg_surface_v1::Event::Configure { .. }) && std::mem::take(&mut known.skips) {
                    return;
                }
                let (window, listener) = (known.window.clone(), known.listener.clone());
                drop(shared);
                if let Some(event) = translate(event, &window) {
                    listener(event, cx);
                }
            }
            Event::Token(id, token) => {
                let then = self.0.borrow_mut().tokens.remove(&id);
                if let Some(then) = then {
                    then(Some(token), cx);
                }
            }
            Event::Idle(id, idle) => {
                let mut shared = self.0.borrow_mut();
                let Some(waits) = shared.waits.get_mut(&id) else { return };
                match idle {
                    Idle::Away => waits.is_away = true,
                    Idle::Answered if waits.is_away => {}
                    Idle::Answered | Idle::Back => {
                        let waits = shared.waits.remove(&id);
                        drop(shared);
                        if let Some(waits) = waits {
                            (waits.then)(cx);
                        }
                    }
                }
            }
        }
    }
}

/// Finds the globals on GPUI's own connection.
fn connect(connection: &Connection) -> anyhow::Result<Wayland> {
    let (globals, unread) = registry_queue_init::<Heard>(connection)?;
    let queue = unread.handle();
    let shell = globals
        .bind(&queue, 1..=dwerg_protocol::VERSION, ())
        .context("this compositor has no dwerg_shell_v1 for this process, which Dwerg starts itself")?;
    let activation = globals.bind(&queue, 1..=1, ()).ok();
    // The second version tells of the hands alone, also while a film plays.
    let idle = globals.bind(&queue, 2..=2, ()).ok().zip(globals.bind(&queue, 1..=1, ()).ok());
    wake_gpui(connection)?;
    Ok(Wayland {
        shm: globals.bind(&queue, 1..=1, ()).ok(),
        origins: globals.bind(&queue, 1..=1, ()).ok(),
        virtual_keys: globals.bind(&queue, 1..=1, ()).ok().zip(globals.bind(&queue, 1..=1, ()).ok()),
        globals: Arc::new(globals),
        shell,
        activation,
        idle,
        connection: connection.clone(),
        queue,
        unread: Some((connection.clone(), unread)),
    })
}

/// Takes what is in the queue, and waits when that is nothing.
fn hear(
    connection: &Connection,
    queue: &mut EventQueue<Heard>,
    context: &mut Context<'_>,
    heard: &mut Heard,
) -> Poll<anyhow::Result<()>> {
    if connection.backend().dispatch_inner_queue()? > 0 {
        wake_gpui(connection)?;
    }
    match queue.poll_dispatch_pending(context, heard) {
        Poll::Ready(Err(error)) => Poll::Ready(Err(anyhow!(error))),
        _ if !heard.0.is_empty() => Poll::Ready(Ok(())),
        _ => Poll::Pending,
    }
}

/// Has the compositor answer, which GPUI wakes for. What Mesa read from the socket while it made a swapchain is sorted into
/// every queue of the connection by whoever looks at one first. When that is not GPUI, it does not know of its events and
/// sleeps until the next one, and no window is drawn before that.
pub(crate) fn wake_gpui(connection: &Connection) -> anyhow::Result<()> {
    connection.send_request(&connection.display(), wl_display::Request::Sync {}, Some(Arc::new(Answer)))?;
    Ok(connection.flush()?)
}

/// An answer that nobody reads.
struct Answer;

impl ObjectData for Answer {
    fn event(self: Arc<Self>, _: &Backend, _: Message<ObjectId, OwnedFd>) -> Option<Arc<dyn ObjectData>> {
        None
    }

    fn destroyed(&self, _: ObjectId) {}
}

/// Does what every surface needs, and returns what only its owner can answer.
fn translate(event: dwerg_surface_v1::Event, window: &SurfaceRoleEvents) -> Option<SurfaceEvent> {
    use dwerg_surface_v1::Event;
    // An entry of a later version is not sent to this one.
    let known = |reason: WEnum<Reason>| reason.into_result().ok();
    let length = |v: f64| px(v as f32);
    match event {
        Event::Configure { serial, width, height } => {
            window.configure(serial, Some(size(px(width as f32), px(height as f32))));
            None
        }
        Event::Visibility { visibility } => {
            let shown = visibility == WEnum::Value(Visibility::Shown);
            window.visibility(if shown { WindowVisibility::Visible } else { WindowVisibility::Hidden });
            Some(SurfaceEvent::Seen(shown))
        }
        Event::Finished => {
            window.closed();
            None
        }
        Event::Bounds { width, height } => Some(SurfaceEvent::Bounds(size(px(width as f32), px(height as f32)))),
        Event::Notch { x, y, width, height } => Some(SurfaceEvent::Notch(Bounds {
            origin: point(length(x), length(y)),
            size: size(length(width), length(height)),
        })),
        Event::Update { serial } => Some(SurfaceEvent::Update(serial)),
        Event::Opened { reason } => known(reason).map(SurfaceEvent::Opened),
        Event::Closed { reason } => known(reason).map(SurfaceEvent::Closed),
        Event::Settled { state } => state.into_result().ok().map(SurfaceEvent::Settled),
        Event::Arrived { track } => Some(SurfaceEvent::Arrived(track)),
        Event::Position { x, y } => Some(SurfaceEvent::Position(x, y)),
        _ => None,
    }
}

/// The protocol gives a surface whole points, even when its parts lie on a finer grid.
pub(crate) fn viewport(wanted: Size<Pixels>) -> Size<Pixels> {
    wanted.map(|length| length.ceil())
}

fn send_size(role: &DwergSurfaceV1, room: Size<Pixels>) {
    role.set_size(room.width.as_f32() as i32, room.height.as_f32() as i32);
}

struct RoleObject {
    role: DwergSurfaceV1,
    surface: WlSurface,
    link: Link,
    asked: Rc<Cell<Size<Pixels>>>,
}

impl SurfaceRoleObject for RoleObject {
    fn set_size(&self, size: Size<Pixels>) {
        let wanted = viewport(size);
        if self.asked.replace(wanted) != wanted {
            send_size(&self.role, wanted);
        }
    }

    fn ack_configure(&self, serial: u32) {
        self.role.ack_configure(serial);
    }

    fn adopt_popup(&self, popup: &XdgPopup) -> anyhow::Result<()> {
        self.role.get_popup(popup);
        Ok(())
    }

    fn destroy(&self) {
        self.link.0.borrow_mut().surfaces.remove(&self.role.id());
        self.role.destroy();
    }
}

enum Event {
    Surface(ObjectId, dwerg_surface_v1::Event),
    Desktop(ObjectId, DesktopEvent),
    Lock(ObjectId, LockEvent),
    Drag(ObjectId, DragEvent),
    Typing(ObjectId, TypingEvent),
    Clipboard(clipboard::Transfer),
    Token(ObjectId, String),
    Idle(ObjectId, Idle),
}

enum Idle {
    /// Nobody is there.
    Away,
    /// Somebody is again.
    Back,
    /// The compositor has read the question.
    Answered,
}

/// What the queue has read and nobody has been told yet.
#[derive(Default)]
struct Heard(Vec<Event>);

use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1, zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
};

delegate_noop!(Heard: ignore ZwpVirtualKeyboardManagerV1);
delegate_noop!(Heard: ignore ZwpVirtualKeyboardV1);

pub(crate) fn virtual_keyboard(cx: &App) -> Option<ZwpVirtualKeyboardV1> {
    let shared = cx.global::<Link>().0.borrow();
    let wayland = shared.wayland.as_ref()?;
    let (manager, seat) = wayland.virtual_keys.as_ref()?;
    Some(manager.create_virtual_keyboard(seat, &wayland.queue, ()))
}

delegate_noop!(Heard: ignore DwergOpenOriginManagerV1);

impl Dispatch<DwergOpenOriginV1, ()> for Heard {
    fn event(
        _: &mut Self,
        origin: &DwergOpenOriginV1,
        _: <DwergOpenOriginV1 as Proxy>::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if origin.is_alive() {
            origin.destroy();
            wayland_flush(origin);
        }
    }
}

impl Dispatch<DwergSurfaceV1, ()> for Heard {
    fn event(
        heard: &mut Self,
        surface: &DwergSurfaceV1,
        event: dwerg_surface_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        heard.0.push(Event::Surface(surface.id(), event));
    }
}

impl Dispatch<DwergDesktopV1, ()> for Heard {
    fn event(
        heard: &mut Self,
        desktop: &DwergDesktopV1,
        event: DesktopEvent,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        heard.0.push(Event::Desktop(desktop.id(), event));
    }
}

impl Dispatch<DwergLockV1, ()> for Heard {
    fn event(heard: &mut Self, lock: &DwergLockV1, event: LockEvent, (): &(), _: &Connection, _: &QueueHandle<Self>) {
        heard.0.push(Event::Lock(lock.id(), event));
    }
}

impl Dispatch<DwergDragV1, ()> for Heard {
    fn event(heard: &mut Self, drag: &DwergDragV1, event: DragEvent, (): &(), _: &Connection, _: &QueueHandle<Self>) {
        heard.0.push(Event::Drag(drag.id(), event));
    }
}

impl Dispatch<DwergInputMethodV1, ()> for Heard {
    fn event(
        heard: &mut Self,
        method: &DwergInputMethodV1,
        event: TypingEvent,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        heard.0.push(Event::Typing(method.id(), event));
    }
}

impl Dispatch<XdgActivationTokenV1, ()> for Heard {
    fn event(
        heard: &mut Self,
        asked: &XdgActivationTokenV1,
        event: xdg_activation_token_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_activation_token_v1::Event::Done { token } = event {
            heard.0.push(Event::Token(asked.id(), token));
            asked.destroy();
        }
    }
}

impl Dispatch<ExtIdleNotificationV1, ()> for Heard {
    fn event(
        heard: &mut Self,
        asked: &ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let idle = match event {
            ext_idle_notification_v1::Event::Idled => Idle::Away,
            ext_idle_notification_v1::Event::Resumed => Idle::Back,
            _ => return,
        };
        heard.0.push(Event::Idle(asked.id(), idle));
    }
}

impl Dispatch<WlCallback, ObjectId> for Heard {
    fn event(
        heard: &mut Self,
        _: &WlCallback,
        _: wl_callback::Event,
        asked: &ObjectId,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        heard.0.push(Event::Idle(asked.clone(), Idle::Answered));
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Heard {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Heard: DwergShellV1);
delegate_noop!(Heard: XdgActivationV1);
delegate_noop!(Heard: ExtIdleNotifierV1);
delegate_noop!(Heard: ignore WlSeat);
delegate_noop!(Heard: ignore wayland_client::protocol::wl_shm::WlShm);
delegate_noop!(Heard: wayland_client::protocol::wl_subcompositor::WlSubcompositor);
delegate_noop!(Heard: wayland_client::protocol::wl_subsurface::WlSubsurface);

#[cfg(test)]
mod tests {
    use std::{
        os::unix::net::UnixStream,
        task::Waker,
        thread,
        time::{Duration, Instant},
    };

    use dwerg_protocol::server::dwerg_shell_v1::{self, DwergShellV1 as Shell};
    use wayland_client::protocol::wl_callback::{self, WlCallback};
    use wayland_protocols::xdg::activation::v1::server::{
        xdg_activation_token_v1::{self, XdgActivationTokenV1 as Token},
        xdg_activation_v1::{self, XdgActivationV1 as Activation},
    };
    use wayland_server::{self as server, DataInit, Display, DisplayHandle, GlobalDispatch, New, Resource};
    use wayland_sys::{client::*, ffi_dispatch};

    use super::*;

    /// A compositor that has tokens, or none, for as long as its client is there.
    struct Server(String);

    fn serve(tokens: bool) -> Connection {
        let (ours, theirs) = UnixStream::pair().unwrap();
        thread::spawn(move || {
            let mut display = Display::<Server>::new().unwrap();
            let mut handle = display.handle();
            handle.create_global::<Server, Shell, ()>(1, ());
            if tokens {
                handle.create_global::<Server, Activation, ()>(1, ());
            }
            let client = handle.insert_client(theirs, Arc::new(())).unwrap();
            let mut server = Server(String::new());
            while client.get_credentials(&handle).is_ok() {
                display.dispatch_clients(&mut server).unwrap();
                display.flush_clients().unwrap();
                thread::sleep(Duration::from_millis(1));
            }
        });
        Connection::from_socket(ours).unwrap()
    }

    impl<R: Resource + 'static> GlobalDispatch<R, ()> for Server
    where
        Self: server::Dispatch<R, ()>,
    {
        fn bind(
            _: &mut Self,
            _: &DisplayHandle,
            _: &server::Client,
            new: New<R>,
            (): &(),
            init: &mut DataInit<'_, Self>,
        ) {
            init.init(new, ());
        }
    }

    impl server::Dispatch<Shell, ()> for Server {
        fn request(
            _: &mut Self,
            _: &server::Client,
            _: &Shell,
            _: dwerg_shell_v1::Request,
            (): &(),
            _: &DisplayHandle,
            _: &mut DataInit<'_, Self>,
        ) {
        }
    }

    impl server::Dispatch<Activation, ()> for Server {
        fn request(
            _: &mut Self,
            _: &server::Client,
            _: &Activation,
            request: xdg_activation_v1::Request,
            (): &(),
            _: &DisplayHandle,
            init: &mut DataInit<'_, Self>,
        ) {
            if let xdg_activation_v1::Request::GetActivationToken { id } = request {
                init.init(id, ());
            }
        }
    }

    impl server::Dispatch<Token, ()> for Server {
        fn request(
            server: &mut Self,
            _: &server::Client,
            token: &Token,
            request: xdg_activation_token_v1::Request,
            (): &(),
            _: &DisplayHandle,
            _: &mut DataInit<'_, Self>,
        ) {
            match request {
                xdg_activation_token_v1::Request::SetAppId { app_id } => server.0 = app_id,
                xdg_activation_token_v1::Request::Commit => token.done(format!("for {}", server.0)),
                _ => {}
            }
        }
    }

    #[test]
    fn a_token_for_an_app_and_none_where_there_are_none() {
        let mut wayland = connect(&serve(true)).unwrap();
        let (_, mut queue) = wayland.unread.take().unwrap();
        let mut heard = Heard::default();
        let asked = ["org.example.Notes", "org.example.Files"].map(|app| (wayland.ask_token(app, None).unwrap(), app));
        queue.roundtrip(&mut heard).unwrap();
        let answers = heard.0.drain(..).map(|event| match event {
            Event::Token(id, token) => (id, token),
            _ => panic!("something else"),
        });
        assert_eq!(answers.collect::<Vec<_>>(), asked.map(|(id, app)| (id, format!("for {app}"))));

        assert!(connect(&serve(false)).unwrap().ask_token("org.example.Notes", None).is_none());
    }

    /// GPUI's queue, with what has been answered in it.
    #[derive(Default)]
    struct Frames(usize);

    impl Dispatch<WlCallback, ()> for Frames {
        fn event(
            frames: &mut Self,
            _: &WlCallback,
            _: wl_callback::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            frames.0 += 1;
        }
    }

    /// Reads the socket and leaves the events where they are, as a call of Mesa does that waits for its own.
    fn read_as_mesa(connection: &Connection) {
        let display = connection.backend().display_ptr();
        thread::sleep(Duration::from_millis(50));
        unsafe {
            assert_eq!(ffi_dispatch!(wayland_client_handle(), wl_display_prepare_read, display), 0);
            assert_eq!(ffi_dispatch!(wayland_client_handle(), wl_display_read_events, display), 0);
        }
    }

    #[test]
    fn gpui_wakes_for_a_frame_that_something_else_has_read() {
        let connection = serve(true);
        let mut wayland = connect(&connection).unwrap();
        let (_, mut queue) = wayland.unread.take().unwrap();
        connection.roundtrip().unwrap();
        let mut gpui = connection.new_event_queue::<Frames>();
        connection.display().sync(&gpui.handle(), ());
        connection.flush().unwrap();
        read_as_mesa(&connection);
        let mut context = Context::from_waker(Waker::noop());
        assert!(hear(&connection, &mut queue, &mut context, &mut Heard::default()).is_pending());

        // The loop of GPUI: it sleeps when nothing is left to sort, and looks at its queue when the socket has something.
        let begin = Instant::now();
        while gpui.prepare_read().is_some_and(|guard| guard.read().unwrap_or_default() == 0) {
            assert!(begin.elapsed() < Duration::from_secs(5), "GPUI sleeps on");
            thread::sleep(Duration::from_millis(1));
        }
        let mut frames = Frames::default();
        gpui.dispatch_pending(&mut frames).unwrap();
        assert_eq!(frames.0, 1);

        // Nothing goes back and forth after that.
        assert!(hear(&connection, &mut queue, &mut context, &mut Heard::default()).is_pending());
        thread::sleep(Duration::from_millis(50));
        assert_eq!(gpui.prepare_read().unwrap().read().unwrap_or_default(), 0);
    }
}
