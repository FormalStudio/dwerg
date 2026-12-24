//! What the session's processes cost: memory, wakeups and processor time.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::time::Duration;

use serde_json::{Value, json};

struct Proc {
    pid: u32,
    name: String,
    cgroup: String,
}

/// Every process of the user's session, which is what systemd put under the user's slice. The lab's
/// own helpers are started from its ssh connection and are not in there.
fn session(uid: u32) -> io::Result<Vec<Proc>> {
    let slice = format!("/user-{uid}.slice/");
    let mut out = Vec::new();
    for e in fs::read_dir("/proc")? {
        let Some(pid) = e?.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        let Ok(cgroup) = fs::read_to_string(format!("/proc/{pid}/cgroup")) else { continue };
        if !cgroup.contains(&slice) {
            continue;
        }
        // The kernel cuts `comm` at 15 characters, so the name comes from the command line, and from
        // the script for an interpreter.
        let args = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        let mut args = args.split(|b| *b == 0).map(|a| String::from_utf8_lossy(a).into_owned());
        let base = |a: String| a.split(' ').next().unwrap_or("").rsplit('/').next().unwrap_or("").to_string();
        let mut name = args.next().map(base).unwrap_or_default();
        if (name == "gjs" || name.starts_with("python"))
            && let Some(script) = args.find(|a| !a.starts_with('-'))
        {
            name = format!("{name} {}", base(script));
        }
        if name.is_empty() {
            continue;
        }
        out.push(Proc { pid, name, cgroup: cgroup.trim().rsplit('/').next().unwrap_or("").into() });
    }
    Ok(out)
}

pub fn memory(uid: u32) -> io::Result<Value> {
    let mut rows = Vec::new();
    for p in session(uid)? {
        let Ok(text) = fs::read_to_string(format!("/proc/{}/smaps_rollup", p.pid)) else { continue };
        let field = |name: &str| {
            text.lines().find_map(|l| l.strip_prefix(name)?.split_whitespace().next()?.parse::<u64>().ok()).unwrap_or(0)
        };
        rows.push(json!({
            "pid": p.pid, "name": p.name, "unit": p.cgroup,
            "kib": field("Pss:") + field("SwapPss:"), "swap": field("SwapPss:"),
            "anon": field("Pss_Anon:"), "file": field("Pss_File:"), "shmem": field("Pss_Shmem:"),
        }));
    }
    Ok(Value::Array(rows))
}

/// (times scheduled in, nanoseconds on a processor) of each thread.
fn threads(procs: &[Proc]) -> HashMap<(u32, u32), (u64, u64)> {
    let mut out = HashMap::new();
    for p in procs {
        let Ok(tasks) = fs::read_dir(format!("/proc/{}/task", p.pid)) else { continue };
        for t in tasks.flatten() {
            let Some(tid) = t.file_name().to_str().and_then(|n| n.parse().ok()) else { continue };
            let Ok(s) = fs::read_to_string(t.path().join("schedstat")) else { continue };
            let f: Vec<u64> = s.split_whitespace().filter_map(|v| v.parse().ok()).collect();
            if let [ran, _, slices] = f[..] {
                out.insert((p.pid, tid), (slices, ran));
            }
        }
    }
    out
}

/// Times scheduled in and processor time per process over `length`, for a session nobody touches.
pub fn idle(uid: u32, length: Duration) -> io::Result<Value> {
    let procs = session(uid)?;
    let before = threads(&procs);
    std::thread::sleep(length);
    let after = threads(&procs);
    let rows: Vec<Value> = procs
        .iter()
        .map(|p| {
            let (mut wakeups, mut ns) = (0, 0);
            for (key, now) in after.iter().filter(|(k, _)| k.0 == p.pid) {
                let was = before.get(key).copied().unwrap_or_default();
                wakeups += now.0 - was.0;
                ns += now.1 - was.1;
            }
            json!({"pid": p.pid, "name": p.name, "wakeups": wakeups, "ns": ns})
        })
        .collect();
    Ok(json!({"seconds": length.as_secs_f64(), "processes": rows}))
}

/// Whether one process whose owner `matches` holds all the nodes open.
pub fn has_open(nodes: &[&str], matches: impl Fn(u32) -> bool) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(dir) = fs::read_dir("/proc") else { return false };
    dir.flatten().any(|e| {
        if !e.file_name().to_str().is_some_and(|n| n.parse::<u32>().is_ok()) {
            return false;
        }
        if !e.metadata().is_ok_and(|m| matches(m.uid())) {
            return false;
        }
        let Ok(fds) = fs::read_dir(e.path().join("fd")) else { return false };
        let open: Vec<_> = fds.flatten().filter_map(|f| fs::read_link(f.path()).ok()).collect();
        nodes.iter().all(|n| open.iter().any(|o| o.as_os_str() == *n))
    })
}
