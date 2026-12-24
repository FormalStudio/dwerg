use proto::{Event, HostCall, Kind, Node};

use crate::{Host, Plugin};

pub struct Indicator {
    seconds: u32,
    running: bool,
    open: bool,
    players: Vec<String>,
    problem: Option<String>,
}

impl Plugin for Indicator {
    fn start(_: &str, host: &mut dyn Host) -> Self {
        host.call(HostCall::Every { ms: 1000 });
        host.call(HostCall::Dbus {
            name: "org.freedesktop.DBus".into(),
            path: "/org/freedesktop/DBus".into(),
            member: "ListNames".into(),
        });
        Indicator { seconds: 0, running: true, open: false, players: Vec::new(), problem: None }
    }

    fn handle(&mut self, event: Event, _: &mut dyn Host) {
        match event {
            Event::Timer { .. } if self.running => self.seconds += 1,
            Event::Timer { .. } => {}
            Event::Action { id } if id == "open" => self.open = !self.open,
            Event::Action { .. } => self.running = !self.running,
            Event::Reply { ok: true, body, .. } => match serde_json::from_str(&body) {
                Ok(players) => self.players = players,
                Err(error) => self.problem = Some(error.to_string()),
            },
            Event::Reply { body, .. } => self.problem = Some(body),
        }
    }

    fn view(&self) -> Node {
        let panel = Node::new(Kind::Button).action("open").child(
            Node::new(Kind::Row)
                .child(Node::new(Kind::Icon).text("timer-symbolic"))
                .child(Node::new(Kind::Label).text(format!("{} s", self.seconds))),
        );
        let root = Node::new(Kind::Root).child(panel);
        if !self.open {
            return root;
        }
        let details = match &self.problem {
            Some(problem) => Node::new(Kind::Label).text(problem),
            None => Node::new(Kind::List)
                .children(self.players.iter().map(|player| Node::new(Kind::Label).key(player).text(player))),
        };
        root.child(
            Node::new(Kind::Column)
                .child(Node::new(Kind::Toggle).text("Count").on(self.running).action("count"))
                .child(details),
        )
    }
}
