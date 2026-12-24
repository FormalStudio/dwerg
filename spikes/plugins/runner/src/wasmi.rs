use std::path::Path;

use proto::{Event, HostCall, MAX_CALLS, Node};
use wasmi::{Caller, Config, Extern, Linker, Memory, Module, Store, StoreLimits, StoreLimitsBuilder, TypedFunc};

use crate::{Instance, MEMORY, Output};

/// Wasmi has no interrupt, only fuel, which counts instructions rather than time.
const FUEL: u64 = 50_000_000;

struct State {
    limits: StoreLimits,
    calls: Vec<(u32, HostCall)>,
    last: u32,
    log: String,
}

pub struct Engine {
    engine: wasmi::Engine,
}

fn argument(caller: &Caller<State>, pointer: u32, length: u32) -> Option<Vec<u8>> {
    let memory = caller.get_export("memory").and_then(Extern::into_memory)?;
    let start = pointer as usize;
    memory.data(caller).get(start..start.checked_add(length as usize)?).map(<[u8]>::to_vec)
}

impl Engine {
    pub fn new() -> Self {
        let mut config = Config::default();
        config.consume_fuel(true);
        Engine { engine: wasmi::Engine::new(&config) }
    }

    pub fn load(&mut self, path: &Path, settings: &str) -> Result<(Box<dyn Instance>, Output), String> {
        let text = |error: wasmi::Error| error.to_string();
        let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
        let module = Module::new(&self.engine, &bytes[..]).map_err(text)?;
        let mut linker = Linker::<State>::new(&self.engine);
        linker
            .func_wrap("dwerg", "call", |mut caller: Caller<State>, pointer: u32, length: u32| {
                let call = argument(&caller, pointer, length).and_then(|json| serde_json::from_slice(&json).ok());
                let state = caller.data_mut();
                state.last += 1;
                // One past the limit is enough for the runner to refuse the batch.
                if let Some(call) = call.filter(|_| state.calls.len() <= MAX_CALLS) {
                    state.calls.push((state.last, call));
                }
                state.last
            })
            .and_then(|linker| {
                linker.func_wrap("dwerg", "log", |mut caller: Caller<State>, pointer: u32, length: u32| {
                    let line = argument(&caller, pointer, length).unwrap_or_default();
                    caller.data_mut().log = String::from_utf8_lossy(&line).into_owned();
                })
            })
            .map_err(|error| error.to_string())?;
        let limits = StoreLimitsBuilder::new().memory_size(MEMORY).trap_on_grow_failure(true).build();
        let mut store = Store::new(&self.engine, State { limits, calls: Vec::new(), last: 0, log: String::new() });
        store.limiter(|state| &mut state.limits);
        store.set_fuel(FUEL).map_err(text)?;
        let instance = linker.instantiate_and_start(&mut store, &module).map_err(text)?;
        let mut running = Running {
            memory: instance.get_memory(&store, "memory").ok_or("no memory")?,
            reserve: instance.get_typed_func(&store, "reserve").map_err(text)?,
            start: instance.get_typed_func(&store, "start").map_err(text)?,
            handle: instance.get_typed_func(&store, "handle").map_err(text)?,
            store,
        };
        let output = running.run(running.start, settings.as_bytes())?;
        Ok((Box::new(running), output))
    }
}

struct Running {
    store: Store<State>,
    memory: Memory,
    reserve: TypedFunc<u32, u32>,
    start: TypedFunc<(), u64>,
    handle: TypedFunc<(), u64>,
}

impl Running {
    fn run(&mut self, function: TypedFunc<(), u64>, argument: &[u8]) -> Result<Output, String> {
        let result = self.call(function, argument);
        let state = self.store.data_mut();
        let calls = std::mem::take(&mut state.calls);
        match result {
            Ok(tree) => Ok(Output { tree, calls }),
            Err(error) if state.log.is_empty() => Err(error),
            Err(_) => Err(std::mem::take(&mut state.log)),
        }
    }

    fn call(&mut self, function: TypedFunc<(), u64>, argument: &[u8]) -> Result<Node, String> {
        let text = |error: wasmi::Error| error.to_string();
        self.store.set_fuel(FUEL).map_err(text)?;
        let pointer = self.reserve.call(&mut self.store, argument.len() as u32).map_err(text)?;
        self.memory.write(&mut self.store, pointer as usize, argument).map_err(|error| error.to_string())?;
        let packed = function.call(&mut self.store, ()).map_err(text)?;
        let (start, length) = ((packed >> 32) as usize, packed as u32 as usize);
        let json = self.memory.data(&self.store).get(start..start + length).ok_or("its interface is out of bounds")?;
        serde_json::from_slice(json).map_err(|error| format!("its interface is not valid: {error}"))
    }
}

impl Instance for Running {
    fn handle(&mut self, event: &Event) -> Result<Output, String> {
        let event = serde_json::to_vec(event).map_err(|error| error.to_string())?;
        self.run(self.handle, &event)
    }
}
