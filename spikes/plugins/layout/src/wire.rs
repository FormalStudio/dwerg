//! A fresh process on both sides of the broker. The plugin runs only the bundled fixture.
use std::{
    io::{BufRead, BufReader, Write, stdin, stdout},
    process::{Child, ChildStdout, Command, Stdio},
    time::{Duration, Instant},
};

use dwerg_layout::{Arrangement, Axis, Node, WindowId};
use rquickjs::{Context, Function, Runtime};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub fn cpu() -> u64 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: the OS writes to a caller-owned timespec.
    assert_eq!(unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut time) }, 0);
    time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64
}

#[derive(Serialize, Deserialize)]
pub struct Question {
    pub serial: u32,
    pub method: u8,
    pub ids: Vec<u32>,
    pub delay: u64,
    pub last: Value,
}

#[derive(Deserialize)]
pub struct Reply {
    pub serial: u32,
    pub tree: Value,
    pub next: Value,
    pub close: Vec<Value>,
}

// The fixture tiles every window. Validation is deliberately stricter than for
// plugins which support floating windows. Reject a duplicate even at the last leaf.
pub fn check(tree: &Value, ids: &[u32], next: Option<u32>) -> Option<Arrangement> {
    fn visit(v: &Value, left: &mut Vec<u32>, next: Option<u32>, depth: usize) -> Option<Node> {
        if depth > 32 {
            return None;
        }
        if let Some(raw) = v.as_u64() {
            let id = u32::try_from(raw).ok()?;
            left.swap_remove(left.iter().position(|&n| n == id)?);
            return WindowId::new(if id == 0 { next? } else { id }).map(Node::Window);
        }
        let [axis, share, first, second] = v.as_array()?.as_slice() else { return None };
        let axis = match axis.as_u64()? {
            0 => Axis::Horizontal,
            1 => Axis::Vertical,
            _ => return None,
        };
        let share = share.as_f64()?;
        if !(0.05..=0.95).contains(&share) {
            return None;
        }
        Some(Node::split(axis, share, visit(first, left, next, depth + 1)?, visit(second, left, next, depth + 1)?))
    }
    if ids.is_empty() {
        return tree.is_null().then_some(Arrangement::Fill(Node::Hole));
    }
    if ids.len() > 64 {
        return None;
    }
    let mut left = ids.to_vec();
    let node = visit(tree, &mut left, next, 1)?;
    left.is_empty().then_some(Arrangement::Fill(node))
}

pub fn validate(q: &Question, line: &str) -> (Reply, Arrangement) {
    let r: Reply = serde_json::from_str(line).unwrap();
    assert_eq!(r.serial, q.serial);
    let tree = check(&r.tree, &q.ids, None).unwrap();
    if q.method >= 1 && q.ids.len() < 64 {
        let mut ids = q.ids.clone();
        ids.push(0);
        check(&r.next, &ids, Some(u32::MAX)).unwrap();
    } else {
        assert!(r.next.is_null());
    }
    assert_eq!(r.close.len(), if q.method == 2 { q.ids.len() } else { 0 });
    for (i, tree) in r.close.iter().enumerate() {
        let mut ids = q.ids.clone();
        ids.remove(i);
        check(tree, &ids, None).unwrap();
    }
    (r, tree)
}

pub struct Peer {
    child: Child,
    out: BufReader<ChildStdout>,
}

impl Peer {
    pub fn new(mode: &str) -> Self {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .arg(mode)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        Self { child, out }
    }
    pub fn send(&mut self, line: &str) {
        writeln!(self.child.stdin.as_mut().unwrap(), "{line}").unwrap();
    }
    pub fn line(&mut self) -> String {
        let mut result = String::new();
        self.out.read_line(&mut result).unwrap();
        // EOF in the middle of an answer invalidates the entire record.
        result.strip_suffix('\n').unwrap_or_default().to_owned()
    }
    pub fn close(mut self) {
        drop(self.child.stdin.take());
        assert!(self.child.wait().unwrap().success());
    }
}

pub fn plugin() {
    let runtime = Runtime::new().unwrap();
    let context = Context::full(&runtime).unwrap();
    context.with(|ctx| {
        ctx.eval::<(), _>(include_str!("plugin.js")).unwrap();
        let answer: Function = ctx.globals().get("answer").unwrap();
        println!("{}", std::process::id());
        for line in stdin().lock().lines() {
            let line = line.unwrap();
            let start = cpu();
            let q: Question = serde_json::from_str(&line).unwrap();
            if q.serial == 0 {
                // In the handoff fixture, stop partway through a real response.
                let result: String = answer.call((line.as_str(),)).unwrap();
                print!("started\n0 {}", &result[..result.len() / 2]);
                stdout().flush().unwrap();
                std::thread::sleep(Duration::from_secs(5));
                panic!("worker was never stopped");
            }
            if q.delay > 0 {
                std::thread::sleep(Duration::from_millis(q.delay));
            }
            let result: String = answer.call((line,)).unwrap();
            println!("{} {result}", cpu() - start);
        }
    });
}

pub fn broker(busy: bool) {
    let mut plugin = Peer::new("plugin");
    println!("{}", plugin.line());
    let clock = Instant::now();
    for line in stdin().lock().lines() {
        let line = line.unwrap();
        let start = cpu();
        let q: Question = serde_json::from_str(&line).unwrap();
        plugin.send(&line);
        let mut result = plugin.line();
        if result == "started" {
            println!("started");
            stdout().flush().unwrap();
            result = plugin.line();
        }
        if result.is_empty() {
            assert!(!plugin.child.wait().unwrap().success());
            println!("gone");
            return;
        }
        let (_, text) = result.split_once(' ').unwrap();
        validate(&q, text);
        let work = cpu() - start;
        if busy {
            // A non-preemptible draw slot in a 60 Hz shell. Only business
            // outside the slot is charged as broker work.
            while clock.elapsed().as_nanos() % 16_666_667 < 4_000_000 {
                std::hint::spin_loop();
            }
        }
        println!("{work} {result}");
    }
    plugin.close();
}
