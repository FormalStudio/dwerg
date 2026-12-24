//! Says which globals a program is offered, one interface a line. Tests copy it to where a program may be, or may not.
//!
//! `dwerg-sees` connects by itself. `dwerg-sees <program>` connects, says so in a line, waits for one, hands the
//! connection to that program and ends. `dwerg-sees --lend` connects, sends the connection through the socket that is its
//! input, and stays until that closes.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
#![allow(clippy::print_stdout, reason = "the test reads it there")]

use std::{
    io::IoSlice,
    mem::MaybeUninit,
    os::{
        fd::{AsFd, AsRawFd},
        unix::net::UnixStream,
    },
    process::Command,
};

use rustix::{
    io::{FdFlags, fcntl_setfd},
    net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg},
};
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    protocol::wl_registry::{self, WlRegistry},
};

struct Globals(Vec<String>);

impl Dispatch<WlRegistry, ()> for Globals {
    fn event(
        globals: &mut Self,
        _: &WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global { interface, .. } = event {
            globals.0.push(interface);
        }
    }
}

fn main() {
    let Some(program) = std::env::args().nth(1) else {
        // From WAYLAND_SOCKET when it was handed a connection.
        let connection = Connection::connect_to_env().unwrap();
        let mut queue = connection.new_event_queue();
        connection.display().get_registry(&queue.handle(), ());
        let mut globals = Globals(Vec::new());
        queue.roundtrip(&mut globals).unwrap();
        return globals.0.iter().for_each(|global| println!("{global}"));
    };
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap();
    let stream = UnixStream::connect(format!("{dir}/{}", std::env::var("WAYLAND_DISPLAY").unwrap())).unwrap();
    if program == "--lend" {
        let input = std::io::stdin();
        let lent = [stream.as_fd()];
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut control = SendAncillaryBuffer::new(&mut space);
        control.push(SendAncillaryMessage::ScmRights(&lent));
        sendmsg(&input, &[IoSlice::new(&[0])], &mut control, SendFlags::empty()).unwrap();
        input.read_line(&mut String::new()).unwrap();
        return;
    }
    println!("connected");
    std::io::stdin().read_line(&mut String::new()).unwrap();
    fcntl_setfd(stream.as_fd(), FdFlags::empty()).unwrap();
    #[allow(clippy::zombie_processes, reason = "it is to outlive this one")]
    Command::new(program).env("WAYLAND_SOCKET", stream.as_raw_fd().to_string()).spawn().unwrap();
}
