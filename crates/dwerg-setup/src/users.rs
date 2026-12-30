//! The users of the machine, by `org.freedesktop.Accounts`: AccountsService, which every desktop and login screen shares.

mod avatar;
mod password;
mod strength;

use std::path::PathBuf;

use zbus::{Connection, MatchRule, MessageStream, Proxy, message::Type, proxy::MethodFlags, zvariant::OwnedObjectPath};

pub use avatar::Avatar;
pub use password::{Passwd, Secret};
pub use strength::{Hint, Strength, strength};

use crate::{Error, Sessions, Values, folded};

const NAME: &str = "org.freedesktop.Accounts";
const PATH: &str = "/org/freedesktop/Accounts";
const USER: &str = "org.freedesktop.Accounts.User";
/// The most that `useradd` takes, since the list of who is logged in has no room for more.
const LONGEST: usize = 32;

/// What a user may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountKind {
    /// Everything of their own.
    Standard,
    /// Everything of the system too, with their password.
    Administrator,
}

impl AccountKind {
    fn number(self) -> i32 {
        match self {
            Self::Standard => 0,
            Self::Administrator => 1,
        }
    }
}

/// A user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    /// The number of the user.
    pub id: u32,
    /// What they log in with.
    pub login: String,
    /// Their name. Empty where nobody has given one.
    pub name: String,
    /// What they may do.
    pub kind: AccountKind,
    /// Their picture.
    pub avatar: Option<PathBuf>,
    /// Whether the machine logs them in when it starts.
    pub logs_in_by_itself: bool,
    /// Whether they cannot log in with a password, as before they have one.
    pub is_locked: bool,
    /// Whether they choose a password at their next login.
    pub chooses_password: bool,
}

/// How a new user comes to a password.
#[derive(Debug)]
pub enum NewPassword {
    /// Whoever adds the user has chosen one.
    Set(Secret),
    /// The user chooses one at the first login.
    AtLogin,
}

/// A user to add.
#[derive(Debug)]
pub struct NewAccount {
    /// What they log in with, which [`login_of`] makes of a name.
    pub login: String,
    /// Their name.
    pub name: String,
    /// What they may do.
    pub kind: AccountKind,
    /// Their password.
    pub password: NewPassword,
    /// Whether the machine logs them in when it starts.
    pub logs_in_by_itself: bool,
}

/// The service that knows the users. It asks polkit for whatever is not the user's own.
#[derive(Clone, Debug)]
pub struct Users {
    bus: Connection,
    /// Whether the system is one that nobody can be logged in to yet.
    is_new_system: bool,
}

impl Users {
    /// That of a bus, which is the system's.
    pub fn new(bus: &Connection) -> Self {
        Self { bus: bus.clone(), is_new_system: false }
    }

    /// That of a system which an installer sets up, by the bus of that system. Only there does no logind mean that nobody is
    /// logged in.
    pub fn of_new_system(bus: &Connection) -> Self {
        Self { bus: bus.clone(), is_new_system: true }
    }

    /// Everybody who can log in, by their names.
    pub async fn list(&self) -> Result<Vec<Account>, Error> {
        let paths: Vec<OwnedObjectPath> = self.call(PATH, NAME, "ListCachedUsers", &()).await?;
        let mut all = Vec::new();
        for path in paths {
            match self.account(&path).await {
                Ok(account) => all.extend(account),
                // One can be removed meanwhile.
                Err(error) => tracing::debug!(%error, "a user is left out"),
            }
        }
        all.sort_by_cached_key(|account: &Account| (folded(account.shown_name()), account.id));
        Ok(all)
    }

    /// Something for each time that a user comes, goes or changes.
    pub async fn changes(&self) -> Result<MessageStream, Error> {
        let rule = MatchRule::builder().msg_type(Type::Signal).sender(NAME)?.path_namespace(PATH)?.build();
        Ok(MessageStream::for_match_rule(rule, &self.bus, None).await?)
    }

