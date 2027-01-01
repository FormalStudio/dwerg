//! AccountsService owns these rows. The authorization and drafts belong to one visit.

use std::{
    collections::HashMap,
    future::pending,
    io,
    sync::Arc,
    time::{Duration, Instant},
};

use async_io::Timer;
use async_lock::{Mutex, MutexGuard};
use dwerg_settings::Page;
use dwerg_setup::{Account, AccountKind, Error, NewPassword, Passwd, Users};
use dwerg_setup_ui::user_form::{Input, Mode, PictureChange, UserForm};
use futures_lite::{StreamExt, future::or};
use nd::prelude::*;
use zbus::{Connection, connection::Builder, fdo::DBusProxy, message::Sequence, zvariant::Value};

use super::{Shown, View, prefs};

const ADD: &str = "Add User";
const PROFILE: &str = "Edit Profile";
const CHANGE: &str = "Change Password";
const RESET: &str = "Reset Password";
const REMOVE: &str = "Remove User";

pub(super) fn form_fields(title: &str) -> &'static [&'static str] {
    use dwerg_setup_ui::user_form::{FULL_NAME, OLD, PASSWORD};
    match title {
        ADD | PROFILE => &[FULL_NAME],
        CHANGE => &[OLD],
        RESET => &[PASSWORD],
        _ => &[],
    }
}

const ACCOUNTS: &str = "org.freedesktop.Accounts";
const ADMIN: &str = "org.freedesktop.accounts.user-administration";
const POLKIT: &str = "org.freedesktop.PolicyKit1";
const AUTHORITY: &str = "/org/freedesktop/PolicyKit1/Authority";
const AUTHORITY_INTERFACE: &str = "org.freedesktop.PolicyKit1.Authority";
const STUCK: &str = "Couldn’t finish locking user accounts. You can unlock them again once that works.";
const LATE_UNLOCK: &str = "The system didn’t answer. Unlock to try again.";
const LATE_CHANGE: &str = "The system didn’t answer, so the change may be incomplete. Check the account and try again.";

/// Held by whatever can bring this process an authorization or takes one back. Polkit gives them to the process, so a visit
/// would find what an earlier one, or another window, still gets.
static GRANT: Mutex<Owed> = Mutex::new(Owed { since: None, late: Vec::new(), times: 0 });

/// What was not given back yet, as far as anybody here knows.
struct Owed {
    /// When the last of it can have come. Nothing is owed without it.
    since: Option<Instant>,
    /// Connections with a question that got no answer. Polkit can still allow it for as long as the bus knows their names.
    late: Vec<Connection>,
    /// How often all of it was taken back.
    times: u64,
}

/// How long a service may take. One that never answers would keep [`GRANT`], and nobody could unlock the page again.
#[derive(Clone, Copy, Debug)]
struct Limits {
    /// Where nobody is asked anything.
    answer: Duration,
    /// Where somebody can have to type a password first.
    password: Duration,
    /// How long polkit 126 keeps an authorization, from when it gave it. It has no way to ask for that.
    kept: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self { answer: Duration::from_secs(25), password: Duration::from_secs(300), kept: Duration::from_secs(300) }
    }
}

async fn within<T>(limit: Duration, call: impl Future<Output = Result<T, Error>>) -> Result<T, Error> {
    let late = async {
        Timer::after(limit).await;
        Err(io::Error::from(io::ErrorKind::TimedOut).into())
    };
    or(call, late).await
}

/// Whether what was asked can still be allowed. Any other error is an answer.
fn is_unanswered(error: &Error) -> bool {
    match error {
        Error::System(error) => error.kind() == io::ErrorKind::TimedOut,
        Error::Bus(zbus::Error::MethodError(name, ..)) => matches!(
            name.as_str(),
            "org.freedesktop.DBus.Error.NoReply"
                | "org.freedesktop.DBus.Error.Timeout"
                | "org.freedesktop.DBus.Error.TimedOut"
                | "org.freedesktop.DBus.Error.Disconnected"
        ),
        Error::Bus(_) => true,
        _ => false,
    }
}

/// What this visit may do to users.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Access {
    /// An authorization from before can still be there. It is taken back, and never used.
    #[default]
    Clearing,
    /// It could not be taken back yet.
    Stuck,
    Locked,
    /// This visit asked for it and got it.
    Unlocked,
}

#[derive(Default)]
pub(super) struct People {
    visit: u64,
    limits: Limits,
    /// Where a cleanup connects to, which is the system's bus where nothing is said.
    address: Option<String>,
    /// How often this visit was locked.
    round: u64,
    /// Has the users read again, and locks for a round that is new.
    reload: Option<async_channel::Sender<u64>>,
    bus: Option<Connection>,
    users: Vec<Account>,
    gdm: bool,
    access: Access,
    granted: Sequence,
    lost: Sequence,
    pending: bool,
    missing: bool,
    error: Option<&'static str>,
    target: Option<Account>,
    form: Option<Entity<UserForm>>,
    delete_files: bool,
}

fn own() -> u32 {
    rustix::process::getuid().as_raw()
}

/// Whether this process may change users, and the id of the temporary authorization that lets it.
async fn check(bus: &Connection, asks: bool) -> Result<(bool, Option<String>, Sequence), Error> {
    let name = bus.unique_name().ok_or(Error::NobodyAsks)?;
    let subject = ("system-bus-name", HashMap::from([("name", Value::from(name.as_str()))]));
    let details = HashMap::<&str, &str>::new();
    let body = (subject, ADMIN, details, u32::from(asks), "");
    let reply =
        bus.call_method(Some(POLKIT), AUTHORITY, Some(AUTHORITY_INTERFACE), "CheckAuthorization", &body).await?;
    let (allowed, _, mut details): (bool, bool, HashMap<String, String>) = reply.body().deserialize()?;
    if asks && allowed {
        let names = DBusProxy::new(bus).await?;
        let name = POLKIT.try_into().map_err(zbus::Error::from)?;
        let owner = names.get_name_owner(name).await.map_err(zbus::Error::from)?;
        if reply.header().sender() != Some(&*owner) {
            return Err(Error::Refused);
        }
    }
    Ok((allowed, details.remove("polkit.temporary_authorization_id"), reply.recv_position()))
}

async fn unlock(bus: &Connection) -> Result<Sequence, Error> {
    let (allowed, _, granted) = check(bus, true).await?;
    if allowed { Ok(granted) } else { Err(Error::Refused) }
}

/// The id is asked for here because AccountsService replaces an authorization that ran out, under another id.
/// `RevokeTemporaryAuthorizations` takes only a whole session as its subject.
async fn lock(bus: &Connection) -> Result<(), Error> {
    if let (_, Some(id), _) = check(bus, false).await? {
        let method = "RevokeTemporaryAuthorizationById";
        bus.call_method(Some(POLKIT), AUTHORITY, Some(AUTHORITY_INTERFACE), method, &id).await?;
    }
    Ok(())
}

/// Until the bus no longer knows the name of a connection.
async fn gone(bus: &Connection, late: &Connection) -> Result<(), Error> {
    // A bus that was started again gives the same names to others.
    let Some(name) = late.unique_name().filter(|_| late.server_guid() == bus.server_guid()) else { return Ok(()) };
    let names = DBusProxy::new(bus).await?;
    let mut owners = names.receive_name_owner_changed_with_args(&[(0, name.as_str())]).await?;
    if names.name_has_owner(name.into()).await.map_err(zbus::Error::from)? && owners.next().await.is_none() {
        return Err(zbus::Error::InputOutput(Arc::new(io::ErrorKind::ConnectionAborted.into())).into());
    }
    Ok(())
}

/// Takes back all that is owed, whoever left it. Polkit looks up the process of a name as it gives an authorization, so one
/// that it still gives to a name that is gone is of no use to this process. One from before is there once it answers `lock`.
async fn settle(bus: &Connection, owed: &mut Owed) -> Result<(), Error> {
    while let Some(late) = owed.late.last() {
        let close = async {
            let _ = late.clone().close().await;
            pending().await
        };
        or(gone(bus, late), close).await?;
        owed.late.pop();
        owed.since = Some(Instant::now());
    }
    lock(bus).await?;
    owed.since = None;
    owed.times += 1;
    Ok(())
}

/// What a visit leaves behind, which is taken back whether or not there is another one.
struct Left {
    bus: Connection,
    address: Option<String>,
    limits: Limits,
    /// A question on this connection got no answer.
    is_late: bool,
}

impl Left {
    /// Tries until it is confirmed that nothing is left. A visit that comes meanwhile gets its turn between two tries, and one
    /// that confirms it ends this. What that visit leaves is for its own cleanup, with its own limits.
    async fn give_back(mut self, mut grant: MutexGuard<'static, Owed>) -> Result<(), Error> {
        grant.since = Some(Instant::now());
        if self.is_late {
            grant.late.push(self.bus.clone());
        }
        let times = grant.times;
        let Limits { answer, kept, .. } = self.limits;
        let mut wait = Duration::from_secs(1);
        loop {
            let settled = async {
                if self.is_late || self.bus.is_closed() {
                    self.bus = match &self.address {
                        Some(address) => Builder::address(&**address)?.build().await?,
                        None => Connection::system().await?,
                    };
                    self.is_late = false;
                }
                settle(&self.bus, &mut grant).await
            };
            let Err(error) = within(answer, settled).await else { return Ok(()) };
            // The last try comes once all of it has run out.
            let rest =
                grant.since.map_or(Duration::ZERO, |since| (since + kept).saturating_duration_since(Instant::now()));
            drop(grant);
            if rest.is_zero() {
                return Err(error);
            }
            tracing::warn!("the authorization to change users is not given back yet: {error}");
            Timer::after(wait.min(rest)).await;
            wait = (wait * 2).min(Duration::from_secs(30));
            grant = GRANT.lock().await;
            if grant.times != times {
                return Ok(());
            }
        }
    }

