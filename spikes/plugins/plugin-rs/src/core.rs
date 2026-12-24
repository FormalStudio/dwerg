//! Core WebAssembly has no strings, so events and trees cross as JSON in the plugin's memory.

use std::cell::RefCell;

use proto::HostCall;

use crate::{Host, Plugin, ThePlugin};

#[link(wasm_import_module = "dwerg")]
unsafe extern "C" {
    #[link_name = "call"]
    fn host_call(pointer: *const u8, length: usize) -> u32;
    #[link_name = "log"]
    fn host_log(pointer: *const u8, length: usize);
}

struct Imports;

impl Host for Imports {
    fn call(&mut self, call: HostCall) -> u32 {
        let json = serde_json::to_vec(&call).expect("a request is always valid json");
        // SAFETY: the host only reads the bytes during the call.
        unsafe { host_call(json.as_ptr(), json.len()) }
    }
}

thread_local! {
    static PLUGIN: RefCell<Option<ThePlugin>> = const { RefCell::new(None) };
    static BUFFER: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Where the host writes the next argument.
#[unsafe(no_mangle)]
extern "C" fn reserve(length: usize) -> *mut u8 {
    BUFFER.with_borrow_mut(|buffer| {
        buffer.clear();
        buffer.resize(length, 0);
        buffer.as_mut_ptr()
    })
}

fn render(plugin: &ThePlugin) -> u64 {
    BUFFER.with_borrow_mut(|buffer| {
        buffer.clear();
        serde_json::to_writer(&mut *buffer, &plugin.view()).expect("a tree is always valid json");
        (buffer.as_ptr() as u64) << 32 | buffer.len() as u64
    })
}

#[unsafe(no_mangle)]
extern "C" fn start() -> u64 {
    std::panic::set_hook(Box::new(|panic| {
        let line = panic.to_string();
        // SAFETY: the host only reads the bytes during the call.
        unsafe { host_log(line.as_ptr(), line.len()) }
    }));
    let settings = BUFFER.with_borrow(|buffer| String::from_utf8_lossy(buffer).into_owned());
    let plugin = ThePlugin::start(&settings, &mut Imports);
    let tree = render(&plugin);
    PLUGIN.set(Some(plugin));
    tree
}

#[unsafe(no_mangle)]
extern "C" fn handle() -> u64 {
    let event = BUFFER.with_borrow(|buffer| serde_json::from_slice(buffer)).expect("the host sends valid events");
    PLUGIN.with_borrow_mut(|plugin| {
        let plugin = plugin.as_mut().expect("start runs first");
        plugin.handle(event, &mut Imports);
        render(plugin)
    })
}
