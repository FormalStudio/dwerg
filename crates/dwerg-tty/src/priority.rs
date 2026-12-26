//! The main thread before every ordinary one, so that a busy machine misses no frame, and with a limit, so that a mistake
//! in it does not take the machine. The right to it comes from rtkit, which gives it to one thread. A right of the
//! program's own would also be one of every library that a user has it load.
//!
//! The kernel ends a process of which such a thread has not slept for 200 ms, which rtkit asks for. Its warning, `SIGXCPU`,
//! does not come while the thread is in the kernel, for memory or in a driver, and so comes too late. So a thread of its own
//! watches the time, for which the main one sets a timer whenever it wakes up. At rest there is none, and nothing wakes.
//!
//! The kernel begins to count anew only when a thread wakes up that is realtime already. What the main one had used before it
//! became an ordinary one still counts when it gets the priority back, however long that took.
//!
//! While it waits for a lock that inherits priority, as those of NVIDIA's driver do, the thread that has the lock gets its
//! priority. The limit is one of the process, so it holds for that thread too, which may compile or copy for longer.

use std::{
    error::Error,
    io,
    os::fd::OwnedFd,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
    },
    thread,
    time::{Duration, Instant},
};

use dwerg_comp::State;
use rustix::time::{
    Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec, timerfd_create, timerfd_settime,
};
use smithay::reexports::calloop::{
    EventIterator, EventSource, LoopHandle, Poll, PostAction, Readiness, Token, TokenFactory,
    ping::{Ping, make_ping},
};
use zbus::{Connection, proxy, proxy::CacheProperties};

/// Below everything else that is realtime: the driver's thread that stamps the flips, and the sound.
const PRIORITY: u32 = 1;
/// The thread that takes it away goes before it.
const WATCHER: u32 = 2;
/// How long the main thread is ordinary after it did not come to rest. Each time doubles it.
const PAUSE: Duration = Duration::from_secs(10);
const LONGEST_PAUSE: Duration = Duration::from_secs(600);
/// After so long without such a time it is the first one again.
const FORGOTTEN: Duration = Duration::from_secs(3600);

/// How much processor time the main thread may use without sleeping. The slowest frame there is takes a fifth of it.
const MOST: Duration = Duration::from_millis(100);
/// The timer comes this much after that, since the thread may have waited for its turn.
const LATER: Duration = Duration::from_millis(20);
/// What it may use after it got its priority, until the kernel counts anew.
const MOST_AT_FIRST: Duration = Duration::from_millis(50);
/// And together with what was counted before. With so much counted there is no other try.
const MOST_IN_ALL: Duration = Duration::from_millis(150);
const STEP: Duration = Duration::from_millis(10);

#[proxy(
    interface = "org.freedesktop.RealtimeKit1",
    default_service = "org.freedesktop.RealtimeKit1",
    default_path = "/org/freedesktop/RealtimeKit1",
    gen_blocking = false
)]
trait RealtimeKit {
    /// Of the calling process.
    fn make_thread_realtime(&self, thread: u64, priority: u32) -> zbus::Result<()>;
    /// The highest limit that it accepts, in microseconds.
    #[zbus(property(emits_changed_signal = "false"), name = "RTTimeUSecMax")]
    fn longest(&self) -> zbus::Result<i64>;
}

/// What the main thread says of itself.
#[derive(Debug, Default)]
struct Said {
    /// It is about to wait for events. It does not have to when there are some already.
    waits: AtomicBool,
    /// How often it has slept there.
    sleeps: AtomicU64,
    /// The processor time it had used when it woke up, in nanoseconds.
    woke: AtomicU64,
}

/// The main thread's part, called by the event loop around each wait.
pub struct Turns {
    said: Arc<Said>,
    timer: Arc<OwnedFd>,
    /// How often the thread had slept anywhere before this wait.
    slept: libc::c_long,
}

