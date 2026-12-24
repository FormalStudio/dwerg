//! Prints the tables of docs/research/plugins.md.

use std::time::{Duration, Instant};

use proto::Kind;
use shell::memory::{Memory, cpu_time, memory};
use shell::{CANDIDATES, Candidate, Shell, out};

const STARTS: usize = 20;
const EVENTS: usize = 2_000;
const MANY: usize = 10;

/// The tenth percentile. The measuring host is shared, and the slow half measures its other users.
fn typical(mut values: Vec<Duration>) -> Duration {
    values.sort();
    values[values.len() / 10]
}

fn millis(time: Duration) -> String {
    format!("{:.1} ms", time.as_secs_f64() * 1e3)
}

fn micros(time: Duration) -> String {
    format!("{:.0} µs", time.as_secs_f64() * 1e6)
}

fn megabytes(bytes: u64) -> String {
    format!("{:.2} MB", bytes as f64 / 1e6)
}

fn size(path: &str) -> u64 {
    std::fs::metadata(out().join(path)).map(|file| file.len()).unwrap_or_default()
}

fn total(shell: &Shell) -> Memory {
    let mut sum = Memory::default();
    for runner in &shell.runners {
        sum += memory(runner.pid());
    }
    sum
}

/// Plugins warmed up the way a session would: a minute of updates and the popup opened once.
fn loaded(candidate: &Candidate, plugins: usize, own_process: bool) -> Shell {
    let mut shell = Shell::default();
    for _ in 0..plugins {
        if own_process || shell.runners.is_empty() {
            shell.runner(candidate);
        }
        shell.load(shell.runners.len() - 1, candidate.plugin, "");
        // One at a time: the watchdog counts a runner's processor time, and compiling takes most of it.
        shell.settle();
    }
    for plugin in 0..plugins {
        if let Some(reason) = &shell.plugins[plugin].stopped {
            panic!("{}: {reason}", candidate.name);
        }
        shell.click(plugin, Kind::Button);
        shell.click(plugin, Kind::Button);
    }
    for _ in 0..60 {
        (0..plugins).for_each(|plugin| shell.tick(plugin));
        shell.settle();
    }
    shell
}

fn start_times(candidate: &Candidate) -> (Duration, Duration, Duration) {
    let (mut cold, mut cpu, mut next) = (Vec::new(), Vec::new(), Vec::new());
    for _ in 0..STARTS {
        let mut shell = Shell::default();
        let begin = Instant::now();
        let runner = shell.runner(candidate);
        shell.load(runner, candidate.plugin, "");
        shell.settle();
        cold.push(begin.elapsed());
        cpu.push(cpu_time(shell.runners[runner].pid()));
        if !candidate.plugin.is_empty() {
            let begin = Instant::now();
            shell.load(runner, candidate.plugin, "");
            shell.settle();
            next.push(begin.elapsed());
        }
    }
    (typical(cold), typical(cpu), if next.is_empty() { Duration::ZERO } else { typical(next) })
}

struct Cost {
    runner: Duration,
    shell: Duration,
    round_trip: Duration,
}

fn cost(shell: &mut Shell, event: impl Fn(&mut Shell)) -> Cost {
    let pid = shell.runners[0].pid();
    let (runner, ours) = (cpu_time(pid), shell::cpu_time());
    let mut trips = Vec::with_capacity(EVENTS);
    for _ in 0..EVENTS {
        let begin = Instant::now();
        event(shell);
        shell.settle();
        trips.push(begin.elapsed());
    }
    Cost {
        runner: (cpu_time(pid) - runner) / EVENTS as u32,
        shell: (shell::cpu_time() - ours) / EVENTS as u32,
        round_trip: typical(trips),
    }
}

fn main() {
    let baseline = size("bin/runner-none");
    println!(
        "| Candidate | Engine adds | Plugin file | First start | of which processor | Next plugin, same process |"
    );
    println!("| --- | --- | --- | --- | --- | --- |");
    for candidate in &CANDIDATES {
        let own = candidate.plugin.is_empty();
        let engine = if own { 0 } else { size(&format!("bin/{}", candidate.runner)) - baseline };
        let file = if own { "bin/indicator".into() } else { format!("plugins/{}", candidate.plugin) };
        let (cold, cpu, next) = start_times(candidate);
        println!(
            "| {} | {} | {:.1} KB | {} | {} | {} |",
            candidate.name,
            megabytes(engine),
            size(&file) as f64 / 1e3,
            millis(cold),
            millis(cpu),
            if own { "does not apply".into() } else { millis(next) },
        );
    }

    println!(
        "\n| Candidate | 1 plugin | 10 in one process | each further | 10 processes | each further | each further, 16 KB pages | page tables each |"
    );
    println!("| --- | --- | --- | --- | --- | --- | --- | --- |");
    for candidate in &CANDIDATES {
        let one = total(&loaded(candidate, 1, true));
        let apart = total(&loaded(candidate, MANY, true));
        let further = |many: u64, one: u64| megabytes(many.saturating_sub(one) / (MANY as u64 - 1));
        let (shared, each) = if candidate.plugin.is_empty() {
            ("does not apply".into(), "does not apply".into())
        } else {
            let shared = total(&loaded(candidate, MANY, false));
            (megabytes(shared.pss), further(shared.pss, one.pss))
        };
        println!(
            "| {} | {} | {shared} | {each} | {} | {} | {} | {} |",
            candidate.name,
            megabytes(one.pss),
            megabytes(apart.pss),
            megabytes(apart.private / MANY as u64),
            megabytes(apart.private_16k / MANY as u64),
            megabytes(apart.tables / MANY as u64),
        );
    }

    println!(
        "\n| Candidate | Update: plugin | Update: shell | Update: round trip | Click: plugin | Click: shell | Click: round trip |"
    );
    println!("| --- | --- | --- | --- | --- | --- | --- |");
    for candidate in &CANDIDATES {
        let mut shell = loaded(candidate, 1, true);
        let update = cost(&mut shell, |shell| shell.tick(0));
        let click = cost(&mut shell, |shell| shell.click(0, Kind::Button));
        println!(
            "| {} | {} | {} | {} | {} | {} | {} |",
            candidate.name,
            micros(update.runner),
            micros(update.shell),
            micros(update.round_trip),
            micros(click.runner),
            micros(click.shell),
            micros(click.round_trip),
        );
    }
}
