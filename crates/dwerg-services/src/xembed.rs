//! The tray that X11 programs from before StatusNotifier look for, as Wine, GTK 2 and Qt 4 have it: they hand over a window
//! with their icon (the system tray protocol of freedesktop.org, over XEmbed). Each becomes a StatusNotifier item.
//!
//! It is a client of the desktop's own Xwayland, on a thread that is there while that runs. The windows with the icons are
//! mapped, since X11 has no picture of others, and the compositor shows none that is marked as an icon. A click goes to the
//! window as events of X11, and the menu that its app opens then is placed by the compositor, which was told of the click
//! before. It also takes X's pointer from the icon when the user's has left that, so it hears when a click is done.
//!
//! A number of a window says little: once its program has ended, the next one that connects can get the same. So before a window
//! is taken in or given back this looks whether it is still the one that was meant. Xwayland lets other programs go on while one
//! of them has grabbed the server, so a grab would not keep a number as it is.

mod item;
mod picture;

use std::{
    collections::{HashMap, VecDeque},
    error::Error,
    io,
    thread::Builder,
    time::{Duration, Instant},
};

use async_channel::{Receiver, Sender, unbounded};
use async_io::{Async, Timer, block_on};
use futures_lite::future::or;
use x11rb::{
    connection::{Connection as _, RequestConnection as _},
    properties::WmSizeHints,
    protocol::{
        Event,
        damage::{ConnectionExt as _, ReportLevel},
        xfixes::{ClientDisconnectFlags, ConnectionExt as _, SelectionEventMask},
        xproto::{
            AtomEnum, BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, ButtonPressEvent, ChangeWindowAttributesAux,
            ClientMessageEvent, ColormapAlloc, ConfigureWindowAux, ConnectionExt as _, CreateWindowAux,
            ENTER_NOTIFY_EVENT, EnterNotifyEvent, EventMask, ImageFormat, ImageOrder, KeyButMask, LEAVE_NOTIFY_EVENT,
            MOTION_NOTIFY_EVENT, MapState, NotifyDetail, NotifyMode, PropMode, SetMode, StackMode, VisualClass,
            Visualid, WindowClass,
        },
        xtest::{self, ConnectionExt as _},
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};
use zbus::zvariant::Value;

pub(crate) use item::PATH;

use crate::{
    apps::X11_DISPLAY,
    notify::{self, Shown},
};
use item::{Face, Published};
use picture::{BEHIND, picture};

/// The side of an icon in the bar, on a display with a scale of 1.
const SIDE: f64 = 16.;
/// The largest side that a program can want for its icon.
const LARGEST: u16 = 256;
/// How often the picture of an icon is read at most. Some are a film.
const READS: Duration = Duration::from_millis(100);
/// How long a program can make its balloon, in bytes.
const LONGEST: usize = 4096;
/// How many balloons of a window can be taken away again.
const MAX_NOTICES: usize = 64;
/// How many windows in each other a click looks through.
const DEEPEST: u32 = 16;

/// What the compositor knows an icon and the frame around it by, with the number of the frame behind it, and the window that it
/// sends `_DWERG_TRAY` to (`x11/tray.rs` in `dwerg-comp`), on which it is written again after each click. It is in
/// `_NET_STARTUP_ID`, which a window manager keeps a copy of.
const ICON: &str = "_DWERG_TRAY_ICON";
const TRAY: &str = "_DWERG_TRAY";

/// What programs ask of a tray, and tell a program in it.
const DOCK: u32 = 0;
const BALLOON: u32 = 1;
const NO_BALLOON: u32 = 2;
const EMBEDDED: u32 = 0;
/// The bit of `_XEMBED_INFO` with which a window wants to be seen.
const MAPPED: u32 = 1;

type Done<T = ()> = Result<T, Box<dyn Error>>;

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        MANAGER,
        UTF8_STRING,
        _NET_WM_NAME,
        _NET_STARTUP_ID,
        _NET_SYSTEM_TRAY_OPCODE,
        _NET_SYSTEM_TRAY_MESSAGE_DATA,
        _NET_SYSTEM_TRAY_ORIENTATION,
        _NET_SYSTEM_TRAY_VISUAL,
        _XEMBED,
        _XEMBED_INFO,
        // The compositor sends it when the user presses beside the menu of an icon.
        _DWERG_TRAY,
        WM_S0,
    }
}

/// What the thread is to do.
enum Do {
    Press { window: u32, button: u8, at: (i16, i16) },
    Scale(f64),
    End,
}