impl Turns {
    fn new() -> io::Result<Self> {
        let timer = timerfd_create(TimerfdClockId::Monotonic, TimerfdFlags::CLOEXEC)?;
        let said = Said { woke: AtomicU64::new(nanoseconds(libc::CLOCK_THREAD_CPUTIME_ID)), ..Default::default() };
        Ok(Self { said: said.into(), timer: timer.into(), slept: slept() })
    }

    fn waits(&mut self) -> io::Result<()> {
        self.said.waits.store(true, SeqCst);
        self.slept = slept();
        self.set(Duration::ZERO)
    }

    /// Events that were there already come without any sleep, and then the kernel goes on counting.
    fn wakes(&mut self) -> io::Result<()> {
        let now = nanoseconds(libc::CLOCK_THREAD_CPUTIME_ID);
        if slept() != self.slept {
            self.said.woke.store(now, SeqCst);
            self.said.sleeps.fetch_add(1, SeqCst);
        }
        self.said.waits.store(false, SeqCst);
        let used = Duration::from_nanos(now.saturating_sub(self.said.woke.load(SeqCst)));
        self.set((MOST + LATER).saturating_sub(used).max(Duration::from_millis(1)))
    }

    /// Nothing for no time at all.
    fn set(&self, time: Duration) -> io::Result<()> {
        let none = Timespec { tv_sec: 0, tv_nsec: 0 };
        let time = Timespec { tv_sec: 0, tv_nsec: time.subsec_nanos().into() };
        timerfd_settime(&*self.timer, TimerfdTimerFlags::empty(), &Itimerspec { it_interval: none, it_value: time })?;
        Ok(())
    }
}

impl EventSource for Turns {
    type Event = ();
    type Metadata = ();
    type Ret = ();
    type Error = io::Error;
    const NEEDS_EXTRA_LIFECYCLE_EVENTS: bool = true;

    fn process_events<F: FnMut((), &mut ())>(&mut self, _: Readiness, _: Token, _: F) -> io::Result<PostAction> {
        Ok(PostAction::Continue)
    }

    fn register(&mut self, _: &mut Poll, _: &mut TokenFactory) -> smithay::reexports::calloop::Result<()> {
        Ok(())
    }

    fn reregister(&mut self, _: &mut Poll, _: &mut TokenFactory) -> smithay::reexports::calloop::Result<()> {
        Ok(())
    }

    fn unregister(&mut self, _: &mut Poll) -> smithay::reexports::calloop::Result<()> {
        Ok(())
    }

    fn before_sleep(&mut self) -> smithay::reexports::calloop::Result<Option<(Readiness, Token)>> {
        self.waits()?;
        Ok(None)
    }

    fn before_handle_events(&mut self, _: EventIterator<'_>) {
        if let Err(error) = self.wakes() {
            tracing::error!(%error, "nobody watches the main thread, so it is an ordinary one");
            // SAFETY: it only asks the kernel.
            make_ordinary(unsafe { libc::gettid() });
        }
    }
}

fn nanoseconds(clock: libc::clockid_t) -> u64 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: the value outlives the call. It stays zero for a clock that is not there.
    unsafe { libc::clock_gettime(clock, &mut time) };
    time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64
}

/// How often the calling thread has waited for something.
fn slept() -> libc::c_long {
    // SAFETY: all zeros is a value of this type, which outlives the call.
    unsafe {
        let mut usage = std::mem::zeroed::<libc::rusage>();
        libc::getrusage(libc::RUSAGE_THREAD, &mut usage);
        usage.ru_nvcsw
    }
}