    fn spawn(self, grant: MutexGuard<'static, Owed>) {
        nd::system::spawn(self.give_back(grant), Self::ended);
    }

    /// For when somebody else has the grant now, who takes back what it finds unless that fails.
    fn spawn_later(self) {
        let given = async move {
            let grant = GRANT.lock().await;
            if grant.since.is_some() { self.give_back(grant).await } else { Ok(()) }
        };
        nd::system::spawn(given, Self::ended);
    }

    fn ended(result: Result<(), Error>, _: &mut App) {
        if let Err(error) = result {
            tracing::warn!("nobody confirmed that the authorization to change users is given back: {error}");
        }
    }
}

async fn gdm(bus: &Connection) -> bool {
    let Ok(reply) = bus
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "NameHasOwner",
            &"org.gnome.DisplayManager",
        )
        .await
    else {
        return false;
    };
    reply.body().deserialize().unwrap_or(false)
}

enum Change {
    Unlock,
    Kind(AccountKind),
    Automatic(bool),
    Remove(bool),
    Form(Input),
}

enum Saved {
    Done,
    Unlocked(Sequence),
    WithoutPicture,
    Unread,
    Gone,
}

impl Change {
    fn allowed(&self, user: Option<&Account>, unlocked: bool, gdm: bool) -> bool {
        let mine = user.is_some_and(|user| user.id == own());
        match self {
            Self::Unlock => !unlocked,
            Self::Form(Input::ChangePassword { .. }) => mine,
            Self::Form(Input::Profile { .. }) => mine || unlocked,
            Self::Form(Input::Add(..)) | Self::Kind(_) => unlocked,
            Self::Automatic(_) => unlocked && gdm && mine,
            Self::Remove(_) | Self::Form(Input::ResetPassword(_)) => unlocked && !mine,
        }
    }

    async fn save(self, bus: &Connection, target: Option<Account>) -> Result<Saved, Error> {
        let users = Users::new(bus);
        match self {
            Self::Unlock => unlock(bus).await.map(Saved::Unlocked),
            Self::Form(Input::Add(new, picture)) => {
                let added = match users.add(&new).await {
                    Err(Error::Unread) => return Ok(Saved::Unread),
                    result => result?,
                };
                if let Some(picture) = picture
                    && users.set_avatar(added.id, Some(&picture)).await.is_err()
                {
                    return Ok(Saved::WithoutPicture);
                }
                Ok(Saved::Done)
            }
            change => {
                let target = target.ok_or(Error::Refused)?;
                let id = target.id;
                // A user number can be taken again while the confirmation is on screen.
                if !users.list().await?.iter().any(|a| a.id == id && a.login == target.login) {
                    return Ok(Saved::Gone);
                }
                match change {
                    Self::Kind(kind) => users.set_kind(id, kind).await?,
                    Self::Automatic(on) => users.set_logs_in_by_itself(id, on).await?,
                    Self::Remove(files) => users.remove(id, files).await?,
                    Self::Form(Input::ChangePassword { old, new }) => Passwd::default().change(&old, &new)?,
                    Self::Form(Input::ResetPassword(new)) => users.set_password(id, &NewPassword::Set(new)).await?,
                    Self::Form(Input::Profile { name, picture }) => {
                        if name != target.name {
                            users.set_name(id, &name).await?;
                        }
                        match picture {
                            PictureChange::Keep => {}
                            PictureChange::Initials => users.set_avatar(id, None).await?,
                            PictureChange::Set(picture) => users.set_avatar(id, Some(&picture)).await?,
                        }
                    }
                    Self::Unlock | Self::Form(Input::Add(..)) => unreachable!(),
                }
                Ok(Saved::Done)
            }
        }
    }
}

fn message(error: Error) -> &'static str {
    match error {
        Error::LastAdministrator => "At least one user must be an administrator.",
        Error::LoggedIn => "This user needs to log out before you can remove their account.",
        Error::NameTaken => "That user name is taken. Choose another.",
        Error::WrongPassword => "The current password is incorrect. Try again.",
        Error::NotTaken(_) => "The system didn’t accept that password. Try a different one.",
        Error::Refused => "Permission denied. Unlock to try again.",
        Error::NobodyAsks => "No authentication agent is available.",
        Error::Missing(service) if service.ends_with("login1") => "The login service isn’t answering. Try again.",
        Error::Missing(_) => "Couldn’t load user accounts.",
        _ => "Couldn’t save the change. Try again.",
    }
}

struct Snapshot {
    bus: Connection,
    users: Vec<Account>,
    gdm: bool,
    round: u64,
    access: Access,
    /// Polkit has ended since the last one, and forgot what it allowed.
    forgot: Sequence,
}

async fn watch(
    bus: Connection,
    limit: Duration,
    reload: async_channel::Receiver<u64>,
    send: async_channel::Sender<Snapshot>,
) -> Result<(), Error> {
    let names = DBusProxy::new(&bus).await?;
    let mut owners = names.receive_name_owner_changed_with_args(&[(0, ACCOUNTS)]).await?;
    let mut authorities = names.receive_name_owner_changed_with_args(&[(0, POLKIT)]).await?;
    let service = Users::new(&bus);
    let mut changes = service.changes().await?;
    // Whoever has the name next does not have to answer a call that is on its way, so this is not only heard between calls.
    let lost = async {
        while let Some(change) = owners.next().await {
            // The first call can start the service, and then nobody had the name before.
            if !change.args().is_ok_and(|args| args.old_owner().is_none()) {
                break;
            }
        }
        Ok(())
    };
    let follow = async {
        let (mut round, mut locked) = (0, None);
        let mut forgot = Sequence::default();
        let mut wait = Duration::from_secs(1);
        loop {
            let mut access = Access::Locked;
            if locked != Some(round) {
                access = Access::Clearing;
                if let Some(mut grant) = GRANT.try_lock() {
                    grant.since.get_or_insert_with(Instant::now);
                    match within(limit, settle(&bus, &mut grant)).await {
                        Ok(()) => {
                            (access, locked, wait) = (Access::Locked, Some(round), Duration::from_secs(1));
                        }
                        Err(error) => {
                            access = Access::Stuck;
                            tracing::warn!("an authorization to change users can be left: {error}");
                        }
                    }
                }
            }
            let users = within(limit, service.list()).await?;
            let gdm = gdm(&bus).await;
            let snapshot =
                Snapshot { users, gdm, round, access, bus: bus.clone(), forgot: std::mem::take(&mut forgot) };
            if send.send(snapshot).await.is_err() {
                break;
            }
            let signal = async { changes.next().await.is_some_and(|event| event.is_ok()) };
            let ended = async {
                while let Some(change) = authorities.next().await {
                    if change.args().is_ok_and(|args| args.old_owner().is_some()) {
                        forgot = change.message().recv_position();
                        return true;
                    }
                }
                false
            };
            let asked = async {
                let Ok(asked) = reload.recv().await else { return false };
                round = asked;
                true
            };
            let retry = async {
                match access {
                    Access::Clearing => drop(GRANT.lock().await),
                    Access::Stuck => {
                        Timer::after(wait).await;
                        wait = (wait * 2).min(Duration::from_secs(30));
                    }
                    Access::Locked | Access::Unlocked => pending().await,
                }
                true
            };
            if !or(or(signal, ended), or(asked, retry)).await {
                break;
            }
        }
        Ok(())
    };
    or(lost, follow).await
}

fn receive(view: WeakEntity<View>, visit: u64, snapshots: async_channel::Receiver<Snapshot>) {
    nd::system::spawn(async move { (snapshots.recv().await, snapshots) }, move |(result, snapshots), cx| {
        let _ = view.update(cx, |this, cx| {
            let state = &mut this.people;
            if state.visit != visit {
                return;
            }
            if let Ok(snapshot) = result {
                if state.round == snapshot.round && !state.unlocked() {
                    state.access = snapshot.access;
                }
                state.bus = Some(snapshot.bus);
                state.users = snapshot.users;
                state.gdm = snapshot.gdm;
                if let Some(form) = &state.form {
                    form.update(cx, |form, cx| form.accounts(&state.users, cx));
                }
                receive(cx.weak_entity(), visit, snapshots);
                // Both positions belong to this visit’s connection, even if the account list was delayed.
                state.lost = state.lost.max(snapshot.forgot);
                if state.lost > state.granted && state.unlocked() {
                    this.lock_users(cx);
                    let is_own = this.people.target.as_ref().is_some_and(|user| user.id == own());
                    if matches!(this.shown, Shown::User(_)) && !is_own {
                        this.leave_editor(cx);
                        this.shown = Shown::Page(Page::Users.id());
                    }
                }
            } else {
                state.missing = true;
                state.end();
                this.leave_editor(cx);
                this.shown = Shown::Page(Page::Users.id());
            }
            cx.notify();
        });
    });
}

impl People {
    fn grant(&mut self, granted: Sequence) {
        self.granted = granted;
        if granted > self.lost {
            self.access = Access::Unlocked;
        }
    }

    fn unlocked(&self) -> bool {
        self.access == Access::Unlocked
    }

