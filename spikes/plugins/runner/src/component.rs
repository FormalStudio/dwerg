use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::thread::{self, Thread};
use std::time::Duration;

use proto::{Event, HostCall, Kind, MAX_CALLS, Node};
use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Config, Store, StoreLimits, StoreLimitsBuilder, UpdateDeadline};

use crate::{BUDGET, Instance, MEMORY, Output, cpu_time};

mod bindings {
    wasmtime::component::bindgen!({ path: "../wit", world: "plugin" });
}

use bindings::Plugin;
use bindings::dwerg::plugin::{host, types};

const EPOCH: Duration = Duration::from_millis(10);

fn config(target: Option<&str>) -> wasmtime::Result<Config> {
    let mut config = Config::new();
    config.epoch_interruption(true);
    config.max_wasm_stack(256 * 1024);
    if let Some(target) = target {
        config.target(target)?;
    }
    Ok(config)
}

#[cfg(feature = "wasmtime-jit")]
pub fn precompile(from: &str, to: &str, target: Option<&str>) -> wasmtime::Result<()> {
    let engine = wasmtime::Engine::new(&config(target)?)?;
    std::fs::write(to, engine.precompile_component(&std::fs::read(from)?)?)?;
    Ok(())
}

/// Wakes only while a plugin runs, so an idle runner sleeps.
#[derive(Clone)]
struct Ticker {
    running: Arc<AtomicBool>,
    thread: Thread,
}

impl Ticker {
    fn new(engine: wasmtime::Engine) -> Self {
        let running = Arc::new(AtomicBool::new(false));
        let (ready, started) = channel();
        let handle = thread::Builder::new().stack_size(64 * 1024).spawn({
            let running = running.clone();
            move || {
                ready.send(()).expect("the starting thread waits");
                loop {
                    if running.load(Ordering::Acquire) {
                        thread::sleep(EPOCH);
                        engine.increment_epoch();
                    } else {
                        thread::park();
                    }
                }
            }
        });
        // The thread's own setup makes system calls the sandbox is about to refuse.
        started.recv().expect("ticker thread");
        Ticker { running, thread: handle.expect("ticker thread").thread().clone() }
    }
}

struct State {
    limits: StoreLimits,
    calls: Vec<(u32, HostCall)>,
    last: u32,
    deadline: Duration,
    log: String,
}

impl types::Host for State {}

impl host::Host for State {
    fn call(&mut self, call: types::HostCall) -> u32 {
        self.last += 1;
        // One past the limit is enough for the runner to refuse the batch.
        if self.calls.len() <= MAX_CALLS {
            let call = match call {
                types::HostCall::Every(ms) => HostCall::Every { ms },
                types::HostCall::Dbus(call) => HostCall::Dbus { name: call.name, path: call.path, member: call.member },
            };
            self.calls.push((self.last, call));
        }
        self.last
    }

    fn log(&mut self, line: String) {
        self.log = line;
    }
}

pub struct Engine {
    engine: wasmtime::Engine,
    ticker: Ticker,
}

impl Engine {
    pub fn new() -> Self {
        let target = std::env::var("DWERG_TARGET").ok();
        let engine = config(target.as_deref()).and_then(|config| wasmtime::Engine::new(&config)).expect("engine");
        // Started now because the sandbox allows no new threads.
        let ticker = Ticker::new(engine.clone());
        Engine { engine, ticker }
    }

