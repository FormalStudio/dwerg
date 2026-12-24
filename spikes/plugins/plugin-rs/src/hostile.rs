use std::hint::black_box;

use proto::{Event, HostCall, Kind, Node};

use crate::{Host, Plugin};

pub struct Indicator {
    mode: String,
    result: String,
    rows: u32,
}

fn down(depth: u64) -> u64 {
    let frame = black_box([depth; 64]);
    down(depth + 1) + frame[7]
}

impl Plugin for Indicator {
    fn start(settings: &str, _: &mut dyn Host) -> Self {
        let mode = settings.split('"').nth(3).unwrap_or_default().to_owned();
        if mode == "start" {
            loop {
                black_box(0);
            }
        }
        Indicator { mode, result: "idle".into(), rows: 0 }
    }

    fn handle(&mut self, event: Event, host: &mut dyn Host) {
        if let Event::Reply { body, .. } = event {
            self.result = body;
            return;
        }
        match self.mode.as_str() {
            "loop" => loop {
                black_box(0);
            },
            "memory" => {
                let mut hoard = Vec::new();
                loop {
                    hoard.push(black_box(vec![1u8; 64 << 20]));
                }
            }
            "gigabyte" => self.result = black_box(vec![1u8; 1 << 30]).len().to_string(),
            "panic" => panic!("plugin bug"),
            "recursion" => self.result = down(0).to_string(),
            "tree" => self.rows = 5_000,
            "calls" => {
                for _ in 0..1_000 {
                    host.call(HostCall::Every { ms: 1 });
                }
            }
            "denied" => {
                host.call(HostCall::Dbus {
                    name: "org.freedesktop.secrets".into(),
                    path: "/org/freedesktop/secrets".into(),
                    member: "OpenSession".into(),
                });
            }
            _ => {}
        }
    }

    fn view(&self) -> Node {
        Node::new(Kind::Root)
            .child(Node::new(Kind::Button).action("attack").child(Node::new(Kind::Label).text(&self.result)))
            .child(Node::new(Kind::Column).children((0..self.rows).map(|_| Node::new(Kind::Label).text("x"))))
    }
}
