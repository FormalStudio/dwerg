//! Geometry and springs are Dwerg's. The frame clock and app configure log are simulated.
use crate::{
    FRAME,
    wire::{Question, Reply, check},
};
use dwerg_anim::{Motion, Spring, Time};
use dwerg_layout::{Arrangement, Dwindle, Event, Field, Layout, Occupant, Rect, Tiling, WindowId, WorkspaceId};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

type Places = BTreeMap<u32, [f64; 4]>;

fn field<T>(ids: &[u32], beside: Option<u32>, f: impl FnOnce(&Field) -> T) -> T {
    let order: Vec<_> = ids.iter().map(|&id| WindowId::new(id).unwrap()).collect();
    let windows = order
        .iter()
        .map(|&id| {
            let mut occupant = Occupant::default();
            occupant.opened = id.raw();
            (id, occupant)
        })
        .collect();
    f(&Field {
        workspace: WorkspaceId::new(1).unwrap(),
        question: Some(1),
        area: Rect::new(0., 0., 3840., 2160.),
        tiling: &Tiling::default(),
        order: &order,
        beside: beside.and_then(WindowId::new),
        windows,
    })
}

pub fn resolve(ids: &[u32], tree: &Arrangement) -> Places {
    field(ids, None, |field| {
        field.resolve(tree).places.into_iter().map(|(id, (r, _))| (id.raw(), [r.x, r.y, r.width, r.height])).collect()
    })
}

pub fn predict(old: &[u32], prior: &Reply, q: &Question) -> Arrangement {
    let open = q.ids.len() > old.len();
    let new = *q.ids.last().unwrap_or(&0);
    if open && q.method >= 1 {
        let mut expected = old.to_vec();
        expected.push(0);
        return check(&prior.next, &expected, Some(new)).unwrap();
    }
    if !open && q.method == 2 {
        return check(&prior.close[0], &q.ids, None).unwrap();
    }
    let event =
        if open { Event::Opened(WindowId::new(new).unwrap()) } else { Event::Closed(WindowId::new(old[0]).unwrap()) };
    let last = check(&prior.tree, old, None).unwrap();
    field(&q.ids, old.last().copied(), |f| Dwindle.next(last, &event, f))
}

pub fn observe(q: &Question, old: &[u32], prior: &Reply, start: &Arrangement, r: &Reply, elapsed: u64, first: u64) {
    let from = resolve(old, &check(&prior.tree, old, None).unwrap());
    let initial = resolve(&q.ids, start);
    let correct = resolve(&q.ids, &check(&r.tree, &q.ids, None).unwrap());
    assert_eq!(initial.len(), q.ids.len());
    let mut sizes = BTreeMap::new();
    let mut moves = BTreeMap::new();
    let mut frames = BTreeSet::new();
    let mut corrected = false;
    for (&id, &a) in &initial {
        let b = correct[&id];
        let before = from.get(&id);
        let origin = before.copied().unwrap_or(a);
        let mut sent = Vec::new();
        if before.is_none() || origin[2..] != a[2..] {
            sent.push([a[2], a[3]]);
        }
        if a[2..] != b[2..] {
            sent.push([b[2], b[3]]);
        }
        sizes.insert(id, sent);
        let mut motion = origin.map(Motion::at);
        for (m, t) in motion.iter_mut().zip(a) {
            m.pull(Time::ZERO, t, Spring::MOVE);
        }
        let mut last = origin.map(f64::round);
        let mut changes = [false; 2];
        let mut replied = false;
        for i in 0.. {
            let tick = first + i * FRAME;
            if !replied && tick >= elapsed {
                for (m, t) in motion.iter_mut().zip(b) {
                    m.pull(Time::from_start(Duration::from_nanos(elapsed)), t, Spring::MOVE);
                }
                replied = true;
            }
            let now = Time::from_start(Duration::from_nanos(tick));
            let sample = std::array::from_fn(|k| motion[k].sample(now).value.round());
            if sample != last {
                frames.insert(i);
                if !replied || a == b {
                    changes[0] = true;
                } else {
                    changes[1] = true;
                }
            }
            last = sample;
            if replied && motion.iter().all(|m| m.is_settled(now)) {
                break;
            }
            assert!(i < 1000);
        }
        corrected |= changes == [true, true];
        moves.insert(id, changes);
    }
    println!(
        "{}",
        json!({"kind":"model","method":q.method,"delay":q.delay,"serial":q.serial,
        "sizes":sizes,"moves":moves,"frames":frames.len(),"second":corrected})
    );
}

