//! The plugin as a process that talks to the shell itself.

use std::os::fd::FromRawFd;
use std::os::unix::net::UnixStream;

use proto::{FromRunner, HostCall, Op, ToRunner, diff, receive, send};

use crate::{Host, Plugin};

#[derive(Default)]
struct Requests {
    last: u32,
    calls: Vec<(u32, HostCall)>,
}

impl Host for Requests {
    fn call(&mut self, call: HostCall) -> u32 {
        self.last += 1;
        self.calls.push((self.last, call));
        self.last
    }
}

pub fn run<P: Plugin>() {
    // SAFETY: the shell passes its socket as descriptor 0 and nothing else here uses it.
    let socket = unsafe { UnixStream::from_raw_fd(0) };
    let mut host = Requests::default();
    let Ok(ToRunner::Load { plugin: id, settings, .. }) = receive(&socket) else { return };
    let mut plugin = P::start(&settings, &mut host);
    let mut tree = plugin.view();
    let mut ops = vec![Op::Replace { path: Vec::new(), node: tree.clone() }];
    loop {
        let done = FromRunner::Done { plugin: id, ops, calls: std::mem::take(&mut host.calls) };
        if send(&socket, &done).is_err() {
            return;
        }
        let Ok(ToRunner::Event { event, .. }) = receive(&socket) else { return };
        plugin.handle(event, &mut host);
        let next = plugin.view();
        ops = diff(&tree, &next);
        tree = next;
    }
}
