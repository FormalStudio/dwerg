//! One process per invocation. Read main.js on stdin and return a label, a proposed split tree or the answer to a call.

mod sandbox;

use std::io::{self, Read, Write};
use std::process::ExitCode;
use std::time::Duration;

use rquickjs::{Context, Function, Runtime};

const MAX_SOURCE: u64 = 64 * 1024;
const MAX_INPUT: u64 = 256 * 1024;
const MAX_ANSWER: usize = 32 * 1024;
const MAX_CHARS: usize = 32;
const BUDGET: Duration = Duration::from_millis(100);

enum Call {
    Panel,
    Layout(u8),
    /// A function of the script that takes and gives plain data.
    Data(&'static str),
}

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
    let call = match (args.next(), args.next()) {
        (None, _) => Call::Panel,
        (Some(flag), Some(count)) if flag == "--layout" => Call::Layout(
            count.to_str().and_then(|n| n.parse().ok()).filter(|n| matches!(n, 1..=64)).ok_or("invalid count")?,
        ),
        (Some(flag), Some(name)) if flag == "--call" => {
            let known = ["requests", "view", "reminders"].into_iter().find(|known| name == *known);
            Call::Data(known.ok_or("unknown call")?)
        }
        _ => return Err("unknown argument".into()),
    };
    if args.next().is_some() {
        return Err("too many arguments".into());
    }
    let limit = if matches!(call, Call::Data(_)) { MAX_SOURCE + 1 + MAX_INPUT } else { MAX_SOURCE };
    let mut source = String::new();
    io::stdin().lock().take(limit + 1).read_to_string(&mut source)?;
    // A call has its input after a NUL, which is in neither of the two.
    let input = match call {
        Call::Data(_) => {
            let at = source.find('\0').ok_or("missing input")?;
            let input = source.split_off(at + 1);
            source.pop();
            input
        }
        _ => String::new(),
    };
    if source.len() > MAX_SOURCE as usize
        || input.len() > MAX_INPUT as usize
        || source.contains('\0')
        || input.contains('\0')
    {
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
        match call {
            // The compositor validates the tree against the live workspace before applying it.
            Call::Layout(n) => ctx.eval::<String, _>(format!("JSON.stringify(layout({n}))")),
            Call::Panel => ctx.eval::<String, _>("panel()"),
            Call::Data(name) => ctx
                .eval::<Function, _>(format!("(input) => JSON.stringify({name}(JSON.parse(input)))"))?
                .call::<_, String>((input,)),
        }
    })?;
    let is_right = match call {
        Call::Panel => reply.chars().count() <= MAX_CHARS,
        Call::Layout(_) => !reply.is_empty() && reply.len() <= 3500,
        Call::Data(_) => !reply.is_empty() && reply.len() <= MAX_ANSWER,
    };
    if cpu_time()? >= deadline
        || !is_right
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