    pub fn load(&mut self, path: &Path, settings: &str) -> Result<(Box<dyn Instance>, Output), String> {
        let text = |error: wasmtime::Error| format!("{error:#}");
        let component = if path.extension().is_some_and(|extension| extension == "wasm") {
            compile(&self.engine, path)?
        } else {
            // SAFETY: the shell compiled this file itself when the plugin was installed.
            unsafe { Component::deserialize_file(&self.engine, path) }.map_err(text)?
        };
        let mut linker = Linker::<State>::new(&self.engine);
        host::add_to_linker::<_, HasSelf<_>>(&mut linker, |state| state).map_err(text)?;
        linker.define_unknown_imports_as_traps(&component).map_err(text)?;
        let limits = StoreLimitsBuilder::new().memory_size(MEMORY).trap_on_grow_failure(true).build();
        let state = State { limits, calls: Vec::new(), last: 0, deadline: Duration::MAX, log: String::new() };
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limits);
        store.epoch_deadline_callback(|store| {
            if cpu_time() > store.data().deadline {
                return Err(wasmtime::Error::msg(format!(
                    "it used more than {} ms of processor time",
                    BUDGET.as_millis()
                )));
            }
            Ok(UpdateDeadline::Continue(1))
        });
        let mut running = Running { store, ticker: self.ticker.clone(), plugin: None };
        let output = running.run(|store, plugin| {
            let bindings = Plugin::instantiate(&mut *store, &component, &linker)?;
            let nodes = bindings.call_start(&mut *store, settings)?;
            *plugin = Some(bindings);
            Ok(nodes)
        })?;
        Ok((Box::new(running), output))
    }
}

#[cfg(feature = "wasmtime-jit")]
fn compile(engine: &wasmtime::Engine, path: &Path) -> Result<Component, String> {
    Component::from_file(engine, path).map_err(|error| format!("{error:#}"))
}

#[cfg(not(feature = "wasmtime-jit"))]
fn compile(_: &wasmtime::Engine, _: &Path) -> Result<Component, String> {
    Err("this runner only loads compiled components".into())
}

struct Running {
    store: Store<State>,
    ticker: Ticker,
    plugin: Option<Plugin>,
}

impl Running {
    fn run(
        &mut self,
        work: impl FnOnce(&mut Store<State>, &mut Option<Plugin>) -> wasmtime::Result<Vec<types::Node>>,
    ) -> Result<Output, String> {
        self.store.data_mut().deadline = cpu_time() + BUDGET;
        self.store.set_epoch_deadline(1);
        self.ticker.running.store(true, Ordering::Release);
        self.ticker.thread.unpark();
        let result = work(&mut self.store, &mut self.plugin);
        self.ticker.running.store(false, Ordering::Release);
        let state = self.store.data_mut();
        let calls = std::mem::take(&mut state.calls);
        let nodes = result.map_err(|error| match state.log.as_str() {
            "" => format!("{:#}", error.root_cause()),
            log => log.to_owned(),
        })?;
        let tree = tree(&mut nodes.into_iter()).ok_or("its interface is not a tree")?;
        Ok(Output { tree, calls })
    }
}

impl Instance for Running {
    fn handle(&mut self, event: &Event) -> Result<Output, String> {
        let event = match event {
            Event::Timer { id } => types::Event::Timer(*id),
            Event::Action { id } => types::Event::Action(id.clone()),
            Event::Reply { id, ok, body } => types::Event::Reply(types::Reply { id: *id, ok: *ok, body: body.clone() }),
        };
        self.run(|store, plugin| plugin.as_ref().expect("loaded").call_handle(store, &event))
    }
}

fn tree(nodes: &mut impl Iterator<Item = types::Node>) -> Option<Node> {
    let node = nodes.next()?;
    let kind = match node.kind {
        types::Kind::Root => Kind::Root,
        types::Kind::Row => Kind::Row,
        types::Kind::Column => Kind::Column,
        types::Kind::List => Kind::List,
        types::Kind::Label => Kind::Label,
        types::Kind::Icon => Kind::Icon,
        types::Kind::Button => Kind::Button,
        types::Kind::Toggle => Kind::Toggle,
    };
    let children = (0..node.children).map(|_| tree(nodes)).collect::<Option<Vec<_>>>()?;
    Some(Node { kind, key: node.key, text: node.text, on: node.on, action: node.action, children })
}