/// Has the calling thread, which is the first of the process, put before all ordinary ones, whenever rtkit gets to it. No
/// thread or program started by it has that. Without rtkit it stays an ordinary one.
pub fn raise(handle: &LoopHandle<'static, State>) {
    let started = (|| {
        let turns = Turns::new()?;
        let mut clock = 0;
        // SAFETY: the thread is the calling one, and the value outlives the call.
        match unsafe { libc::pthread_getcpuclockid(libc::pthread_self(), &mut clock) } {
            0 => {}
            error => return Err(io::Error::from_raw_os_error(error)),
        }
        let (wake, woken) = make_ping()?;
        // SAFETY: it only asks the kernel.
        let thread = unsafe { libc::getpid() };
        let watcher = Watcher { said: turns.said.clone(), timer: turns.timer.clone(), clock, thread, wake };
        handle.insert_source(woken, |(), (), _| ()).map_err(|error| io::Error::other(error.to_string()))?;
        handle.insert_source(turns, |(), (), _| ()).map_err(|error| io::Error::other(error.to_string()))?;
        thread::Builder::new().name("watcher".into()).spawn(move || watcher.watch())
    })();
    if let Err(error) = started {
        ordinary(&error);
    }
}

fn ordinary(why: &dyn std::fmt::Display) {
    tracing::warn!(%why, "the main thread is an ordinary one, so a busy machine can make frames late");
}

/// What rtkit said.
type Answer = Result<(), Box<dyn Error + Send + Sync>>;

/// The thread that watches the main one.
struct Watcher {
    said: Arc<Said>,
    timer: Arc<OwnedFd>,
    /// The processor time of the main thread.
    clock: libc::clockid_t,
    thread: libc::pid_t,
    /// Wakes it up.
    wake: Ping,
}

/// What was the last time the main thread had its priority.
#[derive(Default)]
struct Before {
    pause: Option<Duration>,
    /// What the kernel has counted since the thread slept with its priority.
    counted: Duration,
}

impl Watcher {
    fn watch(&self) {
        let mut before = Before::default();
        while before.counted < MOST_IN_ALL {
            self.watch_once(&mut before, |thread, priority| async_io::block_on(ask(thread, priority)));
            thread::sleep(before.pause.unwrap_or(PAUSE));
        }
        ordinary(&"it was awake whenever it got its priority");
    }

    /// Has both threads get their priority, and takes the main one's when it does not come to rest.
    fn watch_once(&self, before: &mut Before, ask: impl Fn(libc::pid_t, u32) -> Answer + Sync) {
        // What it does at the start takes longer than it may, and so may what it did the last time.
        self.wait_for_rest();
        // The processor time it had before it got its priority.
        let mut had = None;
        // And when that was taken away.
        let mut until = None;
        let (mut counts_anew, mut since) = (false, None);
        let ended = thread::scope(|scope| {
            // SAFETY: it only asks the kernel.
            let own = unsafe { libc::gettid() };
            // Nobody else could take it away again.
            ask(own, WATCHER)?;
            self.wait_for_rest();
            let mut used = nanoseconds(self.clock);
            // The answer comes through a program that is an ordinary one, so on a busy machine long after the priority.
            let answer = thread::Builder::new().spawn_scoped(scope, || ask(self.thread, PRIORITY))?;
            while !answer.is_finished() {
                let now = nanoseconds(self.clock);
                if !is_ordinary(self.thread) {
                    break;
                }
                used = now;
                thread::sleep(STEP);
            }
            had = Some(used);
            if answer.is_finished() {
                answer.join().map_err(|_| "nobody asked for it")??;
            }
            since = Some(Instant::now());
            tracing::info!("the main thread is before all ordinary ones");
            counts_anew = self.counts_anew(used, MOST_AT_FIRST.min(MOST_IN_ALL.saturating_sub(before.counted)));
            let mut too_long = !counts_anew;
            while !too_long {
                rustix::io::read(&*self.timer, &mut [0; 8])?;
                too_long = self.is_too_long(self.said.woke.load(SeqCst), MOST);
            }
            // The scope ends with the answer.
            make_ordinary(self.thread);
            until = Some(nanoseconds(self.clock));
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        });
        // An answer may have been lost, and not the priority.
        make_ordinary(self.thread);
        let until = until.unwrap_or_else(|| nanoseconds(self.clock));
        let used_since = |then| Duration::from_nanos(until.saturating_sub(then));
        if counts_anew {
            before.counted = used_since(self.said.woke.load(SeqCst));
        } else if let Some(had) = had {
            before.counted += used_since(had);
        }
        let pause = pause(before.pause, since.map_or(Duration::ZERO, |since| since.elapsed()));
        before.pause = Some(pause);
        match ended {
            Ok(()) => {
                tracing::warn!(?pause, "the main thread did not come to rest, and is an ordinary one for a while")
            }
            Err(error) => {
                tracing::warn!(%error, ?pause, "the main thread is an ordinary one for a while, so a busy machine can make frames late");
            }
        }
    }

