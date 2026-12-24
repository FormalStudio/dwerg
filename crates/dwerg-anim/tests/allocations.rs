//! Every window is sampled for every frame, 240 times a second, so asking takes no memory.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    hint::black_box,
    time::Duration,
};

use dwerg_anim::{Carry, Curve, Hand, Motion, Over, Pace, Place, Spring, Style, Time, Tracker, TrackerConfig, Way};

struct Counting;

thread_local! {
    static COUNT: Cell<usize> = const { Cell::new(0) };
}

// SAFETY: hands everything on to the system's allocator.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        COUNT.set(COUNT.get() + 1);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        unsafe { System.dealloc(at, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn allocations(work: impl FnOnce()) -> usize {
    let before = COUNT.get();
    work();
    COUNT.get() - before
}

fn at(ms: u64) -> Time {
    Time::from_start(Duration::from_millis(ms))
}

#[test]
fn a_second_of_forty_windows_at_240_hz_allocates_nothing() {
    assert_eq!(allocations(|| drop(black_box(Box::new(1)))), 1, "the counter counts");

    let style = Style::new(250, Curve::EaseOutExpo);
    let mut windows = [[Motion::at(0.); 4]; 40];
    let hand = Hand::at(at(0), 10., 10.);
    let mut carry = Carry::lift(at(0), hand, (10., 10.), &[(0., 0.), (200., 0.), (0., 200.)], Pace::default());
    let mut place = Place::at(0., 0.);
    let config = TrackerConfig { stops: (0..=8).map(f64::from).collect(), distance: 400., fling: 600., long: false };
    let mut tracker = Tracker::new(config, at(0), 0.);

    let count = allocations(|| {
        for frame in 0..240 {
            let now = Time::from_start(Duration::from_secs(1) * frame / 240);
            let turn = f64::from(frame / 30);
            for motion in windows.iter_mut().flatten() {
                motion.to(now, turn, style);
                black_box((motion.sample(now), motion.is_settled(now)));
            }
            place.pull(now, (turn, turn), Spring::MOVE);
            black_box(place.sample(now));
            black_box(tracker.update(now, 3.));
            carry.moved(now, f64::from(frame), 0.);
            carry.over(now, if frame % 40 < 20 { Over::Thing } else { Over::Refused });
            if frame == 200 {
                carry.release(now, Way::SetDown, &[(0., 0.)]);
            }
            black_box([0, 1, 2].map(|i| carry.sheet(i, now)));
        }
    });
    assert_eq!(count, 0);
}