    /// Adds a user. One that does not get all of what was asked for is not there afterwards, but the files stay: they can
    /// be from an earlier user of that name. [`Error::Unread`] is the only one after which the user is there.
    pub async fn add(&self, new: &NewAccount) -> Result<Account, Error> {
        if !is_login(&new.login) {
            return Err(Error::Invalid(new.login.clone()));
        }
        check_name(&new.name)?;
        // It can refuse the password, and then there is nothing to take back.
        let hash = match &new.password {
            NewPassword::Set(password) => Some(password::hashed(password)?),
            NewPassword::AtLogin => None,
        };
        let asked = (&*new.login, &*new.name, new.kind.number());
        let path: OwnedObjectPath = self.call(PATH, NAME, "CreateUser", &asked).await?;
        let rest = async {
            match &hash {
                Some(hash) => self.set(&path, "SetPassword", &(hash.as_str(), "")).await?,
                None => self.set(&path, "SetPasswordMode", &CHOOSES).await?,
            }
            if new.logs_in_by_itself {
                self.set(&path, "SetAutomaticLogin", &true).await?;
            }
            Ok::<(), Error>(())
        };
        if let Err(error) = rest.await {
            if let Err(error) = self.take_back(&path).await {
                tracing::error!(%error, "a user who is not complete stays");
            }
            return Err(error);
        }
        let added = self.account(&path).await.inspect_err(|error| tracing::warn!(%error, "a new user is not read"));
        added.ok().flatten().ok_or(Error::Unread)
    }

    async fn take_back(&self, path: &OwnedObjectPath) -> Result<(), Error> {
        let id = Values::read(&self.bus, NAME, path, USER).await?.number("Uid").ok_or(Error::Missing(NAME))?;
        self.call(PATH, NAME, "DeleteUser", &(i64::from(id), false)).await
    }

    /// Removes a user, with their files or without. Not one who is logged in, or who can be as far as anybody says, and not
    /// the last administrator.
    pub async fn remove(&self, id: u32, with_files: bool) -> Result<(), Error> {
        self.keep_administrator(id).await?;
        match Sessions::new(&self.bus).open().await {
            Ok(open) if open.iter().any(|session| session.user == id) => return Err(Error::LoggedIn),
            Ok(_) => {}
            Err(Error::Missing(_)) if self.is_new_system => {}
            Err(error) => return Err(error),
        }
        self.call(PATH, NAME, "DeleteUser", &(i64::from(id), with_files)).await
    }

    /// Gives a user another name for people.
    pub async fn set_name(&self, id: u32, name: &str) -> Result<(), Error> {
        check_name(name)?;
        self.set(&self.path(id).await?, "SetRealName", &name).await
    }

    /// Has a user log in with something else. Their folder keeps its name. The system refuses it while they are logged in.
    pub async fn set_login(&self, id: u32, login: &str) -> Result<(), Error> {
        if !is_login(login) {
            return Err(Error::Invalid(login.to_owned()));
        }
        self.set(&self.path(id).await?, "SetUserName", &login).await
    }

    /// Gives a user a picture, or takes it away.
    pub async fn set_avatar(&self, id: u32, avatar: Option<&Avatar>) -> Result<(), Error> {
        let path = self.path(id).await?;
        // The service reads it as whoever asks, before it answers.
        let file = avatar.map(Avatar::file).transpose()?;
        let name = file.as_ref().map(|file| file.path().to_string_lossy().into_owned()).unwrap_or_default();
        self.set(&path, "SetIconFile", &name).await
    }

    /// Lets a user do more or less. Not the last administrator.
    pub async fn set_kind(&self, id: u32, kind: AccountKind) -> Result<(), Error> {
        if kind == AccountKind::Standard {
            self.keep_administrator(id).await?;
        }
        self.set(&self.path(id).await?, "SetAccountType", &kind.number()).await
    }

    /// Has the machine log a user in when it starts, or not. It is GDM that reads this.
    pub async fn set_logs_in_by_itself(&self, id: u32, on: bool) -> Result<(), Error> {
        self.set(&self.path(id).await?, "SetAutomaticLogin", &on).await
    }

    /// Gives another user a password, as an administrator. For one's own there is [`Passwd`]. It takes a moment of
    /// computing.
    pub async fn set_password(&self, id: u32, password: &NewPassword) -> Result<(), Error> {
        let path = self.path(id).await?;
        match password {
            NewPassword::Set(password) => {
                let hash = password::hashed(password)?;
                self.set(&path, "SetPassword", &(hash.as_str(), "")).await
            }
            NewPassword::AtLogin => self.set(&path, "SetPasswordMode", &CHOOSES).await,
        }
    }

    async fn keep_administrator(&self, id: u32) -> Result<(), Error> {
        let paths: Vec<OwnedObjectPath> = self.call(PATH, NAME, "ListCachedUsers", &()).await?;
        let (mut is_standard, mut has_other) = (false, false);
        for path in paths {
            // One who cannot be read can be the administrator that this is about.
            let Some(account) = self.account(&path).await? else { continue };
            let is_administrator = account.kind == AccountKind::Administrator;
            is_standard |= account.id == id && !is_administrator;
            has_other |= account.id != id && is_administrator;
        }
        if is_standard || has_other { Ok(()) } else { Err(Error::LastAdministrator) }
    }