    fn wait_for_rest(&self) {
        let before = self.said.sleeps.load(SeqCst);
        while self.said.sleeps.load(SeqCst) == before || !self.said.waits.load(SeqCst) {
            if self.said.waits.load(SeqCst) && self.is_asleep() {
                break;
            }
            thread::sleep(STEP);
        }
    }

    /// Waits until the main thread, which has just got its priority, has slept with it and was woken, or has used so much
    /// since then without that, or lends it for too long. Whether it was woken.
    fn counts_anew(&self, since: u64, most: Duration) -> bool {
        let sleeps = self.said.sleeps.load(SeqCst);
        let mut lends = None;
        loop {
            // It may have been woken before it got the priority and not have noted that yet, so one time says nothing.
            if self.said.sleeps.load(SeqCst) >= sleeps + 2 {
                return true;
            }
            // That it does not run says nothing either: a thread is marked as asleep before it leaves the processor, and
            // for one that is woken in between the kernel goes on counting.
            if !self.runs() {
                self.wake.ping();
            }
            let used = Duration::from_nanos(nanoseconds(self.clock).saturating_sub(since));
            if used >= most {
                return false;
            }
            // It lends it for moments all the time, of which one that has just begun is no reason.
            lends = if Self::lends() { lends.or_else(|| Some(Instant::now())) } else { None };
            if lends.is_some_and(|since| since.elapsed() >= MOST_AT_FIRST) {
                return false;
            }
            thread::sleep((most - used).clamp(Duration::from_millis(1), STEP));
        }
    }

    /// Whether the main thread is on a processor, or waits for one.
    fn runs(&self) -> bool {
        let stat = std::fs::read_to_string(format!("/proc/self/task/{}/stat", self.thread)).unwrap_or_default();
        // The name before it is in brackets and can have any letter in it.
        stat.rsplit_once(") ").is_none_or(|(_, state)| state.starts_with('R'))
    }

    /// Waits until the main thread waits for events, or has used so much since then without sleep, or lends its priority,
    /// which it may have done for as long as it is awake. Whether it is one of the last two.
    fn is_too_long(&self, since: u64, most: Duration) -> bool {
        let sleeps = self.said.sleeps.load(SeqCst);
        loop {
            let used = Duration::from_nanos(nanoseconds(self.clock).saturating_sub(since));
            if self.said.sleeps.load(SeqCst) != sleeps {
                return false;
            }
            if used >= most || Self::lends() {
                return true;
            }
            if self.said.waits.load(SeqCst) && self.is_asleep() {
                return false;
            }
            thread::sleep(STEP);
        }
    }

    /// Whether an ordinary thread of the process has the main one's priority, because that waits for a lock of it. Yes
    /// when nobody can tell, as without a file descriptor left.
    fn lends() -> bool {
        let Ok(mut threads) = std::fs::read_dir("/proc/self/task") else { return true };
        threads.any(|thread| match thread.and_then(|thread| std::fs::read(thread.path().join("stat"))) {
            Ok(stat) => is_lent(&String::from_utf8_lossy(&stat)),
            // It has ended meanwhile.
            Err(error) => error.kind() != io::ErrorKind::NotFound && error.raw_os_error() != Some(libc::ESRCH),
        })
    }

    /// Whether the main thread, which waits for events, uses no time.
    fn is_asleep(&self) -> bool {
        let used = nanoseconds(self.clock);
        thread::sleep(STEP);
        nanoseconds(self.clock) == used
    }
}

