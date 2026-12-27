//! The same as `dwerg-window` for X11.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use rustix::system::uname;
use x11rb::{
    connection::Connection as _,
    protocol::{
        Event,
        xproto::{AtomEnum, ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, WindowClass},
    },
    wrapper::ConnectionExt as _,
};

fn main() {
    // The display, and the name of the machine that it says it runs on, or `late` for one that says so when it is first asked.
    let (app, screen) = x11rb::connect(Some(&std::env::args().nth(1).unwrap())).unwrap();
    let (root, visual) = (app.setup().roots[screen].root, app.setup().roots[screen].root_visual);
    let atom = |name: &str| app.intern_atom(false, name.as_bytes()).unwrap().reply().unwrap().atom;
    let (protocols, ping, process) = (atom("WM_PROTOCOLS"), atom("_NET_WM_PING"), atom("_NET_WM_PID"));
    let window = app.generate_id().unwrap();
    let gray = CreateWindowAux::new().background_pixel(0x80_8080).event_mask(EventMask::BUTTON_PRESS);
    app.create_window(24, window, root, 0, 0, 600, 400, 0, WindowClass::INPUT_OUTPUT, visual, &gray).unwrap();
    app.change_property8(PropMode::REPLACE, window, AtomEnum::WM_NAME, AtomEnum::STRING, b"Shopping").unwrap();
    app.change_property32(PropMode::REPLACE, window, protocols, AtomEnum::ATOM, &[ping]).unwrap();
    let mut machine = std::env::args().nth(2);
    let mut is_late = machine.take_if(|machine| machine == "late").is_some();
    let machine = machine.unwrap_or_else(|| uname().nodename().to_str().unwrap().into());
    let say = || {
        let (own, name) = ([std::process::id()], AtomEnum::WM_CLIENT_MACHINE);
        app.change_property32(PropMode::REPLACE, window, process, AtomEnum::CARDINAL, &own).unwrap();
        app.change_property8(PropMode::REPLACE, window, name, AtomEnum::STRING, machine.as_bytes()).unwrap();
    };
    if !is_late {
        say();
    }
    app.map_window(window).unwrap();
    app.flush().unwrap();
    loop {
        if let Event::ClientMessage(asked) = app.wait_for_event().unwrap()
            && asked.data.as_data32()[0] == ping
        {
            if std::mem::take(&mut is_late) {
                say();
            }
            let to = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
            app.send_event(false, root, to, ClientMessageEvent { window: root, ..asked }).unwrap();
            app.flush().unwrap();
        }
    }
}