    async fn path(&self, id: u32) -> Result<OwnedObjectPath, Error> {
        self.call(PATH, NAME, "FindUserById", &i64::from(id)).await
    }

    /// None for one of the system's own.
    async fn account(&self, path: &OwnedObjectPath) -> Result<Option<Account>, Error> {
        let values = Values::read(&self.bus, NAME, path, USER).await?;
        if values.is("SystemAccount") {
            return Ok(None);
        }
        let id = values.number("Uid").filter(|_| values.0.contains_key("AccountType")).ok_or(Error::Missing(NAME))?;
        let picture = PathBuf::from(values.text("IconFile"));
        let is_administrator = values.whole("AccountType") == AccountKind::Administrator.number();
        Ok(Some(Account {
            id,
            login: values.text("UserName"),
            name: values.text("RealName"),
            kind: if is_administrator { AccountKind::Administrator } else { AccountKind::Standard },
            // It names the user's own `.face` also where there is none.
            avatar: Some(picture).filter(|picture| picture.is_file()),
            logs_in_by_itself: values.is("AutomaticLogin"),
            is_locked: values.is("Locked"),
            chooses_password: values.whole("PasswordMode") == CHOOSES,
        }))
    }

    async fn set<B>(&self, path: &OwnedObjectPath, method: &str, body: &B) -> Result<(), Error>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        self.call(path, USER, method, body).await
    }

    async fn call<B, R>(&self, path: &str, interface: &str, method: &str, body: &B) -> Result<R, Error>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
        R: for<'d> zbus::zvariant::DynamicDeserialize<'d>,
    {
        let proxy = Proxy::new(&self.bus, NAME, path, interface).await?;
        let answer = proxy.call_with_flags(method, MethodFlags::AllowInteractiveAuth.into(), body).await;
        answer.map_err(|error| Error::of(error, NAME))?.ok_or(Error::Missing(NAME))
    }
}

/// The service's number for a password that is chosen at the next login.
const CHOOSES: i32 = 1;

impl Account {
    /// Their name, or what they log in with where they have none.
    pub fn shown_name(&self) -> &str {
        if self.name.is_empty() { &self.login } else { &self.name }
    }
}

/// The list of users is a file with a colon between its parts, one of which has commas between more of them.
fn check_name(name: &str) -> Result<(), Error> {
    let is_wrong = name.contains([':', ',']) || name.contains(char::is_control);
    if is_wrong { Err(Error::Invalid(name.to_owned())) } else { Ok(()) }
}

/// Whether somebody can log in with that. The rule is the one of `useradd`.
pub fn is_login(login: &str) -> bool {
    let mut letters = login.chars();
    letters.next().is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && letters.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'))
        && login.len() <= LONGEST
}

/// What goes with a name to log in with: `kyan` for `Kyan de Sutter`, and the next that is free where somebody has that.
/// Nothing when no letter of the name can be in one.
pub fn login_of(name: &str, taken: &[Account]) -> Option<String> {
    let plain = folded(name).replace(['\'', '’'], "");
    let words: Vec<_> = plain.split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| !word.is_empty()).collect();
    let first =
        words.iter().map(|word| word.trim_start_matches(|c: char| c.is_ascii_digit())).find(|it| !it.is_empty())?;
    let first = &first[..first.len().min(LONGEST - 4)];
    let is_free = |login: &String| taken.iter().all(|account| account.login != *login);
    let numbered = (2..1000).map(|number| format!("{first}{number}"));
    std::iter::once(first.to_owned()).chain(numbered).find(is_free)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_makes_something_to_log_in_with() {
        let of = |name| login_of(name, &[]);
        assert_eq!(of("Kyan de Sutter").as_deref(), Some("kyan"));
        assert_eq!(of(" Ñandú D'Arc").as_deref(), Some("nandu"));
        assert_eq!(of("3 Amigos").as_deref(), Some("amigos"));
        assert_eq!((of("日本"), of("42")), (None, None));
        assert!(is_login(&of(&"a".repeat(80)).unwrap()));
    }

    #[test]
    fn what_useradd_refuses_is_nothing_to_log_in_with() {
        assert!(["kyan", "_web", "a-b_2"].iter().all(|login| is_login(login)));
        for wrong in ["", "Kyan", "2kyan", "-a", "a b", "a:b", "é", "../a", &"a".repeat(LONGEST + 1)] {
            assert!(!is_login(wrong), "{wrong}");
        }
    }

    #[test]
    fn a_name_cannot_have_what_divides_the_list_of_users() {
        assert!(check_name("Inés de la Cruz").is_ok() && check_name("").is_ok());
        assert!(["a:b", "a,b", "a\nb"].iter().all(|name| check_name(name).is_err()));
    }
}