// Simulate losing a layout provider. Keep the current arrangement instead of
// replaying the opening sequence. Test with an actual, interrupted IPC response.
pub fn handoff() {
    use crate::{ask, question, wire::Peer};
    use dwerg_anim::{Hand, Tracker, TrackerConfig};
    use std::time::Instant;
    for case in ["answer", "drag", "swipe", "three deadlines"] {
        let mut peer = Peer::new("broker");
        let pid = peer.line().parse::<i32>().unwrap();
        let mut q = question(1, 20, 0);
        let r = ask(&mut peer, &q, Instant::now(), "").0;
        let tree = check(&r.tree, &q.ids, None).unwrap();
        q.last = r.tree;
        q.serial = 0;
        peer.send(&serde_json::to_string(&q).unwrap());
        assert_eq!(peer.line(), "started");
        let mut hand = Hand::at(Time::ZERO, 0., 0.);
        let mut tracker = Tracker::new(
            TrackerConfig { stops: vec![0., 1.], distance: 400., fling: 300., long: false },
            Time::ZERO,
            0.,
        );
        let at = Time::from_start(Duration::from_millis(32));
        if case == "drag" {
            hand.moved(at, 138., 89.);
        }
        if case == "swipe" {
            tracker.update(at, 150.);
        }
        let visible = |a: &Arrangement| {
            let mut view = resolve(&q.ids, a);
            for (id, rect) in &mut view {
                rect[0] -= 3840. * tracker.value();
                if *id == 1 {
                    rect[0] += hand.position().0;
                    rect[1] += hand.position().1;
                }
            }
            view
        };
        let before = visible(&tree);
        let since = Instant::now();
        if case == "three deadlines" {
            for serial in 1..=3 {
                std::thread::sleep(Duration::from_millis(100));
                if serial < 3 {
                    q.serial = serial;
                    peer.send(&serde_json::to_string(&q).unwrap());
                }
            }
        }
        // SAFETY: this PID came from our own fixture reached through the child pipe.
        // The worker is blocked in its instrumented response, still owned by the broker.
        assert!(pid > 1);
        assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
        assert_eq!(peer.line(), "gone");
        let first = WindowId::new(1).unwrap();
        let adopted = field(&q.ids, Some(1), |f| Dwindle.next(tree, &Event::Limits(first), f));
        let after = visible(&adopted);
        assert_eq!(before, after);
        let next = field(&q.ids[1..], Some(20), |f| Dwindle.next(adopted, &Event::Closed(first), f));
        assert_eq!(resolve(&q.ids[1..], &next).len(), 19);
        println!("{case}: {} windows, 0 px, {} us", before.len(), since.elapsed().as_micros());
        peer.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_bad_predictions_and_checks_the_real_id_after_substitution() {
        for value in [
            json!([0, 0.5, 1, 1]),
            json!([0, 0.5, 1, 3]),
            json!([0, 0.04, 1, 2]),
            json!([0, 0.96, 1, 2]),
            json!([2, 0.5, 1, 2]),
        ] {
            assert!(check(&value, &[1, 2], None).is_none());
        }
        let tree = check(&json!([1, 0.5, 1, 0]), &[1, 0], Some(42)).unwrap();
        assert_eq!(resolve(&[1, 42], &tree).len(), 2);
    }
    #[test]
    fn rejects_a_too_deep_tree_and_too_many_windows() {
        let tree = (2..=33).fold(json!(1), |t, id| json!([1, 0.5, t, id]));
        assert!(check(&tree, &(1..=33).collect::<Vec<_>>(), None).is_none());
        fn balanced(ids: &[u32]) -> serde_json::Value {
            if ids.len() == 1 {
                return json!(ids[0]);
            }
            let (left, right) = ids.split_at(ids.len() / 2);
            json!([0, 0.5, balanced(left), balanced(right)])
        }
        let ids = (1..=65).collect::<Vec<_>>();
        assert!(check(&balanced(&ids[..64]), &ids[..64], None).is_some());
        assert!(check(&balanced(&ids), &ids, None).is_none());
    }
}