/// The tray of an Xwayland, for as long as this is there and that runs.
pub struct Bridge(Sender<Do>);

impl Bridge {
    /// Opens it, once Xwayland runs. `scale` is how many points of X11 there are for each of the desktop's.
    pub fn start(scale: f64) -> io::Result<Self> {
        let display = std::env::var(X11_DISPLAY).map_err(io::Error::other)?;
        let (does, asked) = unbounded();
        let own = does.clone();
        Builder::new().name("xembed".into()).spawn(move || {
            if let Err(error) = Tray::open(&display, scale, own).and_then(|tray| tray.serve(&asked)) {
                // It is how one hears that Xwayland has ended.
                tracing::debug!("the tray for X11 has ended: {error}");
            }
        })?;
        Ok(Self(does))
    }

    /// Windows of X11 have another scale from now on.
    pub fn set_scale(&self, scale: f64) {
        self.0.try_send(Do::Scale(scale)).ok();
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.0.try_send(Do::End).ok();
    }
}

struct Icon {
    /// The window around it. It has the same depth, without which an old program can not draw what is behind it.
    frame: u32,
    size: (u16, u16),
    shown: bool,
    /// Something was drawn on it since its picture was read.
    is_new: bool,
    read: Option<Instant>,
    damage: u32,
    published: Published,
}

/// A text that comes in pieces.
struct Balloon {
    id: u32,
    left: usize,
    timeout: i32,
    text: Vec<u8>,
}

struct Tray {
    x: RustConnection,
    root: u32,
    /// A window of the window manager, which puts those of programs into frames of its own.
    manager: u32,
    atoms: Atoms,
    owner: u32,
    selection: u32,
    /// Where nothing is but a click that has to go beside a menu.
    beside: u32,
    colours: HashMap<Visualid, u32>,
    has_test: bool,
    scale: f64,
    icons: HashMap<u32, Icon>,
    balloons: HashMap<u32, Balloon>,
    notices: HashMap<(u32, u32), Shown>,
    /// What came while something else was waited for.
    waiting: VecDeque<Event>,
    does: Sender<Do>,
    pressed: (i16, i16),
}

enum Woken {
    X11(io::Result<()>),
    Do(Do),
    Time,
}

impl Tray {
    fn open(display: &str, scale: f64, does: Sender<Do>) -> Done<Self> {
        let (x, screen) = RustConnection::connect(Some(display))?;
        // Xwayland ends some time after its last client, and this is to be none.
        if x.xfixes_query_version(6, 0)?.reply()?.major_version >= 6 {
            x.xfixes_set_client_disconnect_mode(ClientDisconnectFlags::TERMINATE)?.check()?;
            // It begins to wait when a client goes. The one that it was started for can have gone before this one came, which
            // has ended that wait.
            drop(RustConnection::connect(Some(display))?);
        }
        x.damage_query_version(1, 1)?.reply()?;
        let has_test = x.extension_information(xtest::X11_EXTENSION_NAME)?.is_some();
        let atoms = Atoms::new(&x)?.reply()?;
        let manager = x.get_selection_owner(atoms.WM_S0)?.reply()?.owner;
        let selection = x.intern_atom(false, format!("_NET_SYSTEM_TRAY_S{screen}").as_bytes())?.reply()?.atom;
        let there = &x.setup().roots[screen];
        let root = there.root;
        let deep = there.allowed_depths.iter().filter(|depth| depth.depth == 32).flat_map(|depth| &depth.visuals);
        let visual = deep.into_iter().find(|visual| visual.class == VisualClass::TRUE_COLOR);
        let visual = visual.map_or(there.root_visual, |visual| visual.visual_id);
        // It tells of each window that opens, before which a program that docks an icon can have ended.
        let births = ChangeWindowAttributesAux::new().event_mask(EventMask::SUBSTRUCTURE_NOTIFY);
        x.change_window_attributes(root, &births)?;
        let [owner, beside] = [x.generate_id()?, x.generate_id()?];
        // The compositor hears of no window that takes input alone.
        for (window, kind) in [(owner, WindowClass::INPUT_OUTPUT), (beside, WindowClass::INPUT_ONLY)] {
            let more = CreateWindowAux::new().override_redirect(1).event_mask(EventMask::PROPERTY_CHANGE);
            x.create_window(0, window, root, -1, -1, 1, 1, 0, kind, x11rb::COPY_FROM_PARENT, &more)?;
        }
        x.change_property8(PropMode::REPLACE, owner, atoms._NET_STARTUP_ID, AtomEnum::STRING, TRAY.as_bytes())?;
        x.change_property32(PropMode::REPLACE, owner, atoms._NET_SYSTEM_TRAY_ORIENTATION, AtomEnum::CARDINAL, &[0])?;
        x.change_property32(PropMode::REPLACE, owner, atoms._NET_SYSTEM_TRAY_VISUAL, AtomEnum::VISUALID, &[visual])?;
        let ends = SelectionEventMask::SET_SELECTION_OWNER
            | SelectionEventMask::SELECTION_WINDOW_DESTROY
            | SelectionEventMask::SELECTION_CLIENT_CLOSE;
        x.xfixes_select_selection_input(owner, selection, ends)?;
        let mut tray = Self {
            x,
            root,
            manager,
            atoms,
            owner,
            selection,
            beside,
            colours: HashMap::new(),
            has_test,
            scale,
            icons: HashMap::new(),
            balloons: HashMap::new(),
            notices: HashMap::new(),
            waiting: VecDeque::new(),
            does,
            pressed: (0, 0),
        };
        tray.claim()?;
        Ok(tray)
    }

