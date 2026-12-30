//! AccountsService owns these rows. The authorization and drafts belong to one visit.

use std::collections::HashMap;

use dwerg_settings::Page;
use dwerg_setup::{Account, AccountKind, Error, NewPassword, Passwd, Users};
use dwerg_setup_ui::user_form::{self, Input, Mode, PictureChange, UserForm};
use futures_lite::{StreamExt, future::or};
use nd::prelude::*;
use zbus::{Connection, zvariant::Value};

use super::{Shown, View, focus, prefs};

const ADD: &str = "Add User";
const PROFILE: &str = "Edit Profile";
const CHANGE: &str = "Change Password";
const RESET: &str = "Reset Password";
const REMOVE: &str = "Remove User";
const ADMIN: &str = "org.freedesktop.accounts.user-administration";

#[derive(Default)]
pub(super) struct People {
    visit: u64,
    reload: Option<async_channel::Sender<()>>,
    bus: Option<Connection>,
    users: Vec<Account>,
    gdm: bool,
    unlocked: bool,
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

async fn unlock(bus: &Connection) -> Result<(), Error> {
    let name = bus.unique_name().ok_or(Error::NobodyAsks)?;
    let subject = ("system-bus-name", HashMap::from([("name", Value::from(name.as_str()))]));
    let details = HashMap::<&str, &str>::new();
    let reply = bus
        .call_method(
            Some("org.freedesktop.PolicyKit1"),
            "/org/freedesktop/PolicyKit1/Authority",
            Some("org.freedesktop.PolicyKit1.Authority"),
            "CheckAuthorization",
            &(subject, ADMIN, details, 1u32, ""),
        )
        .await?;
    let (allowed, _, _): (bool, bool, HashMap<String, String>) = reply.body().deserialize()?;
    if allowed { Ok(()) } else { Err(Error::Refused) }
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
    Unlocked,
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
            Self::Unlock => unlock(bus).await.map(|()| Saved::Unlocked),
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
        Error::Missing(_) => "AccountsService is unavailable.",
        _ => "Couldn’t save the change. Try again.",
    }
}

struct Snapshot {
    bus: Connection,
    users: Vec<Account>,
    gdm: bool,
}

async fn watch(reload: async_channel::Receiver<()>, send: async_channel::Sender<Snapshot>) -> Result<(), Error> {
    let bus = Connection::system().await?;
    let service = Users::new(&bus);
    let mut changes = service.changes().await?;
    loop {
        let users = service.list().await?;
        let snapshot = Snapshot { users, gdm: gdm(&bus).await, bus: bus.clone() };
        if send.send(snapshot).await.is_err() {
            break;
        }
        let signal = async { changes.next().await.is_some_and(|event| event.is_ok()) };
        if !or(signal, async { reload.recv().await.is_ok() }).await {
            break;
        }
    }
    Ok(())
}

fn receive(view: WeakEntity<View>, visit: u64, snapshots: async_channel::Receiver<Snapshot>) {
    nd::system::spawn(async move { (snapshots.recv().await, snapshots) }, move |(result, snapshots), cx| {
        let _ = view.update(cx, |this, cx| {
            let state = &mut this.people;
            if state.visit != visit {
                return;
            }
            if let Ok(snapshot) = result {
                state.bus = Some(snapshot.bus);
                state.users = snapshot.users;
                state.gdm = snapshot.gdm;
                if let Some(form) = &state.form {
                    form.update(cx, |form, cx| form.accounts(&state.users, cx));
                }
                receive(cx.weak_entity(), visit, snapshots);
            } else {
                state.missing = true;
                state.unlocked = false;
                state.bus = None;
                state.form = None;
                state.target = None;
                this.shown = Shown::Page(Page::Users.id());
            }
            cx.notify();
        });
    });
}

impl View {
    pub(super) fn visit_users(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.people.reload.is_some() == visible {
            return;
        }
        let visit = self.people.visit + 1;
        self.people = People { visit, ..People::default() };
        if !visible {
            if matches!(self.shown, Shown::User(_)) {
                self.shown = Shown::Page(Page::Users.id());
            }
            return;
        }
        let (send, snapshots) = async_channel::bounded(1);
        let (refresh, reload) = async_channel::bounded(1);
        self.people.reload = Some(refresh);
        nd::system::spawn(watch(reload, send), |_, _| {});
        receive(cx.weak_entity(), visit, snapshots);
    }

    pub(super) fn leave_editor(&mut self) {
        self.people.form = None;
        self.people.target = None;
        self.people.delete_files = false;
        self.people.error = None;
    }

