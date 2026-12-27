//! One process per invocation. Read main.js on stdin and return a label or a proposed split tree.

mod sandbox;

use std::io::{self, Read, Write};
use std::process::ExitCode;
use std::time::Duration;

use rquickjs::{Context, Runtime};

const MAX_SOURCE: u64 = 64 * 1024;
const MAX_CHARS: usize = 32;
const BUDGET: Duration = Duration::from_millis(100);

fn main() -> ExitCode {
    // Never print a guest exception. Even formatting one can run more JavaScript.
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    sandbox::limit_process()?;
    let mut args = std::env::args_os().skip(1);
    let count = match args.next() {
        None => None,
        Some(flag) if flag == "--layout" => {
            let count = args.next().and_then(|n| n.to_str()?.parse::<u8>().ok());
            if !matches!(count, Some(1..=64)) || args.next().is_some() {
                return Err("invalid window count".into());
            }
            count
        }
        Some(_) => return Err("unknown argument".into()),
    };
    let mut source = String::new();
    io::stdin().lock().take(MAX_SOURCE + 1).read_to_string(&mut source)?;
    if source.len() > MAX_SOURCE as usize || source.contains('\0') {
        return Err("invalid main.js".into());
    }
    sandbox::restrict()?;

    let deadline = cpu_time()? + BUDGET;
    let runtime = Runtime::new()?;
    runtime.set_memory_limit(32 * 1024 * 1024);
    runtime.set_max_stack_size(256 * 1024);
    runtime.set_interrupt_handler(Some(Box::new(move || !matches!(cpu_time(), Ok(now) if now < deadline))));
    let context = Context::full(&runtime)?;
    let reply = context.with(|ctx| {
        // Separate global evaluations also find a top-level const panel. No module loader or host functions.
        ctx.eval::<(), _>(source)?;
        match count {
            // The compositor validates the tree against the live workspace before applying it.
            Some(n) => ctx.eval::<String, _>(format!("JSON.stringify(layout({n}))")),
            None => ctx.eval::<String, _>("panel()"),
        }
    })?;
    if cpu_time()? >= deadline
        || if count.is_some() { reply.is_empty() || reply.len() > 3500 } else { reply.chars().count() > MAX_CHARS }
        || reply.chars().any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return Err("invalid plugin response".into());
    }
    let mut out = io::stdout().lock();
    out.write_all(reply.as_bytes())?;
    out.flush()?;
    Ok(())
}

fn cpu_time() -> io::Result<Duration> {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: time is writable and the kernel fills it on success.
    if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Duration::new(time.tv_sec as u64, time.tv_nsec as u32))
}