    /// Becomes the tray of X11, if there is none. Another one can be there for good, or be the last one of this shell that still
    /// gives its icons back, and is heard of when it goes.
    fn claim(&mut self) -> Done {
        let time = self.now()?;
        let (x, owner, selection) = (&self.x, self.owner, self.selection);
        if x.get_selection_owner(selection)?.reply()?.owner != x11rb::NONE {
            tracing::info!("X11 has another tray, whose end is waited for");
            return Ok(());
        }
        x.set_selection_owner(owner, selection, time)?;
        if x.get_selection_owner(selection)?.reply()?.owner != owner {
            return Ok(());
        }
        // Programs that were there before it wait for this.
        let news = ClientMessageEvent::new(32, self.root, self.atoms.MANAGER, [time, selection, owner, 0, 0]);
        x.send_event(false, self.root, EventMask::STRUCTURE_NOTIFY, news)?;
        Ok(x.flush()?)
    }

    fn serve(mut self, asked: &Receiver<Do>) -> Done {
        let socket = Async::new(rustix::io::dup(self.x.stream())?)?;
        block_on(async {
            loop {
                if let Some(event) =
                    self.waiting.pop_front().map_or_else(|| self.x.poll_for_event(), |e| Ok(Some(e)))?
                {
                    note(self.hear(event).await);
                    continue;
                }
                let next = self.read_one().await;
                // What was asked for has brought events along, and then nobody would hear of them.
                if next == Some(Duration::ZERO) {
                    continue;
                }
                self.x.flush()?;
                let time = async {
                    match next {
                        Some(next) => drop(Timer::after(next).await),
                        None => std::future::pending().await,
                    }
                    Woken::Time
                };
                let x11 = async { Woken::X11(socket.readable().await) };
                let does = async { Woken::Do(asked.recv().await.unwrap_or(Do::End)) };
                match or(x11, or(does, time)).await {
                    Woken::X11(ready) => ready?,
                    Woken::Time => {}
                    Woken::Do(Do::End) => return self.let_go(),
                    Woken::Do(Do::Press { window, button, at }) => {
                        note(self.press(window, button, at));
                        note(self.has_clicked());
                    }
                    Woken::Do(Do::Scale(scale)) => {
                        self.scale = scale;
                        let all: Vec<_> = self.icons.keys().copied().collect();
                        all.into_iter().for_each(|window| note(self.fit(window)));
                    }
                }
            }
        })
    }

    /// Gives the windows back, for a tray that comes after this one.
    fn let_go(&mut self) -> Done {
        let icons = std::mem::take(&mut self.icons);
        for (window, icon) in icons {
            if self.parent_of_same(window)?.is_some() {
                self.x.unmap_window(window)?;
                self.x.reparent_window(window, self.root, 0, 0)?;
                self.release(window)?;
            }
            self.x.destroy_window(icon.frame)?;
        }
        Ok(self.x.sync()?)
    }

