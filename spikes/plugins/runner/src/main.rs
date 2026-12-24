//! Runs plugins for the shell. The shell's socket is standard input.

#[cfg(feature = "quickjs")]
#[path = "quickjs.rs"]
mod engine;
#[cfg(feature = "wasmtime")]
#[path = "component.rs"]
mod engine;
#[cfg(feature = "wasmi")]
#[path = "wasmi.rs"]
mod engine;
#[cfg(not(any(feature = "quickjs", feature = "wasmtime", feature = "wasmi")))]
#[path = "none.rs"]
mod engine;
mod sandbox;

use std::collections::HashMap;
use std::os::fd::FromRawFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use proto::{Event, FromRunner, HostCall, MAX_CALLS, MAX_NODES, Node, ToRunner, diff, receive, send};

/// CPU time one call may take. Not wall time: a busy machine must not stop a well-behaved plugin.
#[allow(dead_code)]
const BUDGET: Duration = Duration::from_millis(100);
#[allow(dead_code)]
const MEMORY: usize = 32 * 1024 * 1024;

struct Output {
    tree: Node,
    calls: Vec<(u32, HostCall)>,
}

trait Instance {
    fn handle(&mut self, event: &Event) -> Result<Output, String>;
}

struct Slot {
    instance: Box<dyn Instance>,
    tree: Node,
}

#[allow(dead_code)]
fn cpu_time() -> Duration {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `time` is a valid timespec to write to.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
    Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
}

fn checked(output: Output) -> Result<Output, String> {
    if output.tree.count() > MAX_NODES {
        return Err(format!("its interface has more than {MAX_NODES} elements"));
    }
    if output.calls.len() > MAX_CALLS {
        return Err(format!("it made more than {MAX_CALLS} requests at once"));
    }
    Ok(output)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        #[cfg(feature = "wasmtime-jit")]
        Some("--precompile") => {
            engine::precompile(&args[2], &args[3], args.get(4).map(String::as_str)).expect("precompile")
        }
        Some("--probe") => {
            sandbox::close_files(Path::new(&args[2]));
            sandbox::close_calls();
            sandbox::probe();
        }
        Some(folder) => serve(Path::new(folder)),
        None => panic!("usage: runner <plugin folder>"),
    }
}

fn serve(folder: &Path) {
    sandbox::close_files(folder);
    let mut engine = engine::Engine::new();
    sandbox::close_calls();
    // SAFETY: the shell passes its socket as descriptor 0 and nothing else here uses it.
    let socket = unsafe { UnixStream::from_raw_fd(0) };
    let mut slots: HashMap<u32, Slot> = HashMap::new();
    while let Ok(message) = receive::<ToRunner>(&socket) {
        let answer = match message {
            ToRunner::Load { plugin, path, settings } => {
                match engine.load(Path::new(&path), &settings).and_then(|(i, output)| Ok((i, checked(output)?))) {
                    Ok((instance, output)) => {
                        let ops = vec![proto::Op::Replace { path: Vec::new(), node: output.tree.clone() }];
                        slots.insert(plugin, Slot { instance, tree: output.tree });
                        FromRunner::Done { plugin, ops, calls: output.calls }
                    }
                    Err(reason) => FromRunner::Stopped { plugin, reason },
                }
            }
            ToRunner::Event { plugin, event } => {
                let Some(slot) = slots.get_mut(&plugin) else { continue };
                match slot.instance.handle(&event).and_then(checked) {
                    Ok(output) => {
                        let ops = diff(&slot.tree, &output.tree);
                        slot.tree = output.tree;
                        FromRunner::Done { plugin, ops, calls: output.calls }
                    }
                    Err(reason) => {
                        slots.remove(&plugin);
                        FromRunner::Stopped { plugin, reason }
                    }
                }
            }
        };
        if send(&socket, &answer).is_err() {
            return;
        }
    }
}