    fn left(&self, bus: Connection, is_late: bool) -> Left {
        Left { bus, address: self.address.clone(), limits: self.limits, is_late }
    }

    /// Nothing of this visit but its number.
    fn anew(&self) -> Self {
        Self { visit: self.visit, limits: self.limits, address: self.address.clone(), ..Self::default() }
    }

    fn give_back(&self) {
        if self.access == Access::Locked {
            return;
        }
        let Some(bus) = &self.bus else { return };
        let left = self.left(bus.clone(), false);
        match GRANT.try_lock() {
            Some(grant) => left.spawn(grant),
            None => left.spawn_later(),
        }
    }

    /// An answer that is still to come belongs to a visit that is over, and what it allows is given back.
    fn end(&mut self) {
        self.give_back();
        self.visit += 1;
        self.pending = false;
        self.bus = None;
        self.access = Access::Clearing;
    }
}

impl View {
    pub(super) fn visit_users(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.people.reload.is_some() == visible {
            return;
        }
        self.people.end();
        self.leave_editor(cx);
        self.people = self.people.anew();
        if !visible {
            if matches!(self.shown, Shown::User(_)) {
                self.shown = Shown::Page(Page::Users.id());
            }
            return;
        }
        self.follow_users(Connection::system(), cx);
    }

    fn follow_users(
        &mut self,
        bus: impl Future<Output = zbus::Result<Connection>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let (send, snapshots) = async_channel::bounded(1);
        let (refresh, reload) = async_channel::unbounded();
        self.people.reload = Some(refresh);
        let limit = self.people.limits.answer;
        nd::system::spawn(async move { watch(bus.await?, limit, reload, send).await }, |_, _| {});
        receive(cx.weak_entity(), self.people.visit, snapshots);
    }

    /// Nothing can be changed from here on, also when polkit keeps the authorization.
    fn lock_users(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.people;
        if !state.unlocked() {
            return;
        }
        state.access = Access::Clearing;
        state.round += 1;
        if let Some(reload) = &state.reload {
            let _ = reload.try_send(state.round);
        }
        cx.notify();
    }

    /// For a window that was asked to close. One that does ends the visit here, since whoever opened it can keep the view.
    pub(super) fn close_users(&mut self, stays: bool, cx: &mut Context<Self>) {
        if !stays {
            return self.visit_users(false, cx);
        }
        self.people.give_back();
        self.lock_users(cx);
    }

    pub(super) fn leave_editor(&mut self, cx: &mut App) {
        if let Some(form) = self.people.form.take() {
            form.update(cx, UserForm::close);
        }
        self.people.target = None;
        self.people.delete_files = false;
        self.people.error = None;
    }

    fn edit_user(&mut self, title: &'static str, id: Option<u32>, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.people.users.iter().find(|a| Some(a.id) == id).cloned();
        if self.people.pending || self.is_locked(cx) || (!self.people.unlocked() && id != Some(own())) {
            return;
        }
        let form = match (title, &target) {
            (ADD, None) => Some(UserForm::add(&self.people.users, cx)),
            (PROFILE, Some(account)) => Some(UserForm::edit(Mode::Profile, account, cx)),
            (CHANGE, Some(account)) => Some(UserForm::edit(Mode::ChangePassword, account, cx)),
            (RESET, Some(account)) => Some(UserForm::edit(Mode::ResetPassword, account, cx)),
            (REMOVE, Some(_)) => None,
            _ => return,
        };
        self.show(Shown::User(title), window, cx);
        if let Some(form) = &form {
            cx.observe(form, |_, _, cx| cx.notify()).detach();
        }
        self.people.form = form;
        self.people.target = target;
        self.people.error = None;
        cx.notify();
    }

    fn save_user(&mut self, change: Change, target: Option<Account>, cx: &mut Context<Self>) {
        if self.is_locked(cx) {
            return;
        }
        let state = &mut self.people;
        let Some(bus) = state.bus.clone() else { return };
        if state.pending || !change.allowed(target.as_ref(), state.unlocked(), state.gdm) {
            return;
        }
        // Polkit asks for the password again where an authorization ran out, so each of these can bring one.
        let is_admin = matches!(change, Change::Unlock) || !change.allowed(target.as_ref(), false, state.gdm);
        let grant = if is_admin { GRANT.try_lock() } else { None };
        let unlocks = matches!(change, Change::Unlock);
        let is_waiting = unlocks && state.access != Access::Locked;
        if is_waiting || (is_admin && grant.is_none()) {
            return;
        }
        state.pending = true;
        state.error = None;
        let visit = state.visit;
        let editor = matches!(self.shown, Shown::User(_));
        let weak = cx.weak_entity();
        let (mut left, limit) = (state.left(bus.clone(), false), state.limits.password);
        let saved = async move { within(limit, change.save(&bus, target)).await };
        nd::system::spawn(saved, move |result, cx| {
            let is_late = result.as_ref().is_err_and(is_unanswered);
            let is_kept = weak.update(cx, |this, cx| {
                if this.people.visit != visit {
                    return false;
                }
                this.people.pending = false;
                if let Some(sender) = &this.people.reload {
                    let _ = sender.try_send(this.people.round);
                }
                match result {
                    Ok(Saved::Unlocked(granted)) => this.people.grant(granted),
                    Ok(saved) => {
                        if editor {
                            this.leave_editor(cx);
                            this.shown = Shown::Page(Page::Users.id());
                        }
                        this.people.error = match saved {
                            Saved::WithoutPicture => {
                                Some("The account was created. Edit the profile to try the picture again.")
                            }
                            Saved::Unread => Some("The account was created but couldn’t be loaded."),
                            Saved::Gone => Some("That account has changed or was removed. Select it again."),
                            _ => None,
                        };
                    }
                    Err(_) if is_late => {
                        // On another connection, since this one is closed for its question.
                        this.visit_users(false, cx);
                        this.visit_users(true, cx);
                        this.people.error = Some(if unlocks { LATE_UNLOCK } else { LATE_CHANGE });
                    }
                    Err(error) => {
                        if matches!(error, Error::Refused) {
                            this.lock_users(cx);
                            this.leave_editor(cx);
                            this.shown = Shown::Page(Page::Users.id());
                        }
                        this.people.error = Some(message(error));
                    }
                }
                cx.notify();
                true
            });
            left.is_late = is_late;
            match grant {
                // Not before the page has its next visit, since the late connection ends here. A password can also be typed
                // after its page was left.
                Some(grant) if is_late || !is_kept.unwrap_or(false) => left.spawn(grant),
                None if is_late => nd::system::spawn(left.bus.close(), |_, _| {}),
                _ => {}
            }
        });
        cx.notify();
    }

