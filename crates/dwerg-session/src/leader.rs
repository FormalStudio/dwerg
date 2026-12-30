//! The program of the login: it starts the session's units, waits for their end, and ends.

use std::{
    fs::File,
    future::{Future, pending, poll_fn},
    os::unix::process::CommandExt,
    path::Path,
    pin::{Pin, pin},
    process::Command,
    task::Poll,
    time::Duration,
};

use zbus::{Connection, connection::Builder, export::futures_core::Stream};

use crate::{
    Failure, autostart,
    environment::{Variables, assignments, changes, login_lines, parse, write},
    folder, restore,
    systemd::{LoginScreenProxy, ManagerProxy, at_rest, unit},
};

const SESSION: &str = "dwerg-session.target";
/// The last of its units to stop.
const LEADER: &str = "dwerg-leader.service";
const UNITS: [&str; 3] = [SESSION, "dwerg.service", LEADER];
/// The session of any desktop.
pub const ANY: &str = "graphical-session.target";
/// How long the end of a session may take, its own or the one before.
const END: Duration = Duration::from_secs(15);
/// How long the login screen may take to answer.
const ANSWERS: Duration = Duration::from_secs(10);
const GONE: &str = "the connection to systemd has ended";

/// Goes on in the user's login shell, which sets what the user's profile has, as on a terminal. Every desktop does.
pub fn through_login_shell() -> Result<(), Failure> {
    let shell = std::env::var("SHELL").unwrap_or_default();
    let shells = std::fs::read_to_string("/etc/shells").unwrap_or_default();
    let name = Path::new(&shell).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    // Neither `false` nor `nologin` runs a command, and some systems list them.
    if shells.lines().any(|line| line == shell) && !["false", "nologin"].contains(&&*name) {
        let own = std::env::current_exe()?;
        let error = Command::new(&shell)
            .arg0(format!("-{name}"))
            .arg("-c")
            .arg(format!("exec '{}' lead", own.display()))
            .exec();
        tracing::warn!("{shell} does not start: {error}");
    }
    lead()
}

pub fn lead() -> Result<(), Failure> {
    let folder = folder()?;
    std::fs::create_dir_all(&folder)?;
    // `dwerg-leader.service` waits for the end of this lock, which the kernel takes away also when this process is killed.
    let lock = File::create(folder.join("leader"))?;
    if lock.try_lock().is_err() {
        return Err("another Dwerg session of this user runs already".into());
    }
    async_io::block_on(session(&folder))
}

async fn session(folder: &Path) -> Result<(), Failure> {
    let bus = restore::connect(Builder::session()?).await?;
    let manager = ManagerProxy::new(&bus).await?;
    manager.subscribe().await?;
    let mut all = vec![ANY];
    all.extend(UNITS);
    if !at_rest(&manager, &all, END).await? {
        return Err("another desktop of this user runs already".into());
    }
    for unit in UNITS {
        // It counts how often each has failed, and starts none that did so too often. Those it does not know did not.
        manager.reset_failed_unit(unit).await.ok();
    }
    if let Err(error) = restore::keep_screen_saver(&bus).await {
        tracing::warn!("org.gnome.ScreenSaver can be started in this session: {error}");
    }
    if let Err(error) = restore::keep_prompter(&bus).await {
        tracing::warn!("gcr's own prompter can be started in this session: {error}");
    }
    // A machine that lost its power or its systemd in a session has never done this.
    restore::environment(&manager, folder).await?;
    restore::note_services(&manager, folder).await?;
    let login: Variables =
        std::env::vars_os().filter_map(|(a, b)| Some((a.into_string().ok()?, b.into_string().ok()?))).collect();
    write(&folder.join("login"), login_lines(&login))?;
    let changes = changes(login, &parse(manager.environment().await?));
    write(&folder.join(restore::CHANGES), serde_json::to_vec(&changes)?)?;
    manager.set_environment(&assignments(&changes)).await?;

    crate::preview::service(&bus, folder, true).await;
    let ran = run(&bus, &manager).await;
    crate::preview::service(&bus, folder, false).await;
    // Nothing of this session is to be there when the login screen starts the next one.
    let stopped = manager.stop_unit(SESSION, "replace").await;
    let ended = at_rest(&manager, &[LEADER, "dwerg.service", ANY], END).await;
    let restored = restore::environment(&manager, folder).await;
    ran?;
    restored?;
    stopped?;
    if !ended? {
        tracing::warn!("a part of the session has not ended");
    }
    Ok(())
}

/// From the start of the units to the end of the session.
async fn run(bus: &Connection, manager: &ManagerProxy<'_>) -> Result<(), Failure> {
    start(manager).await?;
    tracing::info!("the desktop is there");
    let target = unit(bus, manager, SESSION).await?;
    let over = async {
        let mut states = pin!(target.receive_active_state_changed().await);
        let mut state = target.active_state().await?;
        while state == "active" {
            state = next(states.as_mut()).await.ok_or(GONE)?.get().await?;
        }
        Ok(())
    };
    // Neither the login screen nor a file of the user's keeps the login from its end.
    first(over, async {
        register().await;
        // The desktop is there without them.
        if let Err(error) = autostart::start(manager).await {
            tracing::warn!("the programs that start with the desktop did not: {error}");
        }
        pending().await
    })
    .await
}

/// Starts the units, and waits until they run.
async fn start(manager: &ManagerProxy<'_>) -> Result<(), Failure> {
    // It ends with this function: a stream that nobody reads stops the whole connection once 64 jobs have ended.
    let mut jobs = pin!(manager.receive_job_removed().await?);
    let start = manager.start_unit(SESSION, "replace").await?;
    loop {
        let ended = next(jobs.as_mut()).await.ok_or(GONE)?;
        let ended = ended.args()?;
        if ended.job == start {
            return match &*ended.result {
                "done" => Ok(()),
                result => Err(format!("the desktop did not start: {result}").into()),
            };
        }
    }
}

/// Has GDM put its login screen away. Other login screens do not wait for a word.
async fn register() {
    let said = async {
        let bus = Connection::system().await?;
        let screen = LoginScreenProxy::new(&bus).await?;
        screen.register_display().await?;
        screen.register_session().await
    };
    let limit = async {
        async_io::Timer::after(ANSWERS).await;
        Err(zbus::Error::Failure(format!("no answer in {ANSWERS:?}")))
    };
    if let Err(error) = first(said, limit).await {
        tracing::info!("no login screen was told: {error}");
    }
}

/// What the first of the two to end says. The other goes no further.
pub(super) async fn first<T>(one: impl Future<Output = T>, other: impl Future<Output = T>) -> T {
    let (mut one, mut other) = (pin!(one), pin!(other));
    poll_fn(|context| match one.as_mut().poll(context) {
        Poll::Pending => other.as_mut().poll(context),
        ended => ended,
    })
    .await
}

async fn next<S: Stream + ?Sized>(mut stream: Pin<&mut S>) -> Option<S::Item> {
    poll_fn(|context| stream.as_mut().poll_next(context)).await
}
