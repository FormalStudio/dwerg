//! The main thread before all others, and not when it does not come to rest.

use std::{
    process::{Child, Command},
    time::Duration,
};

use dwerg_test::budget;

use crate::{
    seat::{Flips, Painter, Seat, run, until},
    vkms::Card,
};

/// Three ordinary programs for each processor that never rest.
struct Load(Child);

impl Load {
    fn start() -> Self {
        let spin = "for n in $(seq $(($(nproc) * 3))); do while :; do :; done & done; wait";
        Self(Command::new("setsid").args(["sh", "-c", spin]).spawn().unwrap())
    }
}

impl Drop for Load {
    fn drop(&mut self) {
        run("kill", &["--", &format!("-{}", self.0.id())]);
        let _ = self.0.wait();
    }
}

fn policy() -> String {
    run("chrt", &["-p", &Seat::pid().unwrap().to_string()])
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_busy_machine_makes_no_frame_late() {
    let card = Card::new(1, &[]);
    // There is no GPU in the machine, and Mesa's threads in place of one are ordinary ones.
    let seat = Seat::start_with(&card, "", &["LP_NUM_THREADS=0"], &[]);
    seat.lit(1);
    until("it is before others", || policy().contains("SCHED_RR").then_some(()));
    let painter = Painter::start(&seat, 0);
    let _load = Load::start();
    std::thread::sleep(Duration::from_secs(1));
    let missed = Flips::missed(1, || std::thread::sleep(Duration::from_secs(2)));
    painter.end();
    budget!("display", "missed-on-a-busy-machine", missed);
}

/// It gets its priority back each time, and later than the time before.
fn does_not_rest(how: &str) {
    let card = Card::new(1, &[]);
    let seat = Seat::start_with(&card, "", &[&format!("DWERG_TTY_TEST={how}")], &[]);
    seat.lit(1);
    let pid = Seat::pid();
    until("it is before others", || policy().contains("SCHED_RR").then_some(()));
    for pause in [10, 20] {
        until("it is an ordinary thread", || policy().contains("SCHED_OTHER").then_some(()));
        std::thread::sleep(Duration::from_secs(pause - 2));
        assert!(policy().contains("SCHED_OTHER"), "{}", policy());
        until("it is before others again", || policy().contains("SCHED_RR").then_some(()));
    }
    until("it is an ordinary thread", || policy().contains("SCHED_OTHER").then_some(()));
    assert_eq!(Seat::pid(), pid, "the kernel has ended it");
    assert_eq!(seat.displays()["realtime"], false);
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_main_thread_that_stays_in_the_kernel_is_an_ordinary_one_for_a_while() {
    does_not_rest("kernel");
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_main_thread_that_does_not_rest_is_an_ordinary_one_for_a_while() {
    does_not_rest("loop");
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_main_thread_that_waits_for_a_busy_one_does_not_lend_it_its_priority_for_long() {
    does_not_rest("lock");
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn what_it_used_before_does_not_end_it_when_it_gets_its_priority_back() {
    let card = Card::new(1, &[]);
    let seat = Seat::start_with(&card, "", &["DWERG_TTY_TEST=again"], &[]);
    seat.lit(1);
    let pid = Seat::pid();
    until("it is before others", || policy().contains("SCHED_RR").then_some(()));
    // On one processor a thread that was woken can still wait for it when it gets its priority.
    run("taskset", &["-a", "-p", "1", &pid.unwrap().to_string()]);
    // Two times to get it back, after 10 and 20 s.
    std::thread::sleep(Duration::from_secs(40));
    assert_eq!(Seat::pid(), pid, "the kernel has ended it");
}
