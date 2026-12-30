//! polkit's agent: polkitd asks it to have somebody prove who they are before a program may do what only an administrator
//! can. Must never see whether an answer was right by itself: polkit's own helper, which runs as root, asks PAM and tells
//! polkitd. An answer goes from the caller's memory into the helper's socket and is copied nowhere.

use std::{
    collections::HashMap,
    env,
    io::{self, IoSlice, Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use async_io::{Async, Timer};
use futures_lite::future;
use zbus::{
    Connection, MatchRule, Message, MessageStream,
    connection::Builder,
    export::ordered_stream::OrderedStreamExt,
    fdo::DBusProxy,
    message::Type,
    zvariant::{OwnedValue, Value},
};

const POLKIT: &str = "org.freedesktop.PolicyKit1";
const AUTHORITY: &str = "/org/freedesktop/PolicyKit1/Authority";
const AGENT: &str = "org.freedesktop.PolicyKit1.AuthenticationAgent";
/// Our own path.
const PATH: &str = "/org/dwerg/PolicyKit1/AuthenticationAgent";
/// How the bus answers for somebody who is not there and whom it can not start.
const ABSENT: [&str; 2] = ["org.freedesktop.DBus.Error.ServiceUnknown", "org.freedesktop.DBus.Error.NameHasNoOwner"];
/// How fprintd-aurora's `password-switch.md` calls an agent that can end a scan for a password. The number is that of the
/// process that opens the helper's socket.
const SWITCH: &str = "net.reactivated.Fprint.PasswordSwitch";
const SWITCHES: &str = "/net/reactivated/Fprint/PasswordSwitch";
/// What it says before the token of a scan, in a line that is for the agent and not for the user.
const TOKEN: &str = "fprintd:password-switch:";
/// How long to wait before each time that something is tried once more. After the last one nothing is, since a timer
/// would wake the machine for ever.
pub const AGAIN: [Duration; 3] = [Duration::from_secs(1), Duration::from_secs(3), Duration::from_secs(9)];
/// How long the bus, logind or polkit may take for one thing. A start that has waited for longer is begun anew, on a
/// connection of its own.
const LIMIT: Duration = Duration::from_secs(10);
/// More than this is no line of the helper's.
const LONGEST_LINE: usize = 64 * 1024;

/// Where polkit is.
#[derive(Clone, Debug)]
pub struct Places {
    /// The address of the system bus, or none for the machine's own.
    pub bus: Option<String>,
    /// The socket of polkit's helper.
    pub helper: PathBuf,
}

impl Default for Places {
    fn default() -> Self {
        Self { bus: None, helper: "/run/polkit/agent-helper.socket".into() }
    }
}

/// Somebody has to prove who they are.
#[derive(Debug)]
pub struct Request {
    /// What for, in the user's language.
    pub message: String,
    /// The users that may do it, by their numbers.
    pub users: Vec<u32>,
    /// What polkit calls this request.
    pub cookie: String,
    call: Message,
}

/// What polkitd says.
#[derive(Debug)]
pub enum Event {
    /// It asks. Each request is answered with [`Agent::done`] or [`Agent::dismiss`].
    Asked(Request),
    /// It does not ask for the request of this cookie any more.
    Withdrawn(String),
    /// It has ended, and with it every request.
    Gone,
}

/// The agent of this session.
#[derive(Clone, Debug)]
pub struct Agent {
    bus: Connection,
    session: String,
    limit: Duration,
}

/// What polkitd says to an [`Agent`].
#[derive(Debug)]
pub struct Events {
    agent: Agent,
    messages: MessageStream,
    /// The name on the bus of the polkitd that has our registration, while it is there.
    owner: Option<String>,
    /// How often a polkitd that is there has refused the registration, until it is not tried any more.
    refused: usize,
    /// When it is tried again. polkitd does not say when the agent that it has instead goes.
    again: Option<Timer>,
}

/// Waits for one step of an [`Agent`]'s for no longer than this, and has the journal say which one it was.
async fn within<T>(limit: Duration, step: &str, does: impl Future<Output = zbus::Result<T>>) -> zbus::Result<T> {
    tracing::debug!("polkit's agent waits until {step}");
    let late = async {
        Timer::after(limit).await;
        tracing::error!("polkit's agent has waited {limit:?} until {step}");
        Err(zbus::Error::InputOutput(Arc::new(io::ErrorKind::TimedOut.into())))
    };
    future::or(does, late).await
}

impl Agent {
    /// Has one ask in the session that the user sees, from when polkitd is there and has no other. An error says that
    /// there is no bus or no session, or that somebody has not answered in time.
    pub async fn start(places: &Places) -> zbus::Result<(Self, Events)> {
        Self::start_within(places, LIMIT).await
    }

    async fn start_within(places: &Places, limit: Duration) -> zbus::Result<(Self, Events)> {
        let bus = match &places.bus {
            Some(address) => Builder::address(&**address)?,
            None => Builder::system()?,
        };
        let bus = within(limit, "the system bus takes a connection", bus.build()).await?;
        let messages = MessageStream::from(&bus);
        let comes_and_goes = MatchRule::builder()
            .msg_type(Type::Signal)
            .sender("org.freedesktop.DBus")?
            .member("NameOwnerChanged")?
            .arg(0, POLKIT)?
            .build();
        let watch =
            async { DBusProxy::new(&bus).await?.add_match_rule(comes_and_goes).await.map_err(zbus::Error::from) };
        within(limit, "the system bus tells when polkit comes and goes", watch).await?;
        // The shell runs under the user's manager, which is in no session, so logind has to say which one is seen.
        let user = rustix::process::getuid().as_raw();
        let manager = "org.freedesktop.login1.Manager";
        let found =
            bus.call_method(Some("org.freedesktop.login1"), "/org/freedesktop/login1", Some(manager), "GetUser", &user);
        let user = within(limit, "logind knows the user", found).await?;
        let user: zbus::zvariant::OwnedObjectPath = user.body().deserialize()?;
        let display = bus.call_method(
            Some("org.freedesktop.login1"),
            user,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &("org.freedesktop.login1.User", "Display"),
        );
        let display = within(limit, "logind says which session is seen", display).await?;
        let display: OwnedValue = display.body().deserialize()?;
        let (session, _): (String, zbus::zvariant::OwnedObjectPath) = display.try_into()?;
        // One that may not have it, or that fprintd does not know, has the reader's time run out first.
        let name = format!("{SWITCH}.Agent.p{}", std::process::id());
        if let Err(error) = within(limit, "the system bus gives fprintd's name for us", bus.request_name(name)).await {
            tracing::debug!("fprintd does not learn that a password can end a scan: {error}");
        }
        let agent = Self { bus, session, limit };
        let mut events = Events { agent: agent.clone(), messages, owner: None, refused: 0, again: None };
        events.register(POLKIT).await?;
        Ok((agent, events))
    }

    /// Registers with the polkitd of this name, and returns the one on the bus that is only its own.
    async fn register(&self, polkit: &str) -> zbus::Result<Option<String>> {
        let session = HashMap::from([("session-id", Value::from(&*self.session))]);
        let language = env::var("LC_ALL").or_else(|_| env::var("LC_MESSAGES")).or_else(|_| env::var("LANG"));
        let language = language.unwrap_or_else(|_| "C".into());
        let what = &(("unix-session", session), language, PATH);
        let authority = "org.freedesktop.PolicyKit1.Authority";
        let answer =
            self.bus.call_method(Some(polkit), AUTHORITY, Some(authority), "RegisterAuthenticationAgent", what);
        let answer = within(self.limit, "polkit takes the agent", answer).await?;
        Ok(answer.header().sender().map(ToString::to_string))
    }

    /// The helper has told polkitd that it is them.
    pub async fn done(&self, request: Request) -> zbus::Result<()> {
        self.bus.reply(&request.call.header(), &()).await
    }

    /// Ends the scan of this token, which has PAM go on to the password.
    pub async fn use_password(&self, scan: &Scan) -> zbus::Result<()> {
        self.bus.emit_signal(None::<&str>, format!("{SWITCHES}/{}", scan.0), SWITCH, "UsePassword", &()).await
    }

    /// Nobody proves it. polkitd says so to the program.
    pub async fn dismiss(&self, request: Request) -> zbus::Result<()> {
        let error = "org.freedesktop.PolicyKit1.Error.Cancelled";
        self.bus.reply_error(&request.call.header(), error, &"it was dismissed").await
    }
}

impl Events {
    /// The next one, or an error when the bus is gone.
    pub async fn next(&mut self) -> zbus::Result<Event> {
        loop {
            let (messages, again) = (&mut self.messages, &mut self.again);
            let said = async { Some(messages.next().await) };
            let late = async {
                match again {
                    Some(timer) => timer.await,
                    None => future::pending().await,
                };
                None
            };
            match future::or(said, late).await {
                Some(Some(message)) => {
                    if let Some(event) = self.event(message?).await? {
                        return Ok(event);
                    }
                }
                Some(None) => return Err(zbus::Error::InputOutput(Arc::new(io::ErrorKind::BrokenPipe.into()))),
                None => self.register(POLKIT).await?,
            }
        }
    }

    /// Registers with the polkitd of this name. One that is not there is waited for, and one that refuses is asked again.
    async fn register(&mut self, polkit: &str) -> zbus::Result<()> {
        self.again = None;
        match self.agent.register(polkit).await {
            Ok(owner) => {
                tracing::info!("polkit asks here for session {}", self.agent.session);
                (self.owner, self.refused) = (owner, 0);
            }
            Err(zbus::Error::MethodError(error, ..)) if ABSENT.contains(&error.as_str()) => {}
            Err(error @ zbus::Error::MethodError(..)) if self.owner.is_none() => {
                self.again = AGAIN.get(self.refused).map(|wait| Timer::after(*wait));
                self.refused += 1;
                if self.again.is_none() {
                    tracing::warn!("polkit asks somebody else until it starts again: {error}");
                }
            }
            Err(error @ zbus::Error::MethodError(..)) => tracing::debug!("a polkit that has gone: {error}"),
            Err(error) => return Err(error),
        }
        Ok(())
    }

    async fn event(&mut self, message: Message) -> zbus::Result<Option<Event>> {
        let header = message.header();
        let (sender, member) = (header.sender().map(|name| name.as_str()), header.member().map(|name| name.as_str()));
        if message.message_type() == Type::Signal {
            let (Some("org.freedesktop.DBus"), Some("NameOwnerChanged")) = (sender, member) else { return Ok(None) };
            let (name, old, new): (String, String, String) = message.body().deserialize()?;
            // Where registering is what started polkitd, or it has started again meanwhile, this comes after the
            // registration that it is older than. polkitd refuses a second one.
            let is_news =
                if new.is_empty() { self.owner.as_ref() == Some(&old) } else { self.owner.as_ref() != Some(&new) };
            if name != POLKIT || !is_news {
                return Ok(None);
            }
            if self.owner == Some(old) {
                self.owner = None;
            }
            if !new.is_empty() {
                self.refused = 0;
                self.register(&new).await?;
            }
            return Ok(Some(Event::Gone));
        }
        if message.message_type() != Type::MethodCall {
            return Ok(None);
        }
        let is_polkits = sender.is_some() && sender == self.owner.as_deref();
        match member.filter(|_| is_polkits && header.interface().is_some_and(|name| name.as_str() == AGENT)) {
            Some("BeginAuthentication") => {
                type Asks<'a> = (
                    &'a str,
                    &'a str,
                    &'a str,
                    HashMap<&'a str, &'a str>,
                    &'a str,
                    Vec<(&'a str, HashMap<&'a str, Value<'a>>)>,
                );
                let body = message.body();
                let (_action, text, _icon, _details, cookie, who): Asks<'_> = body.deserialize()?;
                let uid = |(kind, of): &(&str, HashMap<&str, Value<'_>>)| match of.get("uid") {
                    Some(Value::U32(uid)) if *kind == "unix-user" => Some(*uid),
                    _ => None,
                };
                let (text, cookie, users) = (text.to_owned(), cookie.to_owned(), who.iter().filter_map(uid).collect());
                Ok(Some(Event::Asked(Request { message: text, users, cookie, call: message.clone() })))
            }
            Some("CancelAuthentication") => {
                let cookie: String = message.body().deserialize()?;
                self.agent.bus.reply(&header, &()).await?;
                Ok(Some(Event::Withdrawn(cookie)))
            }
            _ => {
                let error = "org.freedesktop.DBus.Error.AccessDenied";
                self.agent.bus.reply_error(&header, error, &"this is for polkit").await?;
                Ok(None)
            }
        }
    }
}

/// A finger that is waited for, by the token that fprintd-aurora gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scan(String);

/// What the helper says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    /// It wants an answer. What is written may be seen with `echo` only.
    Asks {
        /// PAM's words, like `Password: `.
        question: String,
        /// Whether it is no secret.
        echo: bool,
    },
    /// Something to know, like that a finger is waited for.
    Tells(String),
    /// A password can end this scan, with [`Agent::use_password`].
    Scans(Scan),
    /// Something that went wrong, from PAM.
    Warns(String),
    /// It is them, and polkitd knows.
    Right,
    /// It is not. The conversation is over.
    Wrong,
}

/// One attempt at proving who somebody is. It ends when this and what answers it are dropped.
#[derive(Debug)]
pub struct Attempt {
    wire: Arc<Async<UnixStream>>,
    read: Vec<u8>,
}

/// Answers the helper.
#[derive(Clone, Debug)]
pub struct Answers(Arc<Async<UnixStream>>);

impl Attempt {
    /// Has the helper ask whether it is the user of this name.
    pub async fn start(helper: &Path, user: &str, cookie: &str) -> io::Result<Self> {
        let wire = Arc::new(Async::<UnixStream>::connect(helper).await?);
        write(&wire, &[user, "\n", cookie, "\n"])?;
        Ok(Self { wire, read: Vec::new() })
    }

    /// What answers it.
    pub fn answers(&self) -> Answers {
        Answers(self.wire.clone())
    }

    /// The next thing it says, or an error when it has ended without a word.
    pub async fn next(&mut self) -> io::Result<Said> {
        loop {
            if let Some(end) = self.read.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = self.read.drain(..=end).collect();
                return Ok(said(&line[..end]));
            }
            if self.read.len() > LONGEST_LINE {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let mut some = [0; 1024];
            match self.wire.read_with(|mut wire| wire.read(&mut some)).await? {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                count => self.read.extend_from_slice(&some[..count]),
            }
        }
    }
}

impl Answers {
    /// Gives it the answer to what it has asked.
    pub fn send(&self, answer: &str) -> io::Result<()> {
        write(&self.0, &[answer, "\n"])
    }
}

/// Writes all of it at once, without a copy. The helper reads each line before it asks for another, so there is room.
fn write(wire: &Async<UnixStream>, parts: &[&str]) -> io::Result<()> {
    let slices: Vec<_> = parts.iter().map(|part| IoSlice::new(part.as_bytes())).collect();
    let all: usize = parts.iter().map(|part| part.len()).sum();
    match wire.get_ref().write_vectored(&slices)? {
        written if written == all => Ok(()),
        _ => Err(io::ErrorKind::WriteZero.into()),
    }
}

fn said(line: &[u8]) -> Said {
    let line = plain(line);
    let (kind, text) = line.split_once(' ').unwrap_or((&line, ""));
    let text = text.to_owned();
    match kind {
        "PAM_PROMPT_ECHO_OFF" => Said::Asks { question: text, echo: false },
        "PAM_PROMPT_ECHO_ON" => Said::Asks { question: text, echo: true },
        "PAM_TEXT_INFO" => match text.strip_prefix(TOKEN).map(str::trim) {
            // It becomes a part of an object's path.
            Some(token) if !token.is_empty() && token.bytes().all(|it| it.is_ascii_alphanumeric() || it == b'_') => {
                Said::Scans(Scan(token.into()))
            }
            _ => Said::Tells(text),
        },
        "PAM_ERROR_MSG" => Said::Warns(text),
        "SUCCESS" => Said::Right,
        _ => Said::Wrong,
    }
}

/// The helper writes a line as `g_strescape` does: a backslash before a letter, or before the number of a byte in up to
/// three octal digits.
fn plain(line: &[u8]) -> String {
    let mut bytes = Vec::with_capacity(line.len());
    let mut rest = line.iter().copied().peekable();
    while let Some(byte) = rest.next() {
        if byte != b'\\' {
            bytes.push(byte);
            continue;
        }
        match rest.next() {
            Some(digit @ b'0'..=b'7') => {
                let mut number = u32::from(digit - b'0');
                for _ in 0..2 {
                    let Some(digit) = rest.next_if(|next| (b'0'..=b'7').contains(next)) else { break };
                    number = number * 8 + u32::from(digit - b'0');
                }
                bytes.push(number as u8);
            }
            Some(b'n') => bytes.push(b'\n'),
            Some(b't') => bytes.push(b'\t'),
            // Nothing that moves back is of any use in a dialog.
            Some(b'b' | b'f' | b'r' | b'v') | None => {}
            Some(other) => bytes.push(other),
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use zbus::zvariant::ObjectPath;

    use super::*;
    use crate::bus::tests::{answer, private};

    #[test]
    fn a_line_of_the_helpers_is_what_pam_said() {
        let asks = |question: &str, echo| Said::Asks { question: question.into(), echo };
        assert_eq!(said(b"PAM_PROMPT_ECHO_OFF Password: "), asks("Password: ", false));
        assert_eq!(said(b"PAM_PROMPT_ECHO_ON Contrase\\303\\261a:"), asks("Contraseña:", true));
        assert_eq!(said(b"PAM_TEXT_INFO a \\\"finger\\\"\\n\\\\1234"), Said::Tells("a \"finger\"\n\\1234".into()));
        let scan = |token: &str| Said::Scans(Scan(token.into()));
        assert_eq!(said(b"PAM_TEXT_INFO fprintd:password-switch:a1_B"), scan("a1_B"));
        assert!(matches!(said(b"PAM_TEXT_INFO fprintd:password-switch:../a"), Said::Tells(_)));
        assert!(matches!(said(b"PAM_TEXT_INFO fprintd:password-switch:"), Said::Tells(_)));
        assert_eq!(said(b"PAM_ERROR_MSG no\\1234\\"), Said::Warns("noS4".into()));
        assert_eq!((said(b"SUCCESS"), said(b"FAILURE"), said(b"SUCCESSOR")), (Said::Right, Said::Wrong, Said::Wrong));
    }

    const SOON: Duration = Duration::from_millis(300);

    fn is_late(started: &zbus::Result<(Agent, Events)>) {
        assert!(matches!(started, Err(zbus::Error::InputOutput(error)) if error.kind() == io::ErrorKind::TimedOut));
    }

    /// Calls of this member get no answer during the first start. That has to end, and the next one has to register.
    fn is_begun_anew(silent: &str) {
        private(async |address| {
            let service = Builder::address(address).unwrap().build().await.unwrap();
            let mut calls = MessageStream::from(&service);
            service.request_name("org.freedesktop.login1").await.unwrap();
            service.request_name(POLKIT).await.unwrap();
            let is_silent = Cell::new(true);
            let serves = async {
                while let Some(Ok(call)) = calls.next().await {
                    let header = call.header();
                    let Some(member) = header.member().filter(|_| call.message_type() == Type::MethodCall) else {
                        continue;
                    };
                    if member.as_str() == silent && is_silent.get() {
                        continue;
                    }
                    let path = |path| ObjectPath::try_from(path).unwrap();
                    let answer = match member.as_str() {
                        "GetUser" => answer(&call, &path("/user")),
                        "Get" => answer(&call, &Value::from(("c7", path("/session")))),
                        "RegisterAuthenticationAgent" => answer(&call, &()),
                        other => panic!("{other}"),
                    };
                    service.send(&answer).await.unwrap();
                }
                panic!("the bus is gone");
            };
            let starts = async {
                let places = Places { bus: Some(address.into()), ..Places::default() };
                is_late(&Agent::start_within(&places, SOON).await);
                is_silent.set(false);
                let (agent, events) = Agent::start(&places).await.unwrap();
                assert_eq!((&*agent.session, events.owner), ("c7", service.unique_name().map(ToString::to_string)));
            };
            future::or(starts, serves).await;
        });
    }

    #[test]
    fn a_start_that_logind_does_not_answer_is_begun_anew() {
        is_begun_anew("GetUser");
        is_begun_anew("Get");
    }

    #[test]
    fn a_start_that_polkit_does_not_answer_is_begun_anew() {
        is_begun_anew("RegisterAuthenticationAgent");
    }

    #[test]
    fn a_bus_that_takes_no_connection_is_not_waited_for() {
        private(async |_| {
            let folder = tempfile::tempdir().unwrap();
            let socket = folder.path().join("bus");
            let _silent = std::os::unix::net::UnixListener::bind(&socket).unwrap();
            let places = Places { bus: Some(format!("unix:path={}", socket.display())), ..Places::default() };
            is_late(&Agent::start_within(&places, SOON).await);
        });
    }
}