    pub(super) fn user_buttons(&self, cx: &Context<Self>) -> Vec<Button> {
        let state = &self.people;
        if state.bus.is_none() {
            return vec![];
        }
        let busy = state.pending || self.is_locked(cx);
        if let Shown::User(title) = self.shown {
            let disabled = busy || state.form.as_ref().is_some_and(|form| !form.read(cx).valid(cx));
            let (action, style) = match title {
                REMOVE => ("Remove", ButtonVariant::Destructive),
                ADD => ("Add", ButtonVariant::Accent),
                _ => ("Save", ButtonVariant::Accent),
            };
            let save = button("save-user", action).variant(style).disabled(disabled).tab_stop(!disabled).on_click(
                cx.listener(|this, _, _, cx| {
                    let change = if let Some(form) = &this.people.form {
                        let Some(input) = form.read(cx).input(cx) else { return };
                        Change::Form(input)
                    } else if this.shown == Shown::User(REMOVE) {
                        Change::Remove(this.people.delete_files)
                    } else {
                        return;
                    };
                    this.save_user(change, this.people.target.clone(), cx);
                }),
            );
            if title == REMOVE {
                let cancel = button("cancel-remove", "Cancel")
                    .tab_stop(!busy)
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| this.finish_page(window, cx)));
                return vec![cancel, save];
            }
            return vec![save];
        }
        let busy = busy || matches!(state.access, Access::Clearing | Access::Stuck);
        let title = if state.unlocked() { "Lock" } else { "Unlock…" };
        let unlock = button("unlock-users", title)
            .tab_stop(!busy)
            .disabled(busy)
            .icon(Icon::symbolic("changes-prevent-symbolic", Icon::Lock))
            .on_click(cx.listener(|this, _, _, cx| {
                if this.people.unlocked() {
                    this.people.error = None;
                    this.lock_users(cx);
                } else {
                    this.save_user(Change::Unlock, None, cx);
                }
            }));
        vec![unlock]
    }

    fn user_row(&self, title: &'static str, account: Option<&Account>, cx: &Context<Self>) -> AnyElement {
        let id = account.map(|a| a.id);
        let key = format!("user-{}-{}", id.unwrap_or_default(), title.replace(' ', "-").to_lowercase());
        let disabled = self.people.pending || self.is_locked(cx) || (!self.people.unlocked() && id != Some(own()));
        let weak = cx.weak_entity();
        let open = move |window: &mut Window, cx: &mut App| {
            if !disabled {
                let _ = weak.update(cx, |this, cx| this.edit_user(title, id, window, cx));
            }
        };
        let click = open.clone();
        let icon = match title {
            ADD => Icon::symbolic("list-add-symbolic", Icon::Plus),
            PROFILE => Icon::symbolic("document-edit-symbolic", Icon::SquarePen),
            REMOVE => Icon::symbolic("user-trash-symbolic", Icon::Trash),
            _ => Icon::symbolic("go-next-symbolic", Icon::ChevronRight),
        };
        let control = icon_button(key.clone(), icon)
            .tooltip(title)
            .disabled(disabled)
            .tab_stop(!disabled)
            .on_click(move |_, window, cx| click(window, cx));
        let row = if let (PROFILE, Some(account)) = (title, account) {
            let mut person = Person::new(account.shown_name().to_owned());
            person.image = account.avatar.as_ref().map(ImageSource::file);
            let face = avatar(person, 48.).id(format!("user-face-{}", account.id));
            prefs::row(format!("{key}-row"), account.shown_name().to_owned())
                .before(Some(face.into_any_element()))
                .subtitle(account.login.clone())
        } else {
            prefs::row(format!("{key}-row"), format!("{title}…"))
        };
        let row = row.control(control).dimmed(disabled && title != PROFILE);
        if disabled { row.build(cx) } else { row.on_press(open).build(cx) }
    }

    fn user_rows(&self, user: &Account, cx: &Context<Self>) -> Vec<AnyElement> {
        let mine = user.id == own();
        let state = &self.people;
        let locked = self.is_locked(cx) || state.pending || !state.unlocked();
        let id = user.id;
        let mut rows = vec![self.user_row(PROFILE, Some(user), cx)];
        let kind = select(format!("user-{id}-kind"), ["Standard", "Administrator"])
            .label("Account Type")
            .selected(usize::from(user.kind == AccountKind::Administrator))
            .tab_stop(!locked)
            .disabled(locked)
            .on_change(cx.listener(move |this, event: &SelectChanged, _, cx| {
                let target = this.people.users.iter().find(|a| a.id == id).cloned();
                let kind = if event.index == 0 { AccountKind::Standard } else { AccountKind::Administrator };
                this.save_user(Change::Kind(kind), target, cx);
            }));
        rows.push(prefs::row(format!("kind-{id}"), "Account Type").control(kind).dimmed(locked).build(cx));
        rows.push(self.user_row(if mine { CHANGE } else { RESET }, Some(user), cx));
        if mine {
            if state.gdm {
                let automatic = switch("automatic-login")
                    .label("Automatic Login")
                    .checked(user.logs_in_by_itself)
                    .disabled(locked)
                    .tab_stop(!locked)
                    .on_toggle(cx.listener(move |this, toggle: &Toggled, _, cx| {
                        let target = this.people.users.iter().find(|a| a.id == id).cloned();
                        this.save_user(Change::Automatic(toggle.checked), target, cx);
                    }));
                rows.push(
                    prefs::row("automatic-login-row".into(), "Automatic Login")
                        .dimmed(locked)
                        .control(automatic)
                        .build(cx),
                );
            }
            if self.model.read(cx).reader().is_some() {
                let title = super::title(Page::Fingerprint, self.model.read(cx));
                let open = icon_button("user-fingerprints", Icon::symbolic("go-next-symbolic", Icon::ChevronRight))
                    .tab_stop(true)
                    .tooltip(title)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.show(Shown::Page(Page::Fingerprint.id()), window, cx);
                    }));
                rows.push(prefs::row("user-fingerprints-row".into(), title).control(open).build(cx));
            }
        } else {
            rows.push(self.user_row(REMOVE, Some(user), cx));
        }
        rows
    }

    pub(super) fn users_page(&self, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let state = &self.people;
        let mut groups = Vec::new();
        if let Some(error) = state.error {
            groups.push(label(error).tone(LabelTone::Danger).into_any_element());
        }
        if state.access == Access::Stuck {
            groups.push(text(STUCK).id("users-stuck").into_any_element());
        }
        if state.missing {
            let retry = button("retry-users", "Try Again").focusable().on_click(cx.listener(|this, _, _, cx| {
                this.visit_users(false, cx);
                this.visit_users(true, cx);
                cx.notify();
            }));
            let row = prefs::row("accounts-missing".into(), "Couldn’t load user accounts").control(retry).build(cx);
            groups.push(prefs::group(None).rows([row]).build(cx));
        } else if state.bus.is_none() {
            groups.push(text("Loading users…").into_any_element());
        } else if let Some(form) = &state.form {
            let disabled = state.pending || self.is_locked(cx);
            if let (Shown::User(RESET | CHANGE), Some(user)) = (&self.shown, &state.target) {
                let title = format!("{} ({})", user.shown_name(), user.login);
                groups.push(text(title).font_weight(FontWeight::BOLD).into_any_element());
            }
            groups.push(form.update(cx, |form, cx| form.view(disabled, cx)));
        } else if let (Shown::User(REMOVE), Some(user)) = (&self.shown, &state.target) {
            let title = format!("Remove {} ({})?", user.shown_name(), user.login);
            let disabled = state.pending || self.is_locked(cx);
            let files = select("user-files", ["Keep Files", "Delete Files"])
                .selected(usize::from(state.delete_files))
                .label("Home Folder")
                .tab_stop(!disabled)
                .disabled(disabled)
                .on_change(cx.listener(|this, event: &SelectChanged, _, cx| {
                    this.people.delete_files = event.index == 1;
                    cx.notify();
                }));
            let note = if state.delete_files {
                "Their home folder and all its files will be permanently deleted."
            } else {
                "Their files will stay in their home folder."
            };
            let row = prefs::row("home-folder".into(), "Home Folder").help([note.to_owned()]).control(files).build(cx);
            groups.push(prefs::group(Some(title.into())).rows([row]).build(cx));
        } else {
            if let Some(user) = state.users.iter().find(|a| a.id == own()) {
                groups.push(prefs::group(Some("Your Account".into())).rows(self.user_rows(user, cx)).build(cx));
            }
            let mut others = state.users.iter().filter(|a| a.id != own()).peekable();
            let title = Some("Other Users".into());
            if others.peek().is_none() {
                let empty = prefs::row("no-other-users".into(), "No other users").build(cx);
                groups.push(prefs::group(title).rows([empty, self.user_row(ADD, None, cx)]).build(cx));
            } else {
                for (i, user) in others.enumerate() {
                    let heading = (i == 0).then(|| "Other Users".into());
                    groups.push(prefs::group(heading).rows(self.user_rows(user, cx)).build(cx));
                }
                groups.push(prefs::group(None).rows([self.user_row(ADD, None, cx)]).build(cx));
            }
        }
        prefs::page(format!("{:?}", self.shown), narrow, groups)
    }
}