/// Whether a thread with this `/proc/<pid>/stat` runs as a realtime one and is none by its own policy.
fn is_lent(stat: &str) -> bool {
    // The name before it is in brackets and can have any letter in it. What follows begins with the third field.
    let fields: Vec<_> = stat.rsplit_once(") ").map_or(stat, |(_, fields)| fields).split(' ').collect();
    let field = |number: usize| fields.get(number - 3).and_then(|field| field.parse::<i32>().ok());
    let own = |policy| matches!(policy, libc::SCHED_FIFO | libc::SCHED_RR | libc::SCHED_DEADLINE);
    field(18).is_some_and(|priority| priority < 0) && field(41).is_some_and(|policy| !own(policy))
}

/// How long the main thread is ordinary now, by how long it was so the last time, and how long it had its priority since.
fn pause(last: Option<Duration>, since: Duration) -> Duration {
    last.filter(|_| since < FORGOTTEN).map_or(PAUSE, |last| (last * 2).min(LONGEST_PAUSE))
}

/// Takes the priority from a thread, whatever that does at the moment. The flag stays, since taking
/// it off needs a right that this process does not have.
fn make_ordinary(thread: libc::pid_t) {
    let ordinary = libc::sched_param { sched_priority: 0 };
    // SAFETY: the parameter outlives the call.
    unsafe { libc::sched_setscheduler(thread, libc::SCHED_OTHER | libc::SCHED_RESET_ON_FORK, &ordinary) };
}

fn is_ordinary(thread: libc::pid_t) -> bool {
    // SAFETY: it only asks the kernel.
    unsafe { libc::sched_getscheduler(thread) & !libc::SCHED_RESET_ON_FORK == libc::SCHED_OTHER }
}

/// Has rtkit give a thread of this process a priority.
async fn ask(thread: libc::pid_t, priority: u32) -> Answer {
    let bus = Connection::system().await?;
    // To fill a cache zbus asks for all properties at once, which the rtkit of Debian and Ubuntu does not know.
    let rtkit = RealtimeKitProxy::builder(&bus).cache_properties(CacheProperties::No).build().await?;
    limit(rtkit.longest().await?.try_into()?)?;
    Ok(rtkit.make_thread_realtime(thread.try_into()?, priority).await?)
}

/// How long such a thread may go without sleeping. The kernel lets no ordinary user take this back.
fn limit(longest: libc::rlim_t) -> io::Result<()> {
    let done = |result: libc::c_int| if result == 0 { Ok(()) } else { Err(io::Error::last_os_error()) };
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: each call gets a pointer to a value that outlives it.
    unsafe {
        done(libc::getrlimit(libc::RLIMIT_RTTIME, &mut limit))?;
        limit.rlim_max = limit.rlim_max.min(longest);
        limit.rlim_cur = limit.rlim_max;
        done(libc::setrlimit(libc::RLIMIT_RTTIME, &limit))
    }
}