    /// The parent of a window. None when it has gone since the event that is looked at now, also when another
    /// one has its number: that one was made or the first one ended in between, which is among the events that come next.
    fn parent_of_same(&mut self, window: u32) -> Done<Option<u32>> {
        let there = self.x.query_tree(window)?.reply();
        while let Some(event) = self.x.poll_for_event()? {
            self.waiting.push_back(event);
        }
        let is_other = self.waiting.iter().any(|event| match event {
            Event::DestroyNotify(gone) => gone.window == window,
            Event::CreateNotify(new) => new.window == window,
            _ => false,
        });
        Ok(there.ok().map(|there| there.parent).filter(|_| !is_other))
    }

    /// A window is its program's again.
    fn release(&self, window: u32) -> Done {
        // Smithay keeps its copy of one that is deleted.
        self.mark(window, "")?;
        self.x.change_save_set(SetMode::DELETE, window)?;
        Ok(())
    }

    fn mark(&self, window: u32, mark: &str) -> Done {
        let name = self.atoms._NET_STARTUP_ID;
        self.x.change_property8(PropMode::REPLACE, window, name, AtomEnum::STRING, mark.as_bytes())?;
        Ok(())
    }

    /// The time of the X server. An event that names none, or the same as the one before it, is half of a double click.
    fn now(&mut self) -> Done<u32> {
        let (mark, owner) = (self.atoms._DWERG_TRAY, self.owner);
        self.x.change_property8(PropMode::APPEND, owner, mark, AtomEnum::STRING, &[])?;
        self.x.flush()?;
        loop {
            match self.x.wait_for_event()? {
                Event::PropertyNotify(told) if told.window == owner && told.atom == mark => return Ok(told.time),
                other => self.waiting.push_back(other),
            }
        }
    }

    async fn hear(&mut self, event: Event) -> Done {
        match event {
            Event::ClientMessage(said) if said.type_ == self.atoms._NET_SYSTEM_TRAY_OPCODE && said.format == 32 => {
                let [_, what, one, two, three] = said.data.as_data32();
                match what {
                    DOCK => self.dock(one).await?,
                    BALLOON => {
                        let left = usize::try_from(two)?;
                        let timeout = i32::try_from(one).unwrap_or(-1);
                        if left <= LONGEST && self.icons.contains_key(&said.window) {
                            self.balloons.insert(said.window, Balloon { id: three, left, timeout, text: Vec::new() });
                        }
                    }
                    NO_BALLOON => {
                        self.balloons.remove(&said.window);
                        let shown = self.notices.remove(&(said.window, one));
                        if let Some((notice, icon)) = shown.zip(self.icons.get(&said.window)) {
                            notify::close(&icon.published.bus, &notice).await;
                        }
                    }
                    _ => {}
                }
            }
            Event::ClientMessage(said)
                if said.type_ == self.atoms._NET_SYSTEM_TRAY_MESSAGE_DATA && said.format == 8 =>
            {
                let Some(balloon) = self.balloons.get_mut(&said.window) else { return Ok(()) };
                let piece = said.data.as_data8();
                let piece = &piece[..balloon.left.min(piece.len())];
                balloon.text.extend_from_slice(piece);
                balloon.left -= piece.len();
                if balloon.left == 0
                    && let Some(balloon) = self.balloons.remove(&said.window)
                {
                    self.tell(said.window, balloon).await?;
                }
            }
            Event::ClientMessage(said) if said.type_ == self.atoms._DWERG_TRAY => {
                self.press_beside()?;
                self.has_clicked()?;
            }
            Event::DamageNotify(drawn) => {
                self.x.damage_subtract(drawn.damage, x11rb::NONE, x11rb::NONE)?;
                if let Some(icon) = self.icons.get_mut(&drawn.drawable) {
                    icon.is_new = true;
                }
            }
            Event::PropertyNotify(told) if told.atom == self.atoms._XEMBED_INFO => {
                if self.icons.contains_key(&told.window) {
                    self.follow_wish(told.window)?;
                }
            }
            Event::PropertyNotify(told) if [AtomEnum::WM_NAME.into(), self.atoms._NET_WM_NAME].contains(&told.atom) => {
                self.show(told.window, None).await?;
            }
            Event::MapNotify(told) => self.seen(told.window, true).await?,
            Event::UnmapNotify(told) => self.seen(told.window, false).await?,
            Event::ConfigureNotify(told) => {
                if let Some(icon) = self.icons.get_mut(&told.window)
                    && icon.size != (told.width, told.height)
                {
                    icon.size = (told.width, told.height);
                    icon.is_new = true;
                    let size = ConfigureWindowAux::new().width(u32::from(told.width)).height(u32::from(told.height));
                    self.x.configure_window(icon.frame, &size)?;
                }
            }
            Event::ReparentNotify(told) => {
                if let Some(icon) = self.icons.get(&told.window).filter(|icon| icon.frame != told.parent) {
                    // Its program has taken it, and can show it as a window from here on.
                    self.x.damage_destroy(icon.damage)?;
                    self.forget(told.window)?;
                    if self.parent_of_same(told.window)?.is_some() {
                        self.release(told.window)?;
                    }
                }
            }
            Event::SelectionClear(lost) if lost.selection == self.selection => self.let_go()?,
            Event::XfixesSelectionNotify(told) if told.selection == self.selection && told.owner != self.owner => {
                self.claim()?;
            }
            Event::DestroyNotify(told) => self.forget(told.window)?,
            _ => {}
        }
        Ok(())
    }

