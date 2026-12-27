//! Run each experiment via two pipes to the broker and two more to QuickJS.
//! No display, compositor, personal settings or application is needed.
mod model;
mod wire;

use serde_json::{Value, json};
use std::time::{Duration, Instant};
use wire::{Peer, Question, Reply, check, cpu, validate};

const FRAME: u64 = 16_666_667;

fn ask(peer: &mut Peer, q: &Question, clock: Instant, kind: &str) -> (Reply, u64, u64) {
    let start = Instant::now();
    let phase = clock.elapsed().as_nanos() as u64 % FRAME;
    let before = cpu();
    peer.send(&serde_json::to_string(q).unwrap());
    let line = peer.line();
    let (broker, rest) = line.split_once(' ').unwrap();
    let (plugin, text) = rest.split_once(' ').unwrap();
    let (r, tree) = validate(q, text);
    let places = model::resolve(&q.ids, &tree);
    assert_eq!(places.len(), q.ids.len());
    let core = cpu() - before;
    let duration = start.elapsed().as_nanos() as u64;
    let first = FRAME - phase;
    if !kind.is_empty() {
        println!(
            "{}",
            json!({"kind":kind,"method":q.method,"n":q.ids.len(),"delay":q.delay,"serial":q.serial,
            "rtt":duration,"first":first,"miss":duration>first,"plugin":plugin.parse::<u64>().unwrap(),
            "broker":broker.parse::<u64>().unwrap(),"core":core,"bytes":text.len()})
        );
    }
    (r, duration, first)
}

fn question(method: u8, n: u32, delay: u64) -> Question {
    Question { serial: 1, method, ids: (1..=n).collect(), delay, last: Value::Null }
}

fn workload(peer: &mut Peer, method: u8, delay: u64, clock: Instant) {
    let mut q = question(method, 0, delay);
    let mut init = question(method, 0, 0);
    init.serial = 41;
    let mut prior = ask(peer, &init, clock, "").0;
    for i in 1..=40 {
        q.serial = i;
        q.last = prior.tree.clone();
        let old = q.ids.clone();
        if i <= 20 {
            q.ids.push(i)
        } else {
            q.ids.remove(0);
        }
        let start = model::predict(&old, &prior, &q);
        let (r, elapsed, first) = ask(peer, &q, clock, "trace");
        model::observe(&q, &old, &prior, &start, &r, elapsed, first);
        prior = r;
    }
}

fn benchmark(busy: bool) {
    let mut peer = Peer::new(if busy { "busy" } else { "broker" });
    peer.line().parse::<i32>().unwrap();
    let clock = Instant::now();
    for method in 0..3 {
        for n in [20, 64] {
            let mut q = question(method, n, 0);
            let mut sample = ask(&mut peer, &q, clock, "").0;
            q.last = sample.tree.clone();
            for i in 1..=200 {
                q.serial = i;
                // Vary the send phase rather than running a perfectly aligned train.
                std::thread::sleep(Duration::from_micros((i as u64 * 373) % 1200));
                sample = ask(&mut peer, &q, clock, "sample").0;
            }
            if n == 64 {
                let mut tree = sample.tree;
                let mut last = &mut tree;
                while last.is_array() {
                    last = &mut last[3];
                }
                *last = json!(1);
                let before = cpu();
                for _ in 0..1000 {
                    assert!(check(std::hint::black_box(&tree), &q.ids, None).is_none());
                }
                println!("{}", json!({"kind":"hostile","ns":(cpu()-before)/1000}));
            }
        }
        for delay in [0, 20, 200] {
            workload(&mut peer, method, delay, clock);
        }
    }
    peer.close();
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("verify") => model::handoff(),
        Some("plugin") => wire::plugin(),
        Some("broker") => wire::broker(false),
        Some("busy") => wire::broker(true),
        Some("rest") => benchmark(false),
        Some("loaded") => benchmark(true),
        _ => panic!("use rest or loaded"),
    }
}