#[cfg(test)]
#[path = "../tests/accounts/mod.rs"]
mod accounts;
#[cfg(test)]
use super::daemon;
#[cfg(test)]
#[path = "../../../crates/dwerg-setup/tests/logind/mod.rs"]
#[allow(dead_code, clippy::unwrap_used, reason = "nobody is logged in here, and a missing bus ends the test")]
mod logind;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a missing bus or control ends the test")]

    use super::{
        accounts::{Call, OTHER, Relay},
        *,
    };
    use crate::cider::Kept;
    use async_io::block_on;
    use dwerg_setup::{NewAccount, Secret};
    use dwerg_setup_ui::user_form;
    use nd::test::{TestApp, by_test_id, click};
    use nd_ui::WindowId;
    use rustix::process::{DumpableBehavior, dumpable_behavior};
    use std::{fs::File, panic::Location, sync::mpsc::Receiver, thread::sleep};
    use zbus::fdo::RequestNameFlags;

    #[nd::test]
    fn missing_accounts_explains_what_failed_and_offers_retry(cx: &mut TestApp) {
        let dir = tempfile::tempdir().unwrap();
        let (model, _news) = crate::Model::open(&dir.path().join("settings.toml"), None);
        let model = cx.new(|_| model);
        let window = crate::open(cx, model, Page::Users);
        cx.run_until_idle();
        window.root().update(cx, |this, cx| {
            this.people.missing = true;
            cx.notify();
        });
        cx.run_until_idle();
        let id = window.id();
        let row = by_test_id(cx, id, "accounts-missing").unwrap();
        assert_eq!(row.name, "Couldn’t load user accounts");
        assert_eq!(message(Error::Missing(ACCOUNTS)), format!("{}.", row.name));
        let retry = by_test_id(cx, id, "retry-users").unwrap();
        assert_eq!(retry.name, "Try Again");
        assert!(cx.focus_order(id).contains(&retry.id));
    }

    #[test]
    fn one_authorization_and_the_account_operations_use_the_system_bus() {
        let daemon = daemon::Bus::start();
        block_on(async {
            let (_service, calls) = accounts::start(daemon.address(), 3).await;
            let _logind = logind::Logind::default().on(daemon.address()).await;
            let bus = daemon.connect().await;
            assert!(gdm(&bus).await);
            let all = Users::new(&bus).list().await.unwrap();
            let mine = all.iter().find(|a| a.id == own()).cloned();
            let other = all.iter().find(|a| a.id == OTHER).cloned();
            assert!(!Change::Automatic(true).allowed(mine.as_ref(), true, false));
            assert!(!Change::Remove(true).allowed(mine.as_ref(), true, true));
            assert!(!Change::Remove(false).allowed(other.as_ref(), false, true));
            assert!(matches!(Change::Unlock.save(&bus, None).await.unwrap(), Saved::Unlocked(_)));
            Change::Automatic(true).save(&bus, mine.clone()).await.unwrap();
            let name = Input::Profile { name: "Lina Ramos".into(), picture: PictureChange::Keep };
            Change::Form(name).save(&bus, mine).await.unwrap();
            Change::Kind(AccountKind::Administrator).save(&bus, other.clone()).await.unwrap();
            let password = || Secret::from("mango violet planet 319".to_owned());
            Change::Form(Input::ResetPassword(password())).save(&bus, other.clone()).await.unwrap();
            let new = NewAccount {
                login: "mira".into(),
                name: "Mira Ruiz".into(),
                kind: AccountKind::Standard,
                password: NewPassword::Set(password()),
                logs_in_by_itself: false,
            };
            Change::Form(Input::Add(new, None)).save(&bus, None).await.unwrap();
            Change::Remove(false).save(&bus, other.clone()).await.unwrap();
            Change::Remove(true).save(&bus, other).await.unwrap();
            let actions: Vec<_> = calls.try_iter().filter(|call| *call != Call::Read).collect();
            assert_eq!(
                actions,
                [
                    Call::Unlock,
                    Call::Automatic(own(), true),
                    Call::Name(own(), "Lina Ramos".into()),
                    Call::Kind(OTHER, 1),
                    Call::Password(OTHER),
                    Call::Create("mira".into(), "Mira Ruiz".into(), 0),
                    Call::Password(OTHER + 2),
                    Call::Delete(OTHER.into(), false),
                    Call::Delete(OTHER.into(), true)
                ]
            );
        });
    }

    #[nd::test]
    fn only_a_visit_is_unlocked_and_only_your_password_needs_the_old_one(cx: &mut TestApp) {
        let daemon = daemon::Bus::start();
        let (_service, _calls) = block_on(accounts::start(daemon.address(), 3));
        let bus = block_on(daemon.connect());
        let users = block_on(Users::new(&bus).list()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (model, _news) = crate::Model::open(&dir.path().join("settings.toml"), None);
        let model = cx.new(|_| model);
        let window = crate::open(cx, model, Page::Users);
        cx.run_until_idle();
        let root = window.root();
        root.update(cx, |this, cx| {
            assert!(this.people.reload.is_some());
            // Ignore the system bus watcher when the chooser pumps completions for this test bus.
            this.people.visit += 1;
            this.people.bus = Some(bus);
            this.people.users = users;
            cx.notify();
        });
        cx.run_until_idle();
        let id = window.id();
        let has = |cx: &TestApp, key: &str| cx.node_with_id(id, key).is_some();
        assert!(!has(cx, "automatic-login"));
        assert!(has(cx, "unlock-users"));
        let hit = |cx: &mut TestApp, key: &str| {
            click(cx, id, key);
            cx.run_until_idle();
        };
        let is_private = || dumpable_behavior().unwrap() == DumpableBehavior::NotDumpable;
        hit(cx, &format!("user-{}-edit-profile", own()));
        assert!(has(cx, "user-picture") && is_private());
        hit(cx, "back");
        hit(cx, &format!("user-{}-change-password", own()));
        assert!(has(cx, user_form::OLD) && is_private());
        hit(cx, "back");
        root.update(cx, |this, cx| {
            this.people.gdm = true;
            this.people.access = Access::Unlocked;
            cx.notify();
        });
        cx.run_until_idle();
        assert!(has(cx, "automatic-login"));
        hit(cx, &format!("user-{OTHER}-reset-password"));
        assert!(has(cx, user_form::PASSWORD) && !has(cx, user_form::OLD));
        hit(cx, "back");
        hit(cx, &format!("user-{OTHER}-remove-user"));
        assert!(has(cx, "user-files"));
        assert!(!root.read(cx).people.delete_files);
        hit(cx, "cancel-remove");
        hit(cx, "user-0-add-user");
        assert!(has(cx, user_form::FULL_NAME) && is_private());
        let field = cx.node_with_id(id, user_form::PASSWORD).unwrap().0;
        cx.emit(field, TextChanged { text: "draft".into() });
        cx.run_until_idle();
        chooser_failure(cx, id);
        root.update(cx, |this, cx| this.open("privacy", cx));
        cx.run_until_idle();
        assert!(!root.read(cx).people.unlocked() && root.read(cx).people.form.is_none());
    }

    #[nd::test]
    fn leaving_during_a_password_save_clears_the_form_and_keeps_settings_private(cx: &mut TestApp) {
        let daemon = daemon::Bus::start();
        let (service, calls) = block_on(accounts::start(daemon.address(), 3));
        let bus = block_on(daemon.connect());
        let users = block_on(Users::new(&bus).list()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (model, _news) = crate::Model::open(&dir.path().join("settings.toml"), None);
        let model = cx.new(|_| model);
        let window = crate::open(cx, model, Page::Users);
        let (id, root) = (window.id(), window.root());
        cx.run_until_idle();
        cleans_on(cx, root, &daemon);
        root.update(cx, |this, cx| {
            this.people.visit += 1;
            this.people.bus = Some(bus);
            this.people.users = users;
            this.people.access = Access::Unlocked;
            cx.notify();
        });
        cx.run_until_idle();
        click(cx, id, &format!("user-{OTHER}-reset-password"));
        cx.run_until_idle();
        let form = root.read(cx).people.form.clone().unwrap();
        for field in [user_form::PASSWORD, "user-confirm"] {
            let node = cx.node_with_id(id, field).unwrap().0;
            cx.emit(node, TextChanged { text: "draft".into() });
        }
        assert!(form.read(cx).valid(cx));
        let accounts = block_on(service.object_server().interface::<_, accounts::Accounts>(accounts::PATH)).unwrap();
        let (start, started) = async_channel::bounded(1);
        let (release, wait) = async_channel::bounded::<()>(1);
        block_on(accounts.get_mut()).waits = Some(Box::pin(async move {
            start.send(()).await.unwrap();
            wait.recv().await.unwrap();
        }));
        click(cx, id, "save-user");
        assert!(root.read(cx).people.pending);
        started.recv_blocking().unwrap();
        root.update(cx, |this, cx| this.open("privacy", cx));
        cx.run_until_idle();
        assert!(root.read(cx).people.form.is_none());
        assert_eq!(dumpable_behavior().unwrap(), DumpableBehavior::NotDumpable);
        assert!(form.read(cx).input(cx).is_none());
        release.send_blocking(()).unwrap();
        next(cx, &calls, &Call::Password(OTHER));
    }

    #[test]
    fn a_grant_delivered_after_a_newer_owner_loss_does_not_unlock() {
        block_on(async {
            let daemon = daemon::Bus::start();
            let (service, _calls) = accounts::start(daemon.address(), 3).await;
            let bus = daemon.connect().await;
            let names = DBusProxy::new(&bus).await.unwrap();
            let mut changes = names.receive_name_owner_changed_with_args(&[(0, POLKIT)]).await.unwrap();
            let granted = unlock(&bus).await.unwrap();
            service.release_name(POLKIT).await.unwrap();
            let lost = changes.next().await.unwrap().message().recv_position();
            assert!(lost > granted);
            let mut people = People { lost, access: Access::Locked, ..People::default() };
            people.grant(granted);
            assert!(!people.unlocked());
        });
    }

    #[test]
    fn a_reply_from_the_replaced_authority_is_refused() {
        block_on(async {
            let daemon = daemon::Bus::start();
            let (service, _calls) = accounts::start(daemon.address(), 3).await;
            let bus = daemon.connect().await;
            let replacement = daemon.connect().await;
            let authority = service.object_server().interface::<_, accounts::Authority>(AUTHORITY).await.unwrap();
            let (start, started) = async_channel::bounded(1);
            let (release, wait) = async_channel::bounded::<()>(1);
            authority.get().await.set(|state| {
                state.password = Some(Box::pin(async move {
                    start.send(()).await.unwrap();
                    wait.recv().await.unwrap();
                }));
            });
            let replace = async {
                started.recv().await.unwrap();
                service.release_name(POLKIT).await.unwrap();
                replacement.request_name(POLKIT).await.unwrap();
                release.send(()).await.unwrap();
            };
            let (reply, ()) = futures_lite::future::zip(unlock(&bus), replace).await;
            assert!(matches!(reply, Err(Error::Refused)));
        });
    }

    #[nd::test]
    fn edit_profile_after_typing_a_cider_token_uses_the_private_chooser(cx: &mut TestApp) {
        let daemon = daemon::Bus::start();
        let (_service, _calls) = block_on(accounts::start(daemon.address(), 3));
        let bus = block_on(daemon.connect());
        let dir = tempfile::tempdir().unwrap();
        let (model, _news) = crate::Model::open(&dir.path().join("settings.toml"), None);
        let model = cx.new(|_| model);
        let window = crate::open(cx, model, Page::Bar);
        let (id, root) = (window.id(), window.root());
        cx.run_until_idle();
        root.update(cx, |this, cx| this.open("cider", cx));
        cx.run_until_idle();
        let field = cx.node_with_id(id, "cider-token").unwrap().0;
        cx.emit(field, TextChanged { text: "draft".into() });
        cx.run_until_idle();
        cleans_on(cx, root, &daemon);
        visit(cx, root, &bus);
        assert!(root.read(cx).had_token);
        click(cx, id, &format!("user-{}-edit-profile", own()));
        cx.run_until_idle();
        chooser_failure(cx, id);
    }

    fn chooser_failure(cx: &mut TestApp, id: WindowId) {
        // The test executable refuses the chooser argument.
        click(cx, id, "user-picture");
        cx.run_until_idle();
        assert!(!by_test_id(cx, id, "user-picture").unwrap().enabled);
        let end = Instant::now() + Duration::from_secs(10);
        while cx.node_with_id(id, "user-chooser-error").is_none() {
            assert_eq!(dumpable_behavior().unwrap(), DumpableBehavior::NotDumpable);
            assert!(Instant::now() < end);
            nd::system::run_pending(cx);
            cx.run_until_idle();
            sleep(Duration::from_millis(5));
        }
        assert_eq!(dumpable_behavior().unwrap(), DumpableBehavior::NotDumpable);
    }

    /// Waits for what the services are asked to do next. Reads of the accounts come at any time, and so does a revoke that
    /// fails, since it is tried again.
    #[track_caller]
    fn next(cx: &mut TestApp, calls: &Receiver<Call>, expected: &Call) {
        let end = Instant::now() + Duration::from_secs(20);
        while Instant::now() < end {
            nd::system::run_pending(cx);
            cx.run_until_idle();
            let is_other = |call: &Call| *call != Call::Read && (*call != Call::Kept || *expected == Call::Kept);
            if let Some(call) = calls.try_iter().find(is_other) {
                assert_eq!(call, *expected);
                return;
            }
            sleep(Duration::from_millis(5));
        }
        panic!("nobody asks for {expected:?}, which line {} waits for", Location::caller().line());
    }

    #[track_caller]
    fn until(cx: &mut TestApp, root: &Entity<View>, is_so: impl Fn(&People) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !is_so(&root.read(cx).people) {
            let (line, people) = (Location::caller().line(), &root.read(cx).people);
            assert!(
                Instant::now() < end,
                "the page does not get to line {line}: {:?}, pending {}, missing {}",
                people.access,
                people.pending,
                people.missing
            );
            nd::system::run_pending(cx);
            cx.run_until_idle();
            sleep(Duration::from_millis(5));
        }
    }

    #[track_caller]
    fn visit(cx: &mut TestApp, root: &Entity<View>, bus: &Connection) {
        root.update(cx, |this, cx| this.open(Page::Users.id(), cx));
        cx.run_until_idle();
        let bus = bus.clone();
        // The visit that the page begins itself is on the machine's own bus.
        root.update(cx, |this, cx| {
            this.people = People { visit: this.people.visit + 1, ..this.people.anew() };
            this.follow_users(async move { Ok(bus) }, cx);
        });
        until(cx, root, |people| people.bus.is_some());
    }

    /// Has what a visit leaves behind find the test's own bus.
    fn cleans_on(cx: &mut TestApp, root: &Entity<View>, daemon: &daemon::Bus) {
        root.update(cx, |this, _| this.people.address = Some(daemon.address().into()));
    }

    /// Asks for a change that needs an administrator, past the controls.
    fn change(cx: &mut TestApp, root: &Entity<View>) {
        root.update(cx, |this, cx| {
            let other = this.people.users.iter().find(|user| user.id == OTHER).cloned();
            assert!(other.is_some());
            this.save_user(Change::Kind(AccountKind::Administrator), other, cx);
        });
    }

    /// Neither a change nor, while something is left from before, an Unlock gets anywhere.
    #[track_caller]
    fn is_refused(cx: &mut TestApp, root: &Entity<View>, window: WindowId) {
        change(cx, root);
        assert!(!root.read(cx).people.pending, "an account can be changed");
        if root.read(cx).people.access != Access::Locked {
            assert!(!by_test_id(cx, window, "unlock-users").unwrap().enabled, "Unlock is offered");
            root.update(cx, |this, cx| this.save_user(Change::Unlock, None, cx));
            assert!(!root.read(cx).people.pending, "Unlock is not refused");
        }
    }

    // One test, because `run_pending` takes what waits for every test of the process.
    #[nd::test]
    fn whatever_locks_the_page_gives_the_authorization_back(cx: &mut TestApp) {
        for unlock_first in [false, true] {
            delayed_restart(cx, unlock_first);
        }
        every_way_to_lock(cx);
    }

    fn delayed_restart(cx: &mut TestApp, unlock_first: bool) {
        let daemon = daemon::Bus::start();
        let (service, calls) = block_on(accounts::start(daemon.address(), 3));
        let bus = block_on(daemon.connect());
        let names = block_on(DBusProxy::new(&service)).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (model, _news) = crate::Model::open(&dir.path().join("settings.toml"), None);
        let model = cx.new(|_| model);
        let window = crate::open(cx, model, Page::Users);
        cx.run_until_idle();
        let (id, root) = (window.id(), window.root());
        cleans_on(cx, root, &daemon);
        visit(cx, root, &bus);
        until(cx, root, |people| people.access == Access::Locked && people.gdm);
        let accounts = block_on(service.object_server().interface::<_, accounts::Accounts>(accounts::PATH)).unwrap();
        let (start, started) = async_channel::bounded(1);
        let (release, wait) = async_channel::bounded::<()>(1);
        block_on(accounts.get_mut()).waits = Some(Box::pin(async move {
            start.send(()).await.unwrap();
            wait.recv().await.unwrap();
        }));
        block_on(names.release_name(POLKIT.try_into().unwrap())).unwrap();
        started.recv_blocking().unwrap();
        block_on(names.request_name(POLKIT.try_into().unwrap(), RequestNameFlags::AllowReplacement.into())).unwrap();
        block_on(names.release_name("org.gnome.DisplayManager".try_into().unwrap())).unwrap();
        let unlock = |cx: &mut TestApp| {
            click(cx, id, "unlock-users");
            until(cx, root, People::unlocked);
            click(cx, id, "user-0-add-user");
        };
        if unlock_first {
            unlock(cx);
        }
        release.send_blocking(()).unwrap();
        until(cx, root, |people| !people.gdm);
        if !unlock_first {
            unlock(cx);
        }
        assert!(root.read(cx).people.unlocked() && root.read(cx).people.form.is_some());
        assert!(cx.request_close(id));
        next(cx, &calls, &Call::Unlock);
        next(cx, &calls, &Call::Lock("tmpauthz1".into()));
        drop(block_on(GRANT.lock()));
    }

    // Inside the macro every line has the number of the first.
    fn every_way_to_lock(cx: &mut TestApp) {
        let daemon = daemon::Bus::start();
        let (service, calls) = block_on(accounts::start(daemon.address(), 3));
        let polkit = block_on(service.object_server().interface::<_, accounts::Authority>(AUTHORITY)).unwrap();
        let keeps = |keeps: bool| block_on(polkit.get()).set(|polkit| polkit.keeps = keeps);
        let fails = |fails: bool| block_on(polkit.get()).set(|polkit| polkit.fails = fails);
        let (bus, other) = (block_on(daemon.connect()), block_on(daemon.connect()));
        let (names, others) = (block_on(DBusProxy::new(&service)).unwrap(), block_on(DBusProxy::new(&other)).unwrap());
        let name = || ACCOUNTS.try_into().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (model, _news) = crate::Model::open(&dir.path().join("settings.toml"), None);
        let model = cx.new(|_| model);
        let window = crate::open(cx, model.clone(), Page::Users);
        cx.run_until_idle();
        let (id, root) = (window.id(), window.root());
        cleans_on(cx, root, &daemon);
        let leave = |cx: &mut TestApp| {
            root.update(cx, |this, cx| this.open("privacy", cx));
            cx.run_until_idle();
            assert!(root.read(cx).people.reload.is_none());
        };
        let visit = |cx: &mut TestApp| visit(cx, root, &bus);
        let press = |cx: &mut TestApp| click(cx, id, "unlock-users");
        let is = |access: Access| move |people: &People| people.access == access && !people.pending;
        let unlock = |cx: &mut TestApp| {
            until(cx, root, is(Access::Locked));
            press(cx);
            next(cx, &calls, &Call::Unlock);
            until(cx, root, is(Access::Unlocked));
        };
        let given = |number: u32| Call::Lock(format!("tmpauthz{number}"));
        let says_so = |cx: &TestApp| cx.node_with_id(id, "users-stuck").is_some();

        visit(cx);
        is_refused(cx, root, id);
        unlock(cx);
        press(cx);
        is_refused(cx, root, id);
        next(cx, &calls, &given(1));
        until(cx, root, is(Access::Locked));

        // Polkit keeps what Lock gives back.
        unlock(cx);
        keeps(true);
        press(cx);
        until(cx, root, is(Access::Stuck));
        assert!(says_so(cx));
        is_refused(cx, root, id);
        keeps(false);
        next(cx, &calls, &given(2));
        until(cx, root, is(Access::Locked));
        assert!(!says_so(cx));

        // It keeps what a visit leaves, and the next visit has no use of it.
        unlock(cx);
        keeps(true);
        leave(cx);
        next(cx, &calls, &Call::Kept);
        visit(cx);
        until(cx, root, is(Access::Stuck));
        assert!(says_so(cx));
        is_refused(cx, root, id);
        keeps(false);
        next(cx, &calls, &given(3));
        until(cx, root, is(Access::Locked));
        is_refused(cx, root, id);
        unlock(cx);
        change(cx, root);
        next(cx, &calls, &Call::Kind(OTHER, 1));
        until(cx, root, is(Access::Unlocked));

        // It does not answer when the page is left, nor when it is there again.
        fails(true);
        leave(cx);
        visit(cx);
        until(cx, root, is(Access::Stuck));
        is_refused(cx, root, id);
        fails(false);
        next(cx, &calls, &given(4));
        until(cx, root, is(Access::Locked));
        is_refused(cx, root, id);

        unlock(cx);
        root.update(cx, |this, cx| this.save_user(Change::Remove(false), None, cx));
        next(cx, &calls, &given(5));
        until(cx, root, is(Access::Locked));
        assert_eq!(root.read(cx).people.error, Some(message(Error::Refused)));

        // The password for one visit is typed in the next.
        let slow = || {
            let (typed, password) = async_channel::bounded::<()>(1);
            let password = Box::pin(async move { password.recv().await.unwrap() });
            block_on(polkit.get()).set(|polkit| polkit.password = Some(password));
            typed
        };
        let typed = slow();
        press(cx);
        assert!(root.read(cx).people.pending);
        leave(cx);
        visit(cx);
        assert_eq!(root.read(cx).people.access, Access::Clearing);
        is_refused(cx, root, id);
        typed.send_blocking(()).unwrap();
        next(cx, &calls, &Call::Unlock);
        next(cx, &calls, &given(6));
        until(cx, root, is(Access::Locked));
        is_refused(cx, root, id);

        // The service goes while it still has to answer.
        unlock(cx);
        let accounts = block_on(service.object_server().interface::<_, accounts::Accounts>(accounts::PATH)).unwrap();
        let (asks, asked) = async_channel::bounded::<()>(1);
        let (answer, answers) = async_channel::bounded::<()>(1);
        let waits = Box::pin(async move {
            asks.send(()).await.unwrap();
            let _ = answers.recv().await;
        });
        block_on(async { accounts.get_mut().await.waits = Some(waits) });
        let people = &root.read(cx).people;
        people.reload.as_ref().unwrap().try_send(people.round).unwrap();
        block_on(asked.recv()).unwrap();
        block_on(names.release_name(name())).unwrap();
        next(cx, &calls, &given(7));
        drop(answer);
        assert!(root.read(cx).people.missing && !root.read(cx).people.unlocked());
        block_on(names.request_name(name(), RequestNameFlags::AllowReplacement.into())).unwrap();

        leave(cx);
        visit(cx);
        unlock(cx);
        block_on(others.request_name(name(), RequestNameFlags::ReplaceExisting.into())).unwrap();
        next(cx, &calls, &given(8));
        assert!(root.read(cx).people.missing && !root.read(cx).people.unlocked());
        // The first one waits for the name and has it again. The next visit is not to hear of that, and whatever `bus` was told
        // before an answer is with it once it has the answer.
        block_on(others.release_name(name())).unwrap();
        let told = block_on(DBusProxy::new(&bus)).unwrap();
        block_on(told.get_name_owner(ACCOUNTS.try_into().unwrap())).unwrap();

        leave(cx);
        visit(cx);
        until(cx, root, is(Access::Locked));
        let typed = slow();
        press(cx);
        assert!(root.read(cx).people.pending);
        block_on(names.release_name(name())).unwrap();
        until(cx, root, |people| people.missing);
        typed.send_blocking(()).unwrap();
        next(cx, &calls, &Call::Unlock);
        next(cx, &calls, &given(9));
        assert!(!root.read(cx).people.unlocked() && !root.read(cx).people.pending);
        block_on(names.request_name(name(), RequestNameFlags::AllowReplacement.into())).unwrap();

        // The window closes while polkit does not answer, and the process stays.
        leave(cx);
        visit(cx);
        unlock(cx);
        fails(true);
        press(cx);
        until(cx, root, is(Access::Stuck));
        let view = root.downgrade();
        drop(window);
        let log = dir.path().join("log");
        let subscriber = tracing_subscriber::fmt().with_writer(File::create(&log).unwrap()).finish();
        // The cleanup tries again on threads of its own.
        tracing::subscriber::set_global_default(subscriber).unwrap();
        assert!(cx.request_close(id));
        assert!(view.upgrade().is_none());
        let end = Instant::now() + Duration::from_secs(20);
        while !std::fs::read_to_string(&log).unwrap().contains("is not given back yet") {
            assert!(Instant::now() < end, "nobody hears that it is still unlocked");
            nd::system::run_pending(cx);
            sleep(Duration::from_millis(5));
        }
        let window = crate::open(cx, model.clone(), Page::Users);
        cx.run_until_idle();
        let (id, root) = (window.id(), window.root());
        cleans_on(cx, root, &daemon);
        self::visit(cx, root, &bus);
        until(cx, root, is(Access::Stuck));
        is_refused(cx, root, id);
        fails(false);
        next(cx, &calls, &given(10));
        until(cx, root, is(Access::Locked));
        is_refused(cx, root, id);

        click(cx, id, "unlock-users");
        next(cx, &calls, &Call::Unlock);
        until(cx, root, is(Access::Unlocked));
        assert!(cx.request_close(id));
        next(cx, &calls, &given(11));

        // The password is typed once the window is closed, and whoever opened it still has the view.
        let window = crate::open(cx, model.clone(), Page::Users);
        cx.run_until_idle();
        let (id, root) = (window.id(), window.root());
        cleans_on(cx, root, &daemon);
        self::visit(cx, root, &bus);
        until(cx, root, is(Access::Locked));
        let typed = slow();
        click(cx, id, "unlock-users");
        assert!(root.read(cx).people.pending);
        // The first time it stays open, because a key is on its way to the keyring.
        root.update(cx, |this, _| this.kept = Some(Kept::Saving));
        assert!(!cx.request_close(id));
        assert!(root.read(cx).people.pending && root.read(cx).people.reload.is_some());
        assert!(cx.request_close(id));
        assert!(!root.read(cx).people.pending && root.read(cx).people.reload.is_none());
        typed.send_blocking(()).unwrap();
        next(cx, &calls, &Call::Unlock);
        next(cx, &calls, &given(12));
        assert!(!root.read(cx).people.unlocked());

        nobody_answers(cx, &model, &daemon, &service, &calls);
        nobody_comes_back(&mut Closed {
            cx,
            model: &model,
            daemon: &daemon,
            service: &service,
            calls: &calls,
            log: &log,
        });
    }

    /// Each of these ends by itself, says so, and can be tried again.
    fn nobody_answers(
        cx: &mut TestApp,
        model: &Entity<crate::Model>,
        daemon: &daemon::Bus,
        service: &Connection,
        calls: &Receiver<Call>,
    ) {
        let polkit = block_on(service.object_server().interface::<_, accounts::Authority>(AUTHORITY)).unwrap();
        let accounts = block_on(service.object_server().interface::<_, accounts::Accounts>(accounts::PATH)).unwrap();
        let hangs = || {
            let (go, waits) = async_channel::bounded::<()>(1);
            let waits: accounts::Wait = Box::pin(async move { _ = waits.recv().await });
            (go, waits)
        };
        let window = crate::open(cx, model.clone(), Page::Users);
        cx.run_until_idle();
        let (id, root) = (window.id(), window.root());
        cleans_on(cx, root, daemon);
        let limits = |cx: &mut TestApp, answer: u64, password: u64| {
            let (answer, password) = (Duration::from_millis(answer), Duration::from_millis(password));
            root.update(cx, |this, _| this.people.limits = Limits { answer, password, ..Limits::default() });
        };
        let is = |access: Access| move |people: &People| people.access == access && !people.pending;
        let unlock = |cx: &mut TestApp| {
            until(cx, root, is(Access::Locked));
            click(cx, id, "unlock-users");
            next(cx, calls, &Call::Unlock);
            until(cx, root, is(Access::Unlocked));
        };

        // Polkit does not answer an Unlock, and allows it after all once nobody waits for that.
        limits(cx, 3_000, 300);
        let bus = block_on(daemon.connect());
        visit(cx, root, &bus);
        until(cx, root, is(Access::Locked));
        let (go, waits) = hangs();
        block_on(polkit.get()).set(|polkit| polkit.password = Some(waits));
        click(cx, id, "unlock-users");
        until(cx, root, |people| people.error == Some(LATE_UNLOCK));
        assert!(!root.read(cx).people.pending && !root.read(cx).people.unlocked());
        // Which is how polkit hears that nobody waits.
        let is_closed = async {
            bus.closed().await;
            true
        };
        let is_open = async {
            Timer::after(Duration::from_secs(5)).await;
            false
        };
        assert!(block_on(or(is_closed, is_open)), "the question stays");
        // On a connection of its own from here, since one that got no answer is closed.
        let visit = |cx: &mut TestApp| visit(cx, root, &block_on(daemon.connect()));
        limits(cx, 3_000, 20_000);
        visit(cx);
        until(cx, root, is(Access::Locked));
        go.send_blocking(()).unwrap();
        next(cx, calls, &Call::Nobody);
        limits(cx, 20_000, 20_000);
        visit(cx);
        unlock(cx);

        // AccountsService does not answer a change.
        limits(cx, 20_000, 300);
        let (go, waits) = hangs();
        block_on(async { accounts.get_mut().await.waits = Some(waits) });
        change(cx, root);
        until(cx, root, |people| people.error == Some(LATE_CHANGE));
        assert!(!root.read(cx).people.pending && !root.read(cx).people.unlocked());
        drop(go);
        limits(cx, 20_000, 20_000);
        visit(cx);
        next(cx, calls, &Call::Lock("tmpauthz13".into()));
        unlock(cx);

        // Polkit does not take back what a visit leaves.
        limits(cx, 300, 20_000);
        let silent = block_on(polkit.get_mut());
        root.update(cx, |this, cx| this.open("privacy", cx));
        cx.run_until_idle();
        limits(cx, 3_000, 20_000);
        visit(cx);
        until(cx, root, is(Access::Stuck));
        drop(silent);
        next(cx, calls, &Call::Lock("tmpauthz14".into()));
        root.update(cx, |this, cx| this.open("privacy", cx));
        cx.run_until_idle();

        // Nor does it say who the users are.
        limits(cx, 300, 20_000);
        let (go, waits) = hangs();
        block_on(async { accounts.get_mut().await.waits = Some(waits) });
        root.update(cx, |this, cx| {
            this.open(Page::Users.id(), cx);
            this.people = People { visit: this.people.visit + 1, ..this.people.anew() };
            let bus = block_on(daemon.connect());
            this.follow_users(async move { Ok(bus) }, cx);
        });
        until(cx, root, |people| people.missing);
        assert!(root.read(cx).people.bus.is_none());
        drop(go);
        limits(cx, 20_000, 20_000);
        visit(cx);
        unlock(cx);
        assert!(cx.request_close(id));
        next(cx, calls, &Call::Lock("tmpauthz15".into()));
    }

    /// Windows that are closed while Settings goes on.
    struct Closed<'a> {
        cx: &'a mut TestApp,
        model: &'a Entity<crate::Model>,
        daemon: &'a daemon::Bus,
        service: &'a Connection,
        calls: &'a Receiver<Call>,
        log: &'a std::path::Path,
    }

    impl Closed<'_> {
        fn polkit<T>(&self, set: impl FnOnce(&mut accounts::Polkit) -> T) -> T {
            let server = self.service.object_server();
            let polkit = block_on(server.interface::<_, accounts::Authority>(AUTHORITY)).unwrap();
            block_on(polkit.get()).set(set)
        }

        fn checks(&self) -> u32 {
            self.polkit(|polkit| polkit.checks)
        }

        fn open(&mut self, bus: &Connection, limits: Limits) -> (WindowId, Entity<View>) {
            let window = crate::open(self.cx, self.model.clone(), Page::Users);
            self.cx.run_until_idle();
            let (id, root) = (window.id(), window.root().clone());
            cleans_on(self.cx, &root, self.daemon);
            root.update(self.cx, |this, _| this.people.limits = limits);
            visit(self.cx, &root, bus);
            (id, root)
        }

        /// Asks for the password, with these limits from there on.
        fn asks(&mut self, bus: &Connection, limits: Limits) -> (WindowId, Entity<View>) {
            let (id, root) = self.open(bus, Limits::default());
            until(self.cx, &root, |people| people.access == Access::Locked);
            root.update(self.cx, |this, _| this.people.limits = limits);
            click(self.cx, id, "unlock-users");
            assert!(root.read(self.cx).people.pending);
            (id, root)
        }

        #[track_caller]
        fn wait(&mut self, is_so: impl Fn(&Self) -> bool) {
            let end = Instant::now() + Duration::from_secs(20);
            while !is_so(self) {
                let (line, log) = (Location::caller().line(), std::fs::read_to_string(self.log).unwrap());
                assert!(Instant::now() < end, "line {line} waits for ever: {log}");
                nd::system::run_pending(self.cx);
                self.cx.run_until_idle();
                sleep(Duration::from_millis(5));
            }
        }

        #[track_caller]
        fn next(&mut self, call: &Call) {
            next(self.cx, self.calls, call);
        }

        #[track_caller]
        fn given(&mut self, number: u32) {
            self.next(&Call::Lock(format!("tmpauthz{number}")));
            self.wait(|_| GRANT.try_lock().is_some_and(|owed| owed.since.is_none()));
        }

        /// How often nobody could confirm it so far.
        fn tries(&self) -> usize {
            std::fs::read_to_string(self.log).unwrap().matches("is not given back yet").count()
        }

        fn is_over(&self) -> bool {
            std::fs::read_to_string(self.log).unwrap().contains("nobody confirmed")
        }

        fn password(&self) -> async_channel::Sender<()> {
            let (go, waits) = async_channel::bounded::<()>(1);
            self.polkit(|polkit| polkit.password = Some(Box::pin(async move { _ = waits.recv().await })));
            go
        }
    }

    fn nobody_comes_back(at: &mut Closed) {
        let soon = Duration::from_millis(300);
        let short = Limits { answer: soon * 2, password: soon, ..Limits::default() };

        // Polkit answers an Unlock that nobody waits for once its connection is gone.
        let (go, bus) = (at.password(), block_on(at.daemon.connect()));
        let (id, root) = at.asks(&bus, short);
        assert!(at.cx.request_close(id));
        at.wait(|_| bus.is_closed() && GRANT.try_lock().is_some_and(|owed| owed.since.is_none()));
        go.send_blocking(()).unwrap();
        at.next(&Call::Nobody);
        assert!(root.read(at.cx).people.reload.is_none(), "there is another visit");

        // It answers while the bus still has the name, and nobody takes an answer from before for the last word.
        for (number, returns) in [(16, false), (17, true)] {
            let (go, relay) = (at.password(), Relay::start(at.daemon.address()));
            let bus = block_on(relay.connect());
            let (id, _root) = at.asks(&bus, short);
            let (checks, tries) = (at.checks(), at.tries());
            assert!(at.cx.request_close(id));
            at.wait(|at| at.tries() > tries);
            assert!(bus.is_closed());
            assert_eq!(at.checks(), checks, "polkit is asked while it can still allow the Unlock");
            let next = returns.then(|| {
                let bus = block_on(at.daemon.connect());
                let (id, root) = at.open(&bus, Limits { answer: soon * 10, ..Limits::default() });
                until(at.cx, &root, |people| people.access != Access::Clearing);
                assert_eq!(root.read(at.cx).people.access, Access::Stuck, "a visit does not wait for the name");
                is_refused(at.cx, &root, id);
                (id, root)
            });
            go.send_blocking(()).unwrap();
            at.next(&Call::Unlock);
            let tries = at.tries();
            at.wait(|at| at.tries() > tries);
            assert_eq!(at.checks(), checks, "polkit is asked while the bus has the name");
            relay.end();
            at.given(number);
            if let Some((id, root)) = next {
                until(at.cx, &root, |people| people.access == Access::Locked);
                assert!(at.cx.request_close(id));
            }
        }

        // The answer is lost.
        at.polkit(|polkit| polkit.loses = true);
        let (id, root) = at.asks(&block_on(at.daemon.connect()), Limits::default());
        at.next(&Call::Unlock);
        until(at.cx, &root, |people| !people.pending);
        assert_eq!(root.read(at.cx).people.error, Some(LATE_UNLOCK));
        assert!(at.cx.request_close(id));
        at.given(18);

        // So is the connection, before polkit allows it.
        let (go, relay) = (at.password(), Relay::start(at.daemon.address()));
        let bus = block_on(relay.connect());
        let (id, root) = at.asks(&bus, Limits { answer: soon * 2, ..Limits::default() });
        at.wait(|at| at.polkit(|polkit| polkit.password.is_none()));
        relay.cut();
        at.wait(|_| bus.is_closed());
        until(at.cx, &root, |people| !people.pending);
        assert!(at.cx.request_close(id));
        go.send_blocking(()).unwrap();
        at.next(&Call::Unlock);
        relay.end();
        at.given(19);

        // A no is an answer.
        at.polkit(|polkit| polkit.refuses = true);
        let bus = block_on(at.daemon.connect());
        let (id, root) = at.asks(&bus, Limits::default());
        let visit = root.read(at.cx).people.visit;
        at.next(&Call::Unlock);
        until(at.cx, &root, |people| !people.pending);
        let people = &root.read(at.cx).people;
        assert_eq!((people.access, people.error), (Access::Locked, Some(message(Error::Refused))));
        assert!(people.visit == visit && !bus.is_closed(), "a no is taken for no answer");
        assert!(at.cx.request_close(id));

        // Polkit is started again, and has forgotten what it allowed.
        let (id, root) = at.asks(&bus, Limits::default());
        at.next(&Call::Unlock);
        until(at.cx, &root, People::unlocked);
        let names = block_on(DBusProxy::new(at.service)).unwrap();
        block_on(names.release_name(POLKIT.try_into().unwrap())).unwrap();
        until(at.cx, &root, |people| !people.unlocked());
        block_on(names.request_name(POLKIT.try_into().unwrap(), RequestNameFlags::AllowReplacement.into())).unwrap();
        at.given(20);
        until(at.cx, &root, |people| people.access == Access::Locked);
        assert!(at.cx.request_close(id));

        // Polkit fails as the window closes, and works again later.
        let (id, root) = at.asks(&bus, Limits::default());
        at.next(&Call::Unlock);
        until(at.cx, &root, People::unlocked);
        let tries = at.tries();
        at.polkit(|polkit| polkit.fails = true);
        assert!(at.cx.request_close(id));
        at.wait(|at| at.tries() > tries);
        at.polkit(|polkit| polkit.fails = false);
        at.given(21);

        // It never answers again. The last try comes when an authorization from just now has run out.
        assert!(!at.is_over(), "an earlier cleanup was given up");
        let kept = Duration::from_secs(2);
        let (id, root) = at.asks(&bus, Limits { answer: soon, kept, ..Limits::default() });
        at.next(&Call::Unlock);
        until(at.cx, &root, People::unlocked);
        let server = at.service.object_server();
        let polkit = block_on(server.interface::<_, accounts::Authority>(AUTHORITY)).unwrap();
        let silent = block_on(polkit.get_mut());
        let start = Instant::now();
        assert!(at.cx.request_close(id));
        at.wait(|at| at.is_over());
        assert!(start.elapsed() >= kept, "it is given up while an authorization can be there");
        assert!(GRANT.try_lock().is_some_and(|owed| owed.since.is_some()), "the next visit cannot take it back");
        drop(silent);
    }
}