    fn forget(&mut self, window: u32) -> Done {
        if let Some(icon) = self.icons.remove(&window) {
            self.x.destroy_window(icon.frame)?;
        }
        self.balloons.remove(&window);
        self.notices.retain(|(of, _), _| *of != window);
        Ok(())
    }

    async fn seen(&mut self, window: u32, shown: bool) -> Done {
        if let Some(icon) = self.icons.get_mut(&window) {
            icon.shown = shown;
            icon.is_new = shown;
            self.show(window, None).await?;
        }
        Ok(())
    }

    /// Takes a window in.
    async fn dock(&mut self, window: u32) -> Done {
        if self.icons.contains_key(&window) {
            return Ok(());
        }
        let visual = self.x.get_window_attributes(window)?.reply()?.visual;
        let depth = self.x.get_geometry(window)?.reply()?.depth;
        let size = self.size_for(window)?;
        let colours = match self.colours.get(&visual) {
            Some(colours) => *colours,
            None => {
                let colours = self.x.generate_id()?;
                self.x.create_colormap(ColormapAlloc::NONE, colours, self.root, visual)?.check()?;
                self.colours.insert(visual, colours);
                colours
            }
        };
        let frame = self.x.generate_id()?;
        let more = CreateWindowAux::new()
            .override_redirect(1)
            .colormap(colours)
            .border_pixel(0)
            .background_pixel(if depth == 32 { 0 } else { BEHIND });
        let kind = WindowClass::INPUT_OUTPUT;
        self.x.create_window(depth, frame, self.root, 0, 0, size.0, size.1, 0, kind, visual, &more)?;
        let taken = self.take_in(window, frame);
        if !matches!(taken, Ok(true)) {
            self.x.destroy_window(frame)?;
            self.x.flush()?;
            return taken.map(|_| tracing::debug!("the program of an old icon has gone before that was taken in"));
        }
        let place = ConfigureWindowAux::new().x(0).y(0).width(u32::from(size.0)).height(u32::from(size.1));
        self.x.configure_window(window, &place.border_width(0))?;
        self.x.configure_window(frame, &ConfigureWindowAux::new().stack_mode(StackMode::BELOW))?;
        self.x.map_window(frame)?;
        let damage = self.x.generate_id()?;
        self.x.damage_create(damage, window, ReportLevel::NON_EMPTY)?;
        let word = [x11rb::CURRENT_TIME, EMBEDDED, 0, frame, 0];
        let word = ClientMessageEvent::new(32, window, self.atoms._XEMBED, word);
        self.x.send_event(false, window, EventMask::NO_EVENT, word)?;
        let (id, title) = self.names(window)?;
        let face = Face { id, title, ..Face::default() };
        let published = Published::new(window, face, self.does.clone()).await?;
        let icon = Icon { frame, size, shown: false, is_new: false, read: None, damage, published };
        self.icons.insert(window, icon);
        self.follow_wish(window)
    }

    /// Puts a window into its frame. False when it is not the one that asked for that.
    fn take_in(&mut self, window: u32, frame: u32) -> Done<bool> {
        let Some(parent) = self.parent_of_same(window)? else { return Ok(false) };
        // Nobody tells of a window that opens in another one. That of a program is in one of the window manager's at most.
        let mask = self.x.setup().resource_id_mask;
        if parent != self.root && parent & !mask != self.manager & !mask {
            return Ok(false);
        }
        let hears = EventMask::STRUCTURE_NOTIFY | EventMask::PROPERTY_CHANGE;
        self.x.change_window_attributes(window, &ChangeWindowAttributesAux::new().event_mask(hears))?;
        self.x.reparent_window(window, frame, 0, 0)?.check()?;
        for window in [frame, window] {
            self.mark(window, &format!("{ICON} {frame}"))?;
        }
        // Without this the end of the shell would be that of the window, and many a program does not make another.
        self.x.change_save_set(SetMode::INSERT, window)?;
        if self.parent_of_same(window)?.is_some() {
            return Ok(true);
        }
        // Another one can have got the number just before it was put in here, and the end of the frame would be its own.
        self.x.reparent_window(window, parent, 0, 0)?;
        self.release(window)?;
        Ok(false)
    }