    fn edit_user(&mut self, title: &'static str, id: Option<u32>, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.people.users.iter().find(|a| Some(a.id) == id).cloned();
        if self.people.pending || self.is_locked(cx) || (!self.people.unlocked && id != Some(own())) {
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
            focus(
                match title {
                    CHANGE => user_form::OLD,
                    RESET => user_form::PASSWORD,
                    _ => user_form::FULL_NAME,
                },
                window,
            );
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
        if state.pending || !change.allowed(target.as_ref(), state.unlocked, state.gdm) {
            return;
        }
        state.pending = true;
        state.error = None;
        let visit = state.visit;
        let editor = matches!(self.shown, Shown::User(_));
        let weak = cx.weak_entity();
        nd::system::spawn(async move { change.save(&bus, target).await }, move |result, cx| {
            let _ = weak.update(cx, |this, cx| {
                if this.people.visit != visit {
                    return;
                }
                this.people.pending = false;
                if let Some(sender) = &this.people.reload {
                    let _ = sender.try_send(());
                }
                match result {
                    Ok(Saved::Unlocked) => this.people.unlocked = true,
                    Ok(saved) => {
                        if editor {
                            this.leave_editor();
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
                    Err(error) => {
                        if matches!(error, Error::Refused) {
                            this.people.unlocked = false;
                            this.leave_editor();
                            this.shown = Shown::Page(Page::Users.id());
                        }
                        this.people.error = Some(message(error));
                    }
                }
                cx.notify();
            });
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
            return vec![save];
        }
        let title = if state.unlocked { "Lock" } else { "Unlock…" };
        let unlock = button("unlock-users", title)
            .tab_stop(!busy)
            .disabled(busy)
            .icon(Icon::symbolic("changes-prevent-symbolic", Icon::Lock))
            .on_click(cx.listener(|this, _, _, cx| {
                if this.people.unlocked {
                    this.people.unlocked = false;
                    cx.notify();
                } else {
                    this.save_user(Change::Unlock, None, cx);
                }
            }));
        vec![unlock]
    }

    fn user_row(&self, title: &'static str, account: Option<&Account>, cx: &Context<Self>) -> AnyElement {
        let id = account.map(|a| a.id);
        let key = format!("user-{}-{}", id.unwrap_or_default(), title.replace(' ', "-").to_lowercase());
        let disabled = self.people.pending || self.is_locked(cx) || (!self.people.unlocked && id != Some(own()));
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
        row.control(control).dimmed(disabled).on_press(open).build(cx)
    }

    fn user_rows(&self, user: &Account, cx: &Context<Self>) -> Vec<AnyElement> {
        let mine = user.id == own();
        let state = &self.people;
        let locked = self.is_locked(cx) || state.pending || !state.unlocked;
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
        if state.missing {
            let retry = button("retry-users", "Try Again").focusable().on_click(cx.listener(|this, _, _, cx| {
                this.visit_users(false, cx);
                this.visit_users(true, cx);
                cx.notify();
            }));
            let row = prefs::row("accounts-missing".into(), "AccountsService is unavailable").control(retry).build(cx);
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
            let cancel = button("cancel-remove", "Cancel")
                .focusable()
                .on_click(cx.listener(|this, _, window, cx| this.finish_page(window, cx)));
            groups.push(prefs::group(Some(title.into())).rows([row]).build(cx));
            groups.push(h_flex().justify_end().child(cancel).into_any_element());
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
#[path = "../../../crates/dwerg-setup/tests/daemon/mod.rs"]
mod daemon;
#[cfg(test)]
#[path = "../../../crates/dwerg-setup/tests/logind/mod.rs"]
#[allow(dead_code, clippy::unwrap_used, reason = "nobody is logged in here, and a missing bus ends the test")]
mod logind;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a missing bus or control ends the test")]

    use super::{
        accounts::{Call, OTHER},
        *,
    };
    use async_io::block_on;
    use dwerg_setup::{NewAccount, Secret};
    use nd::test::{TestApp, click};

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
            assert!(matches!(Change::Unlock.save(&bus, None).await.unwrap(), Saved::Unlocked));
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
        hit(cx, &format!("user-{}-change-password", own()));
        assert!(has(cx, user_form::OLD));
        hit(cx, "back");
        root.update(cx, |this, cx| {
            this.people.gdm = true;
            this.people.unlocked = true;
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
        assert!(has(cx, user_form::FULL_NAME));
        root.update(cx, |this, cx| this.open("privacy", cx));
        cx.run_until_idle();
        assert!(!root.read(cx).people.unlocked && root.read(cx).people.form.is_none());
    }
}
