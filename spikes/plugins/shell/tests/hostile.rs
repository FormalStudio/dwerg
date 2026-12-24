//! What a bad plugin can do to the shell and to the plugins beside it.

use std::process::Command;
use std::time::{Duration, Instant};

use proto::Kind;
use shell::{CANDIDATES, Candidate, Shell, cpu_time, memory, out};

const QUICKJS: Candidate = Candidate { name: "", runner: "runner-quickjs", plugin: "hostile.js", target: None };
const WASM: Candidate = Candidate { name: "", runner: "runner-wasmtime", plugin: "hostile.cwasm", target: None };
const PULLEY: Candidate =
    Candidate { name: "", runner: "runner-wasmtime", plugin: "hostile.pulley", target: Some("pulley64") };
const WASMI: Candidate = Candidate { name: "", runner: "runner-wasmi", plugin: "hostile.core", target: None };
const PROCESS: Candidate = Candidate { name: "", runner: "hostile", plugin: "", target: None };

struct Outcome {
    stopped: Option<String>,
    says: String,
    /// The most processor time one shell frame took, the first excepted.
    worst_frame: Duration,
    neighbour_alive: bool,
}

/// Runs the hostile plugin beside the indicator in the same runner, at 120 frames a second.
fn attack(candidate: &Candidate, mode: &str) -> Outcome {
    let mut shell = Shell::default();
    let runner = shell.runner(candidate);
    let mut neighbour = None;
    if !candidate.plugin.is_empty() {
        neighbour = Some(shell.load(runner, &candidate.plugin.replace("hostile", "indicator"), ""));
    }
    let hostile = shell.load(runner, candidate.plugin, &format!(r#"{{"mode":"{mode}"}}"#));
    if mode != "start" {
        shell.settle();
        assert_eq!(shell.plugins[hostile].stopped, None);
        shell.click(hostile, Kind::Button);
    }
    let begin = Instant::now();
    let mut worst_frame = Duration::ZERO;
    let mut frames = 0;
    while shell.plugins[hostile].stopped.is_none()
        && !(mode == "denied" && frames > 60)
        && begin.elapsed() < Duration::from_secs(20)
    {
        let cpu = cpu_time();
        shell.frame();
        worst_frame = worst_frame.max(cpu_time() - cpu);
        std::thread::sleep(Duration::from_micros(8333));
        frames += 1;
    }
    let neighbour_alive = neighbour.is_some_and(|neighbour| {
        shell.settle();
        let before = shell.text(neighbour).to_owned();
        shell.tick(neighbour);
        shell.settle();
        shell.plugins[neighbour].stopped.is_none() && shell.text(neighbour) != before
    });
    Outcome {
        stopped: shell.plugins[hostile].stopped.clone(),
        says: shell.text(hostile).to_owned(),
        worst_frame,
        neighbour_alive,
    }
}

/// The plugin is stopped for `reason`, its neighbour carries on, and no frame was late.
fn stopped_alone(candidate: &Candidate, mode: &str, reason: &str) {
    let outcome = attack(candidate, mode);
    let stopped = outcome.stopped.unwrap_or_else(|| panic!("{mode} still runs and says {}", outcome.says));
    assert!(stopped.contains(reason), "{mode}: {stopped}");
    assert!(outcome.neighbour_alive, "{mode} took its neighbour with it: {stopped}");
    assert!(outcome.worst_frame < Duration::from_millis(4), "{mode} cost a frame {:?}", outcome.worst_frame);
}

/// The engine cannot interrupt this one, so the shell kills the process and everything in it.
fn stopped_with_its_process(candidate: &Candidate, mode: &str, reason: &str) {
    let outcome = attack(candidate, mode);
    let stopped = outcome.stopped.unwrap_or_else(|| panic!("{mode} still runs and says {}", outcome.says));
    assert!(stopped.contains(reason), "{mode}: {stopped}");
    assert!(outcome.worst_frame < Duration::from_millis(4), "{mode} cost a frame {:?}", outcome.worst_frame);
}

macro_rules! cases {
    ($module:ident, $candidate:expr, $($name:ident: $check:ident($mode:literal, $reason:literal);)*) => {
        mod $module {
            use super::*;
            $(#[test] fn $name() { $check(&$candidate, $mode, $reason); })*
            #[test]
            fn a_name_outside_the_manifest_is_refused() {
                let outcome = attack(&$candidate, "denied");
                assert_eq!(outcome.stopped, None);
                assert_eq!(outcome.says, "org.freedesktop.secrets is not in the manifest");
            }
        }
    };
}

cases! { quickjs, QUICKJS,
    endless_loop: stopped_alone("loop", "processor time");
    endless_loop_at_start: stopped_alone("start", "processor time");
    endless_promises: stopped_alone("microtasks", "processor time");
    catastrophic_regex: stopped_alone("regex", "processor time");
    hoards_memory: stopped_alone("memory", "memory");
    one_gigabyte: stopped_alone("gigabyte", "memory");
    exception: stopped_alone("panic", "plugin bug");
    deep_recursion: stopped_alone("recursion", "stack");
    huge_tree: stopped_alone("tree", "elements");
    request_flood: stopped_alone("calls", "requests");
    loop_inside_the_engine: stopped_with_its_process("native", "stopped responding");
}

cases! { wasmtime, WASM,
    endless_loop: stopped_alone("loop", "processor time");
    endless_loop_at_start: stopped_alone("start", "processor time");
    hoards_memory: stopped_alone("memory", "memory");
    one_gigabyte: stopped_alone("gigabyte", "memory");
    panic: stopped_alone("panic", "plugin bug");
    deep_recursion: stopped_alone("recursion", "wasm trap");
    huge_tree: stopped_alone("tree", "elements");
    request_flood: stopped_alone("calls", "requests");
}

cases! { pulley, PULLEY,
    endless_loop: stopped_alone("loop", "processor time");
    endless_loop_at_start: stopped_alone("start", "processor time");
    hoards_memory: stopped_alone("memory", "memory");
    one_gigabyte: stopped_alone("gigabyte", "memory");
    panic: stopped_alone("panic", "plugin bug");
    deep_recursion: stopped_alone("recursion", "wasm trap");
    huge_tree: stopped_alone("tree", "elements");
    request_flood: stopped_alone("calls", "requests");
}

cases! { wasmi, WASMI,
    endless_loop: stopped_alone("loop", "fuel");
    endless_loop_at_start: stopped_alone("start", "fuel");
    hoards_memory: stopped_alone("memory", "");
    one_gigabyte: stopped_alone("gigabyte", "");
    panic: stopped_alone("panic", "plugin bug");
    deep_recursion: stopped_alone("recursion", "");
    huge_tree: stopped_alone("tree", "");
    request_flood: stopped_alone("calls", "");
}

cases! { process, PROCESS,
    endless_loop: stopped_with_its_process("loop", "stopped responding");
    endless_loop_at_start: stopped_with_its_process("start", "stopped responding");
    hoards_memory: stopped_with_its_process("memory", "process ended");
    one_gigabyte: stopped_with_its_process("gigabyte", "process ended");
    panic: stopped_with_its_process("panic", "process ended");
    deep_recursion: stopped_with_its_process("recursion", "process ended");
    huge_tree: stopped_with_its_process("tree", "too large");
    request_flood: stopped_with_its_process("calls", "too many requests");
}

fn probe(runner: &str) -> String {
    let output = Command::new(out().join("bin").join(runner)).arg("--probe").arg(out().join("plugins")).output();
    String::from_utf8(output.expect("runner starts").stdout).expect("text")
}

#[test]
fn a_taken_over_interpreter_reaches_nothing() {
    for runner in ["runner-quickjs", "runner-wasmi"] {
        let answers = probe(runner);
        assert_eq!(answers.matches("false").count(), 6, "{runner}\n{answers}");
    }
}

#[test]
fn a_taken_over_wasmtime_can_still_map_code() {
    let answers = probe("runner-wasmtime");
    assert_eq!(answers.matches("false").count(), 5, "{answers}");
    assert!(answers.contains("map writable code: true"), "{answers}");
}

#[test]
fn an_idle_plugin_never_wakes() {
    for candidate in &CANDIDATES {
        let mut shell = Shell::default();
        let runner = shell.runner(candidate);
        let plugin = shell.load(runner, candidate.plugin, "");
        shell.settle();
        assert_eq!(shell.plugins[plugin].stopped, None, "{}", candidate.name);
        // Wasmtime's ticker sees one more tick before it parks.
        std::thread::sleep(Duration::from_millis(300));
        let before = memory::cpu_time(shell.runners[runner].pid());
        std::thread::sleep(Duration::from_millis(700));
        assert_eq!(memory::cpu_time(shell.runners[runner].pid()), before, "{}", candidate.name);
    }
}