    /// Shows a window as its program wants it. One that says nothing wants to be seen.
    fn follow_wish(&self, window: u32) -> Done {
        let name = self.atoms._XEMBED_INFO;
        let info = self.x.get_property(false, window, name, AtomEnum::ANY, 0, 2)?.reply()?;
        let flags = info.value32().and_then(|mut words| words.nth(1));
        if flags.is_none_or(|flags| flags & MAPPED != 0) {
            self.x.map_window(window)?;
        } else {
            self.x.unmap_window(window)?;
        }
        Ok(())
    }

    /// The size of an icon: that in the bar, or a larger one that its program insists on.
    fn size_for(&self, window: u32) -> Done<(u16, u16)> {
        let side = (SIDE * self.scale).round().clamp(1., LARGEST.into()) as i32;
        let hints = WmSizeHints::get_normal_hints(&self.x, window)?.reply_unchecked()?;
        let least = hints.and_then(|hints| hints.min_size).unwrap_or_default();
        let side = |least: i32| u16::try_from(side.max(least)).unwrap_or(LARGEST).min(LARGEST);
        Ok((side(least.0), side(least.1)))
    }

    fn fit(&self, window: u32) -> Done {
        let (width, height) = self.size_for(window)?;
        // The frame follows it.
        let size = ConfigureWindowAux::new().width(u32::from(width)).height(u32::from(height));
        self.x.configure_window(window, &size)?;
        Ok(())
    }

    /// What a program calls itself, and what the icon is called.
    fn names(&self, window: u32) -> Done<(String, String)> {
        let text = |name: u32| -> Done<Vec<u8>> {
            Ok(self.x.get_property(false, window, name, AtomEnum::ANY, 0, 256)?.reply()?.value)
        };
        let latin = |bytes: Vec<u8>| bytes.into_iter().map(char::from).collect::<String>();
        let class = latin(text(AtomEnum::WM_CLASS.into())?);
        let class = class.split('\0').rfind(|name| !name.is_empty()).unwrap_or("X11").to_owned();
        let title = String::from_utf8(text(self.atoms._NET_WM_NAME)?).unwrap_or_default();
        let title = if title.is_empty() { latin(text(AtomEnum::WM_NAME.into())?) } else { title };
        Ok((class, title))
    }

    /// Says what is known of an icon now, with another picture if there is one.
    async fn show(&mut self, window: u32, picture: Option<picture::Picture>) -> Done {
        if !self.icons.contains_key(&window) {
            return Ok(());
        }
        let (_, title) = self.names(window)?;
        let Some(icon) = self.icons.get_mut(&window) else { return Ok(()) };
        let before = icon.published.face();
        let picture = picture.or_else(|| before.picture.clone());
        let face = Face { id: before.id.clone(), title, picture, shown: icon.shown };
        Ok(icon.published.show(face).await?)
    }

    /// Reads the picture of one icon that has another, if it is time for that. Gives how long it is until the next one.
    async fn read_one(&mut self) -> Option<Duration> {
        let wait = |icon: &Icon| icon.read.map_or(Duration::ZERO, |read| READS.saturating_sub(read.elapsed()));
        let new = self.icons.iter().filter(|(_, icon)| icon.is_new && icon.shown);
        let (window, wait) = new.map(|(window, icon)| (*window, wait(icon))).min_by_key(|(_, wait)| *wait)?;
        if !wait.is_zero() {
            return Some(wait);
        }
        if let Some(icon) = self.icons.get_mut(&window) {
            icon.is_new = false;
            icon.read = Some(Instant::now());
        }
        match self.picture_of(window) {
            Ok(Some(picture)) => note(self.show(window, Some(picture)).await),
            Ok(None) => {}
            Err(error) => note(Err(error)),
        }
        Some(Duration::ZERO)
    }