/// Whether the first thread of the process is before the ordinary ones.
pub fn is_raised() -> bool {
    // SAFETY: it only asks the kernel.
    unsafe { libc::sched_getscheduler(libc::getpid()) & !libc::SCHED_RESET_ON_FORK == libc::SCHED_RR }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use dwerg_test::budget;
    use rustix::event::{PollFd, PollFlags, poll};
    use smithay::reexports::calloop::EventLoop;

    use super::*;

    /// Whether the timer runs out within twice the time it is set to.
    fn runs_out(turns: &Turns) -> bool {
        let most = Timespec { tv_sec: 0, tv_nsec: ((MOST + LATER) * 2).subsec_nanos().into() };
        poll(&mut [PollFd::new(&*turns.timer, PollFlags::IN)], Some(&most)).unwrap() == 1
    }

    fn spin(time: Duration) {
        let begin = nanoseconds(libc::CLOCK_THREAD_CPUTIME_ID);
        while nanoseconds(libc::CLOCK_THREAD_CPUTIME_ID) - begin < time.as_nanos() as u64 {}
    }

    /// The watcher of the calling thread.
    fn watcher(turns: &Turns) -> Watcher {
        let mut clock = 0;
        // SAFETY: the thread is the calling one, and the value outlives the call.
        let thread = unsafe {
            assert_eq!(libc::pthread_getcpuclockid(libc::pthread_self(), &mut clock), 0);
            libc::gettid()
        };
        Watcher { said: turns.said.clone(), timer: turns.timer.clone(), clock, thread, wake: make_ping().unwrap().0 }
    }

    /// What the watcher of this thread says when the timer has run out during this.
    fn watched(during: impl FnOnce()) -> bool {
        let mut turns = Turns::new().unwrap();
        let watcher = watcher(&turns);
        turns.waits().unwrap();
        thread::sleep(STEP);
        turns.wakes().unwrap();
        let since = turns.said.woke.load(SeqCst);
        let watches = thread::spawn(move || watcher.is_too_long(since, MOST));
        during();
        turns.waits().unwrap();
        thread::sleep(STEP * 5);
        turns.wakes().unwrap();
        watches.join().unwrap()
    }

    #[test]
    fn at_rest_there_is_no_timer() {
        let mut turns = Turns::new().unwrap();
        turns.wakes().unwrap();
        assert!(runs_out(&turns));
        turns.wakes().unwrap();
        turns.waits().unwrap();
        assert!(!runs_out(&turns));
    }

    #[test]
    fn only_processor_time_without_a_rest_is_too_long() {
        assert!(watched(|| spin(MOST * 2)));
        assert!(!watched(|| thread::sleep(MOST * 2)));
        assert!(!watched(|| spin(MOST / 4)));
    }

    #[test]
    fn a_priority_that_is_lent_is_told_from_an_own_one() {
        let stat = |priority: i32, policy: i32| {
            let zeros = |count| vec!["0"; count].join(" ");
            format!("7 (a) b) R {} {priority} {} {policy} 0 0\n", zeros(14), zeros(22))
        };
        for policy in [libc::SCHED_OTHER, libc::SCHED_BATCH, libc::SCHED_IDLE] {
            assert!(is_lent(&stat(-2, policy)));
        }
        for policy in [libc::SCHED_RR, libc::SCHED_FIFO, libc::SCHED_DEADLINE] {
            assert!(!is_lent(&stat(-2, policy)));
        }
        assert!(!is_lent(&stat(20, libc::SCHED_OTHER)));
        assert!(!is_lent(""));
        let own = std::fs::read_to_string("/proc/thread-self/stat").unwrap();
        assert_eq!(own.rsplit_once(") ").unwrap().1.split(' ').nth(38), Some("0"), "{own}");
        assert!(!is_lent(&own));
    }

    #[test]
    fn events_that_were_there_already_are_no_rest() {
        let mut turns = Turns::new().unwrap();
        let woke = |turns: &Turns| turns.said.woke.load(SeqCst);
        let before = woke(&turns);
        turns.waits().unwrap();
        turns.wakes().unwrap();
        assert_eq!(woke(&turns), before);
        turns.waits().unwrap();
        thread::sleep(STEP);
        turns.wakes().unwrap();
        assert!(woke(&turns) > before);
    }

    #[test]
    fn a_pause_doubles_up_to_ten_minutes_and_is_forgotten_after_an_hour() {
        let mut last = None;
        let mut next = |since| {
            last = Some(pause(last, Duration::from_secs(since)));
            last.unwrap().as_secs()
        };
        assert_eq!([(); 8].map(|()| next(1)), [10, 20, 40, 80, 160, 320, 600, 600]);
        assert_eq!([3599, 3600, 1].map(next), [600, 10, 20]);
    }

    /// Has the calling thread come to rest until its priority is asked for, which `answer` does in place of rtkit, and then
    /// do something. What was asked for, the processor time since then, and what the watcher noted.
    fn asked(
        before: Before,
        answer: impl Fn(libc::pid_t, u32) -> Answer + Send + Sync + 'static,
        during: impl FnOnce(),
    ) -> (Vec<u32>, Duration, Before) {
        let mut turns = Turns::new().unwrap();
        let watcher = watcher(&turns);
        let asks = Arc::new(AtomicBool::new(false));
        let told = asks.clone();
        let watches = thread::spawn(move || {
            let mut before = before;
            let asked = Mutex::new((Vec::new(), 0));
            watcher.watch_once(&mut before, |thread, priority| {
                let mut asked = asked.lock().unwrap();
                asked.0.push(priority);
                asked.1 = nanoseconds(watcher.clock);
                drop(asked);
                told.store(priority == PRIORITY, SeqCst);
                answer(thread, priority)
            });
            let used = nanoseconds(watcher.clock);
            let (asked, then) = asked.into_inner().unwrap();
            (asked, Duration::from_nanos(used - then), before)
        });
        while !asks.load(SeqCst) && !watches.is_finished() {
            turns.waits().unwrap();
            thread::sleep(STEP * 2);
            turns.wakes().unwrap();
        }
        during();
        watches.join().unwrap()
    }

    /// The watcher is an ordinary thread here, which a busy machine makes late now and then. One time in time will do.
    fn in_time(mut once: impl FnMut() -> Result<(), String>) {
        let mut said = Vec::new();
        while let Err(late) = once() {
            said.push(late);
            assert!(said.len() < 20, "{said:#?}");
        }
    }

    #[test]
    fn whatever_rtkit_says_it_is_asked_again_and_for_the_watcher_first() {
        let round = |last: Option<u64>, refused| {
            let before = Before { pause: last.map(Duration::from_secs), ..Default::default() };
            let answer = move |_, priority| if refused == Some(priority) { Err("no".into()) } else { Ok(()) };
            let (asked, _, after) = asked(before, answer, || spin(MOST * 2));
            (after.pause.unwrap().as_secs(), asked)
        };
        assert_eq!(round(None, Some(WATCHER)), (10, vec![WATCHER]));
        assert_eq!(round(Some(10), Some(PRIORITY)), (20, vec![WATCHER, PRIORITY]));
        assert_eq!(round(Some(20), None), (40, vec![WATCHER, PRIORITY]));
    }

    /// The kernel ends the process at 200 ms.
    #[test]
    fn what_was_counted_before_the_pause_still_counts_after_it() {
        for counted in [0, 60, 120, 149].map(Duration::from_millis) {
            in_time(|| {
                let (_, took, after) =
                    asked(Before { counted, ..Default::default() }, |_, _| Ok(()), || spin(MOST * 2));
                let most = MOST_AT_FIRST.min(MOST_IN_ALL.saturating_sub(counted));
                assert!(after.counted >= counted + most, "{:?} after {counted:?}", after.counted);
                if took < most + STEP * 2 && after.counted < counted + most + STEP * 3 {
                    return Ok(());
                }
                Err(format!("{counted:?} were counted, then {took:?} went by, and it noted {:?}", after.counted))
            });
        }
    }

    /// Any other policy does for the watcher, and this one needs no right.
    fn give(thread: libc::pid_t) {
        let none = libc::sched_param { sched_priority: 0 };
        // SAFETY: the parameter outlives the call.
        assert_eq!(
            unsafe { libc::sched_setscheduler(thread, libc::SCHED_BATCH | libc::SCHED_RESET_ON_FORK, &none) },
            0
        );
        assert!(!is_ordinary(thread));
    }

    #[test]
    fn a_priority_that_comes_long_before_the_answer_is_taken_away_in_time() {
        in_time(|| {
            // No answer until it is taken away.
            let late = |thread, priority| {
                if priority == PRIORITY {
                    give(thread);
                    let begin = Instant::now();
                    while !is_ordinary(thread) {
                        assert!(begin.elapsed() < Duration::from_secs(20), "nobody has taken it away");
                        thread::sleep(Duration::from_millis(1));
                    }
                }
                Ok(())
            };
            // SAFETY: it only asks the kernel.
            let own = unsafe { libc::gettid() };
            let (_, took, after) = asked(Before::default(), late, || {
                while is_ordinary(own) {}
                while !is_ordinary(own) {}
            });
            assert!(after.counted >= MOST_AT_FIRST, "{:?}", after.counted);
            if took < MOST_AT_FIRST + STEP * 2 { Ok(()) } else { Err(format!("it had it for {took:?}")) }
        });
    }

    #[test]
    fn what_it_uses_before_it_has_the_priority_does_not_count() {
        in_time(|| {
            let given = Arc::new(AtomicU64::new(0));
            let answer = {
                let given = given.clone();
                move |thread, priority| {
                    if priority == PRIORITY {
                        while given.load(SeqCst) == 0 {
                            thread::sleep(Duration::from_millis(1));
                        }
                        give(thread);
                    }
                    Ok(())
                }
            };
            let (_, _, after) = asked(Before::default(), answer, || {
                spin(MOST * 2);
                given.store(1, SeqCst);
                spin(MOST * 2);
            });
            if after.counted < MOST_AT_FIRST + STEP * 4 { Ok(()) } else { Err(format!("{:?}", after.counted)) }
        });
    }

    #[test]
    fn a_thread_that_was_woken_before_it_got_its_priority_is_not_counted_anew() {
        let mut turns = Turns::new().unwrap();
        turns.waits().unwrap();
        thread::sleep(STEP);
        let watcher = watcher(&turns);
        let since = nanoseconds(watcher.clock);
        let watches = thread::spawn(move || watcher.counts_anew(since, MOST_AT_FIRST));
        // The watcher sees it run first, and only then does it say that it has slept.
        spin(STEP);
        turns.wakes().unwrap();
        spin(MOST);
        assert!(!watches.join().unwrap());
    }

    #[test]
    fn a_thread_that_only_looks_asleep_is_not_counted_anew() {
        let turns = Turns::new().unwrap();
        let watcher = watcher(&turns);
        let since = nanoseconds(watcher.clock);
        let watches = thread::spawn(move || watcher.counts_anew(since, MOST_AT_FIRST));
        // It is seen as asleep for all of this time, and notes no sleep.
        thread::sleep(STEP * 5);
        spin(MOST);
        assert!(!watches.join().unwrap());
    }

    #[test]
    fn two_sleeps_with_the_priority_are_counted_anew_and_the_watcher_causes_them() {
        let mut turns = Turns::new().unwrap();
        let (wake, woken) = make_ping().unwrap();
        let watcher = Watcher { wake, ..watcher(&turns) };
        let since = nanoseconds(watcher.clock);
        let watches = thread::spawn(move || watcher.counts_anew(since, MOST));
        let mut events = EventLoop::<()>::try_new().unwrap();
        events.handle().insert_source(woken, |(), (), _| ()).unwrap();
        while !watches.is_finished() {
            turns.waits().unwrap();
            events.dispatch(Duration::from_secs(10), &mut ()).unwrap();
            turns.wakes().unwrap();
        }
        assert!(watches.join().unwrap());
        assert!(turns.said.sleeps.load(SeqCst) >= 2);
    }

    #[test]
    fn it_costs_a_turn_next_to_nothing() {
        const TURNS: u32 = 1000;
        let mut turns = Turns::new().unwrap();
        let mut took = || {
            let begin = Instant::now();
            for _ in 0..TURNS {
                turns.waits().unwrap();
                turns.wakes().unwrap();
            }
            begin.elapsed().as_secs_f64() * 1e6 / f64::from(TURNS)
        };
        // The machine has other work as well.
        let best = (0..50).map(|_| took()).fold(f64::INFINITY, f64::min);
        budget!("display", "watching-a-turn", best);
    }
}
