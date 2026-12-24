use std::cell::RefCell;

use proto::{Event, HostCall, Kind, Node};

use crate::{Host, Plugin, ThePlugin};

mod bindings {
    wit_bindgen::generate!({ path: "../wit", world: "plugin" });
}

use bindings::Guest;
use bindings::dwerg::plugin::{host, types};

struct Imports;

impl Host for Imports {
    fn call(&mut self, call: HostCall) -> u32 {
        host::call(&match call {
            HostCall::Every { ms } => types::HostCall::Every(ms),
            HostCall::Dbus { name, path, member } => types::HostCall::Dbus(types::DbusCall { name, path, member }),
        })
    }
}

thread_local! {
    static PLUGIN: RefCell<Option<ThePlugin>> = const { RefCell::new(None) };
}

struct Component;

impl Guest for Component {
    fn start(settings: String) -> Vec<types::Node> {
        std::panic::set_hook(Box::new(|panic| host::log(&panic.to_string())));
        let plugin = ThePlugin::start(&settings, &mut Imports);
        let nodes = flatten(plugin.view());
        PLUGIN.set(Some(plugin));
        nodes
    }

    fn handle(event: types::Event) -> Vec<types::Node> {
        PLUGIN.with_borrow_mut(|plugin| {
            let plugin = plugin.as_mut().expect("start runs first");
            let event = match event {
                types::Event::Timer(id) => Event::Timer { id },
                types::Event::Action(id) => Event::Action { id },
                types::Event::Reply(reply) => Event::Reply { id: reply.id, ok: reply.ok, body: reply.body },
            };
            plugin.handle(event, &mut Imports);
            flatten(plugin.view())
        })
    }
}

fn flatten(node: Node) -> Vec<types::Node> {
    let mut nodes = Vec::new();
    push(node, &mut nodes);
    nodes
}

fn push(node: Node, nodes: &mut Vec<types::Node>) {
    let kind = match node.kind {
        Kind::Root => types::Kind::Root,
        Kind::Row => types::Kind::Row,
        Kind::Column => types::Kind::Column,
        Kind::List => types::Kind::List,
        Kind::Label => types::Kind::Label,
        Kind::Icon => types::Kind::Icon,
        Kind::Button => types::Kind::Button,
        Kind::Toggle => types::Kind::Toggle,
    };
    let children = node.children.len() as u32;
    nodes.push(types::Node { kind, key: node.key, text: node.text, on: node.on, action: node.action, children });
    for child in node.children {
        push(child, nodes);
    }
}

bindings::export!(Component with_types_in bindings);