    fn picture_of(&self, window: u32) -> Done<Option<picture::Picture>> {
        let there = self.x.get_geometry(window)?.reply()?;
        let (width, height) = (there.width.min(LARGEST), there.height.min(LARGEST));
        let image = self.x.get_image(ImageFormat::Z_PIXMAP, window, 0, 0, width, height, u32::MAX)?.reply()?;
        let setup = self.x.setup();
        let format = setup.pixmap_formats.iter().find(|format| format.depth == image.depth);
        if format.is_none_or(|format| format.bits_per_pixel != 32) {
            return Err(format!("an icon with a depth of {} is not known", image.depth).into());
        }
        let number =
            if setup.image_byte_order == ImageOrder::LSB_FIRST { u32::from_le_bytes } else { u32::from_be_bytes };
        let pixels: Vec<u32> = image.data.as_chunks().0.iter().copied().map(number).collect();
        Ok(picture(&pixels, width.into(), image.depth == 32))
    }

    /// Clicks on an icon. What its program opens then belongs to this point, which is at the edge of the bar.
    fn press(&mut self, window: u32, button: u8, at: (i16, i16)) -> Done {
        let Some(&Icon { frame, size: (width, height), .. }) = self.icons.get(&window) else { return Ok(()) };
        // Some programs go by the lower edge of their icon, and others by the pointer.
        let corner = (i32::from(at.0) - i32::from(width) / 2, i32::from(at.1) - i32::from(height));
        let middle = ((width / 2) as i16, (height / 2) as i16);
        let listener = self.listener(window, middle)?;
        if self.parent_of_same(window)? != Some(frame) {
            return Ok(());
        }
        let place = ConfigureWindowAux::new().x(corner.0).y(corner.1);
        self.x.configure_window(frame, &place)?;
        // Wine hit-tests the root point. The bottom edge of the icon is already outside it.
        let center = self.x.translate_coordinates(window, self.root, middle.0, middle.1)?.reply()?;
        let point = (center.dst_x, center.dst_y);
        self.pressed = at;
        match listener {
            Some((to, at_it)) => {
                let time = self.now()?;
                self.send_click(to, button, time, point, at_it)?;
            }
            // GTK 3 hears of buttons through the second version of XInput, whose events nobody can send.
            None if self.has_test => {
                self.x.configure_window(frame, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))?;
                let sent = self.move_and_click(button, point);
                self.x.configure_window(frame, &ConfigureWindowAux::new().stack_mode(StackMode::BELOW))?;
                sent?;
            }
            None => tracing::debug!("nobody hears a click on an old icon"),
        }
        Ok(self.x.flush()?)
    }

    /// Tells the compositor that X's pointer may be on an icon now.
    fn has_clicked(&self) -> Done {
        self.mark(self.owner, TRAY)?;
        Ok(self.x.flush()?)
    }

    /// The innermost window at a point that wants to hear of buttons, and the point in it.
    fn listener(&self, icon: u32, at: (i16, i16)) -> Done<Option<(u32, (i16, i16))>> {
        let wanted = u32::from(EventMask::BUTTON_PRESS) | u32::from(EventMask::BUTTON_RELEASE);
        let (mut window, mut at, mut found) = (icon, at, None);
        for _ in 0..DEEPEST {
            if u32::from(self.x.get_window_attributes(window)?.reply()?.all_event_masks) & wanted != 0 {
                found = Some((window, at));
            }
            let mut inner = None;
            for child in self.x.query_tree(window)?.reply()?.children.into_iter().rev() {
                let place = self.x.get_geometry(child)?.reply()?;
                let there = (at.0.saturating_sub(place.x), at.1.saturating_sub(place.y));
                let is_in = |at: i16, length: u16| at >= 0 && i32::from(at) < i32::from(length);
                if is_in(there.0, place.width)
                    && is_in(there.1, place.height)
                    && self.x.get_window_attributes(child)?.reply()?.map_state == MapState::VIEWABLE
                {
                    inner = Some((child, there));
                    break;
                }
            }
            let Some(next) = inner else { break };
            (window, at) = next;
        }
        Ok(found)
    }

    fn send_click(&self, to: u32, button: u8, time: u32, at: (i16, i16), at_it: (i16, i16)) -> Done {
        // For a program that asks where the pointer is. X11 has it where it left the last window of X11.
        self.x.warp_pointer(x11rb::NONE, self.root, 0, 0, 0, 0, at.0, at.1)?;
        let crosses = |kind: u8| EnterNotifyEvent {
            response_type: kind,
            detail: NotifyDetail::NONLINEAR,
            sequence: 0,
            time,
            root: self.root,
            event: to,
            child: x11rb::NONE,
            root_x: at.0,
            root_y: at.1,
            event_x: at_it.0,
            event_y: at_it.1,
            state: KeyButMask::default(),
            mode: NotifyMode::NORMAL,
            same_screen_focus: 1,
        };
        let presses = |kind: u8, state: KeyButMask| ButtonPressEvent {
            response_type: kind,
            detail: button,
            sequence: 0,
            time,
            root: self.root,
            event: to,
            child: x11rb::NONE,
            root_x: at.0,
            root_y: at.1,
            event_x: at_it.0,
            event_y: at_it.1,
            state,
            same_screen: true,
        };
        let held = KeyButMask::from(1_u16 << (7 + button));
        self.x.send_event(false, to, EventMask::ENTER_WINDOW, crosses(ENTER_NOTIFY_EVENT))?;
        self.x.send_event(false, to, EventMask::BUTTON_PRESS, presses(BUTTON_PRESS_EVENT, KeyButMask::default()))?;
        self.x.send_event(false, to, EventMask::BUTTON_RELEASE, presses(BUTTON_RELEASE_EVENT, held))?;
        self.x.send_event(false, to, EventMask::LEAVE_WINDOW, crosses(LEAVE_NOTIFY_EVENT))?;
        Ok(())
    }

    /// Has the X server itself make a click, on the window that is uppermost there.
    fn move_and_click(&self, button: u8, (x, y): (i16, i16)) -> Done {
        self.x.xtest_fake_input(MOTION_NOTIFY_EVENT, 0, x11rb::CURRENT_TIME, self.root, x, y, 0)?;
        for kind in [BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT] {
            self.x.xtest_fake_input(kind, button, x11rb::CURRENT_TIME, self.root, x, y, 0)?;
        }
        Ok(())
    }

    /// The user has pressed on something that is not of X11. A program whose menu is open holds the pointer of X11 and hears of
    /// this click, which is on a window of this tray and does nothing else.
    fn press_beside(&mut self) -> Done {
        if !self.has_test {
            return Ok(());
        }
        let at = (self.pressed.0, self.pressed.1.saturating_sub(2));
        let place = ConfigureWindowAux::new().x(i32::from(at.0)).y(i32::from(at.1)).stack_mode(StackMode::ABOVE);
        self.x.configure_window(self.beside, &place)?;
        self.x.map_window(self.beside)?;
        self.move_and_click(item::LEFT, at)?;
        self.x.unmap_window(self.beside)?;
        Ok(self.x.flush()?)
    }

    /// Shows a balloon as a notification.
    async fn tell(&mut self, window: u32, balloon: Balloon) -> Done {
        let Some(icon) = self.icons.get(&window) else { return Ok(()) };
        let text = String::from_utf8_lossy(&balloon.text);
        let (first, rest) = text.trim().split_once('\n').unwrap_or((text.trim(), ""));
        let rest = rest.trim().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        let face = icon.published.face();
        let name = if face.title.is_empty() { &face.id } else { &face.title };
        let mut hints = HashMap::<&str, Value<'_>>::new();
        if let Some((width, height, bytes)) = &face.picture {
            let coloured: Vec<u8> = bytes.as_chunks().0.iter().flat_map(|[a, r, g, b]| [*r, *g, *b, *a]).collect();
            hints.insert("image-data", Value::from((*width, *height, width * 4, true, 8, 4, coloured)));
        }
        let none: [&str; 0] = [];
        let what = &(name, 0_u32, "", first, rest, &none[..], hints, balloon.timeout);
        let [name, path] = ["org.freedesktop.Notifications", "/org/freedesktop/Notifications"];
        let said = icon.published.bus.call_method(Some(name), path, Some(name), "Notify", what).await?;
        let own = self.notices.keys().filter(|(of, _)| *of == window);
        // The app chooses the names.
        if let Some(first) = own.clone().min().copied().filter(|_| own.count() >= MAX_NOTICES) {
            self.notices.remove(&first);
        }
        self.notices.insert((window, balloon.id), Shown::answered(&said)?);
        Ok(())
    }
}

/// What goes wrong with one icon is mostly that its window is gone, which is heard of in another way.
fn note(done: Done) {
    if let Err(error) = done {
        tracing::debug!("an old icon: {error}");
    }
}
