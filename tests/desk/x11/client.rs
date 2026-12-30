//! A scripted X11 app.

use std::{
    os::{fd::OwnedFd, unix::process::CommandExt},
    process::{Child, Command},
};

use dwerg_test::Desk;
use rustix::net::{AddressFamily, SocketAddrUnix, SocketType, connect, socket};
use x11rb::{
    connection::Connection as _,
    protocol::{
        Event,
        xproto::{
            Atom, AtomEnum, ClientMessageEvent, ConfigureWindowAux, ConnectionExt as _, CreateWindowAux, EventMask,
            PropMode, WindowClass,
        },
    },
    rust_connection::{DefaultStream, RustConnection},
    wrapper::ConnectionExt as _,
};

use crate::windows::plain;

/// Left, top, width and height.
pub type Place = (i16, i16, u16, u16);

pub struct X11App {
    pub connection: RustConnection,
    pub root: u32,
    visual: u32,
}

/// `DISPLAY` of the apps on a desk.
pub fn display(desk: &Desk) -> String {
    desk.report().x11.expect("there is no X11 display")
}

/// Connects, which starts Xwayland for the first one. Its windows are seen without what the desktop puts around them.
pub fn x11_app(desk: &Desk) -> X11App {
    plain(desk);
    let (connection, screen) = RustConnection::connect(Some(&display(desk))).unwrap();
    X11App::on(connection, screen)
}

/// One whose process has ended, with the connection in the hands of another, as a launcher leaves it.
pub fn x11_app_of_nobody(desk: &Desk) -> X11App {
    let (app, mut launcher) = x11_app_of(desk, &mut Command::new("true"));
    assert!(launcher.wait().unwrap().success());
    app
}

/// One that is another process than this for all who ask.
#[allow(clippy::disallowed_methods, reason = "this process is no compositor that has to protect what it starts")]
pub fn x11_app_of(desk: &Desk, program: &mut Command) -> (X11App, Child) {
    plain(desk);
    let number = display(desk);
    let place = SocketAddrUnix::new(format!("/tmp/.X11-unix/X{}", number.trim_start_matches(':'))).unwrap();
    let stream: OwnedFd = socket(AddressFamily::UNIX, SocketType::STREAM, None).unwrap();
    let own = stream.try_clone().unwrap();
    // SAFETY: it only makes one system call, with what was allocated before.
    unsafe { program.pre_exec(move || Ok(connect(&own, &place)?)) };
    let process = program.spawn().unwrap();
    let (stream, _) = DefaultStream::from_unix_stream(stream.into()).unwrap();
    (X11App::on(RustConnection::connect_to_stream(stream, 0).unwrap(), 0), process)
}

impl X11App {
    fn on(connection: RustConnection, screen: usize) -> Self {
        let screen = &connection.setup().roots[screen];
        let (root, visual) = (screen.root, screen.root_visual);
        Self { connection, root, visual }
    }

    pub fn atom(&self, name: &str) -> Atom {
        self.connection.intern_atom(false, name.as_bytes()).unwrap().reply().unwrap().atom
    }

    /// Makes a window of one colour that is not seen yet, and is not to get a title bar.
    pub fn window(&self, title: &str, place: Place, color: u32) -> u32 {
        let window = self.titled(title, place, color);
        self.decorated(window, false);
        window
    }

    /// Makes one that says nothing about its title bar.
    pub fn titled(&self, title: &str, place: Place, color: u32) -> u32 {
        self.create(title, place, color, false)
    }

    /// Says by the hints of Motif whether a window gets a title bar.
    pub fn decorated(&self, window: u32, is: bool) {
        let hints = self.atom("_MOTIF_WM_HINTS");
        // The second flag stands for the third number, which is about decorations: all of them, or none.
        self.numbers(window, hints, hints, &[2, 0, is.into(), 0, 0]);
        self.sync();
    }

    /// Shows a menu, which no window manager has a say in.
    pub fn menu(&self, title: &str, place: Place, color: u32) -> u32 {
        let menu = self.bare(title, place, color);
        self.show(menu);
        menu
    }

    /// Makes one that is not seen yet.
    pub fn bare(&self, title: &str, place: Place, color: u32) -> u32 {
        self.create(title, place, color, true)
    }

    fn create(&self, title: &str, place: Place, color: u32, bare: bool) -> u32 {
        let window = self.connection.generate_id().unwrap();
        self.create_as(window, title, place, color, bare);
        window
    }

    /// Ends a window and makes another one with its number, as the next app does that gets the numbers of one that has ended.
    pub fn replace(&self, window: u32, title: &str, place: Place, color: u32) {
        self.connection.destroy_window(window).unwrap();
        self.create_as(window, title, place, color, false);
    }

    fn create_as(&self, window: u32, title: &str, (x, y, width, height): Place, color: u32, bare: bool) {
        let events = EventMask::FOCUS_CHANGE
            | EventMask::KEY_PRESS
            | EventMask::KEY_RELEASE
            | EventMask::BUTTON_PRESS
            | EventMask::BUTTON_RELEASE
            | EventMask::STRUCTURE_NOTIFY;
        let more = CreateWindowAux::new()
            .background_pixel(color & 0xff_ffff)
            .event_mask(events)
            .override_redirect(u32::from(bare));
        self.connection
            .create_window(24, window, self.root, x, y, width, height, 0, WindowClass::INPUT_OUTPUT, self.visual, &more)
            .unwrap();
        self.text(window, AtomEnum::WM_NAME.into(), title);
        self.text(window, AtomEnum::WM_CLASS.into(), &format!("{title}\0{title}\0"));
    }

    pub fn text(&self, window: u32, property: Atom, text: &str) {
        self.connection
            .change_property8(PropMode::REPLACE, window, property, AtomEnum::STRING, text.as_bytes())
            .unwrap();
    }

    pub fn atoms(&self, window: u32, property: &str, values: &[&str]) {
        let values = values.iter().map(|value| self.atom(value)).collect::<Vec<_>>();
        self.numbers(window, self.atom(property), AtomEnum::ATOM, &values);
    }

    pub fn numbers(&self, window: u32, property: Atom, kind: impl Into<Atom>, values: &[u32]) {
        self.connection.change_property32(PropMode::REPLACE, window, property, kind, values).unwrap();
    }

    pub fn show(&self, window: u32) {
        self.connection.map_window(window).unwrap();
        self.sync();
    }

    pub fn configure(&self, window: u32, to: &ConfigureWindowAux) {
        self.connection.configure_window(window, to).unwrap();
        self.sync();
    }

    /// Asks the window manager for something.
    pub fn ask(&self, window: u32, what: &str, words: [u32; 5]) {
        self.message(window, self.atom(what), words);
        self.sync();
    }

    pub fn message(&self, window: u32, what: Atom, words: [u32; 5]) {
        let event = ClientMessageEvent::new(32, window, what, words);
        let to = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
        self.connection.send_event(false, self.root, to, event).unwrap();
    }

    /// Asks to be something that `_NET_WM_STATE` has a word for, or not to be it any more.
    pub fn ask_state(&self, window: u32, on: bool, [one, other]: [&str; 2]) {
        let words = [one, other].map(|word| if word.is_empty() { 0 } else { self.atom(word) });
        self.ask(window, "_NET_WM_STATE", [on.into(), words[0], words[1], 1, 0]);
    }

    /// Returns once Xwayland has done all that was asked of it.
    pub fn sync(&self) {
        self.connection.sync().unwrap();
    }

    /// What happened since the last look.
    pub fn events(&self) -> Vec<Event> {
        self.sync();
        std::iter::from_fn(|| self.connection.poll_for_event().unwrap()).collect()
    }

    /// Where a window is as its app hears it.
    pub fn place(&self, window: u32) -> Place {
        let size = self.connection.get_geometry(window).unwrap().reply().unwrap();
        let at = self.connection.translate_coordinates(window, self.root, 0, 0).unwrap().reply().unwrap();
        (at.dst_x, at.dst_y, size.width, size.height)
    }

    pub fn property(&self, window: u32, name: &str) -> Vec<u32> {
        let (name, any) = (self.atom(name), AtomEnum::ANY);
        let property = self.connection.get_property(false, window, name, any, 0, 1024).unwrap().reply().unwrap();
        property.value32().map(Iterator::collect).unwrap_or_default()
    }

    pub fn property_text(&self, window: u32, name: &str) -> String {
        let (name, any) = (self.atom(name), AtomEnum::ANY);
        let property = self.connection.get_property(false, window, name, any, 0, 1024).unwrap().reply().unwrap();
        String::from_utf8(property.value).unwrap()
    }

    /// Whether `_NET_WM_STATE` of a window has a word.
    pub fn is(&self, window: u32, state: &str) -> bool {
        self.property(window, "_NET_WM_STATE").contains(&self.atom(state))
    }
}
