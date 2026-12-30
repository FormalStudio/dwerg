//! One login at greetd in a process of its own, which `dwerg-shell --login` runs for the login screen. It asks and answers as
//! [`super::pam`] does for the lock, but the PAM modules run in greetd's process, and it can open the session of who was let in.

use std::{
    io::{self, Read, Write},
    os::unix::net::UnixStream,
};

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::{
    pam,
    wire::{LONGEST_ANSWER, Order, Said},
};

/// Names its socket, in the environment of the login screen's session.
const SOCKET: &str = "GREETD_SOCK";
/// The longest answer is six times as long when every byte of it is escaped.
const ROOM: usize = 6 * LONGEST_ANSWER + 256;
/// A longer reply is not from greetd.
const LONGEST_REPLY: usize = 64 * 1024;

/// What greetd starts after a login, once the login screen has gone.
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    /// The program and its arguments, as words for a shell: greetd joins them with spaces.
    pub cmd: Vec<String>,
    /// `NAME=value`, for PAM too.
    pub env: Vec<String>,
}

impl Session {
    /// What has greetd open it.
    pub fn order(&self) -> io::Result<Order> {
        Ok(Order::Open(serde_json::to_string(self)?))
    }
}

/// From `greetd-ipc(7)`.
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Request<'a> {
    CreateSession { username: &'a str },
    PostAuthMessageResponse { response: Option<&'a str> },
    StartSession(&'a Session),
    CancelSession,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Reply {
    Success,
    Error { error_type: ErrorKind, description: String },
    AuthMessage { auth_message_type: MessageKind, auth_message: String },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ErrorKind {
    Error,
    AuthError,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum MessageKind {
    Visible,
    Secret,
    Info,
    Error,
}

/// Answers each [`Order::User`] from the socket at standard input with one try, until its other end is closed.
pub fn serve() -> io::Result<()> {
    let wire = pam::wire()?;
    let path = std::env::var_os(SOCKET).ok_or_else(|| io::Error::other("greetd did not start the login screen"))?;
    match listen(&wire, &UnixStream::connect(path)?) {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(()),
        ended => ended,
    }
}

fn listen(wire: &UnixStream, greetd: &UnixStream) -> io::Result<()> {
    loop {
        let said = match Order::read(wire)? {
            Order::User(name) => attempt(&name, wire, greetd)?,
            Order::Open(session) => match serde_json::from_str(&session) {
                Ok(session) => outcome(ask(greetd, &Request::StartSession(&session))?),
                Err(error) => Said::Unavailable(format!("no session: {error}")),
            },
            Order::Leave => outcome(ask(greetd, &Request::CancelSession)?),
            // To a question that is not asked any more, or for the lock's.
            Order::Answer(_) | Order::Begin => continue,
        };
        said.write(wire)?;
    }
}

/// Finds out once whether it is the user. An error is of one of the two sockets.
fn attempt(user: &str, wire: &UnixStream, greetd: &UnixStream) -> io::Result<Said> {
    // greetd keeps the one of a process that was ended in the middle of a try, and begins no other then.
    ask(greetd, &Request::CancelSession)?;
    let mut reply = ask(greetd, &Request::CreateSession { username: user })?;
    loop {
        let Reply::AuthMessage { auth_message_type, auth_message: text } = reply else { return Ok(outcome(reply)) };
        let echo = match auth_message_type {
            MessageKind::Info => Err(Said::Tells(text)),
            MessageKind::Error => Err(Said::Warns(text)),
            MessageKind::Secret => Ok(Said::Asks { text, echo: false }),
            MessageKind::Visible => Ok(Said::Asks { text, echo: true }),
        };
        let answer = match echo {
            Err(note) => {
                note.write(wire)?;
                None
            }
            Ok(question) => {
                question.write(wire)?;
                match Order::read(wire)? {
                    Order::Answer(answer) => Some(answer),
                    _ => return Err(io::ErrorKind::InvalidData.into()),
                }
            }
        };
        reply = ask(greetd, &Request::PostAuthMessageResponse { response: answer.as_ref().map(|it| it.as_str()) })?;
    }
}

/// What the end of a request means. Only one of them lets anybody in.
fn outcome(reply: Reply) -> Said {
    match reply {
        Reply::Success => Said::Right,
        Reply::Error { error_type: ErrorKind::AuthError, description } => {
            tracing::info!("not let in: {description}");
            Said::Wrong
        }
        Reply::Error { error_type: ErrorKind::Error, description } => Said::Unavailable(description),
        Reply::AuthMessage { .. } => Said::Unavailable("a question where none belongs".into()),
    }
}

fn ask(mut greetd: &UnixStream, request: &Request) -> io::Result<Reply> {
    // It never grows with an answer in it, which would leave a copy behind.
    let mut bytes = Zeroizing::new(Vec::with_capacity(ROOM));
    bytes.extend([0; 4]);
    serde_json::to_writer(&mut *bytes, request)?;
    let length = u32::try_from(bytes.len() - 4).map_err(io::Error::other)?;
    bytes[..4].copy_from_slice(&length.to_ne_bytes());
    greetd.write_all(&bytes)?;
    let mut length = [0; 4];
    greetd.read_exact(&mut length)?;
    let length = u32::from_ne_bytes(length) as usize;
    if length > LONGEST_REPLY {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut reply = vec![0; length];
    greetd.read_exact(&mut reply)?;
    Ok(serde_json::from_slice(&reply)?)
}

#[cfg(test)]
mod tests {
    use std::thread;

    use serde_json::{Value, json};

    use super::*;
    use crate::lock::wire::head;

    const SECRET: &str = "secret";

    /// greetd that says each of these in turn, and gives what it was asked.
    fn greetd(mut socket: UnixStream, replies: Vec<Value>) -> Vec<Value> {
        replies
            .into_iter()
            .map(|reply| {
                let mut length = [0; 4];
                socket.read_exact(&mut length).unwrap();
                let mut request = vec![0; u32::from_ne_bytes(length) as usize];
                socket.read_exact(&mut request).unwrap();
                let reply = reply.to_string();
                socket.write_all(&(reply.len() as u32).to_ne_bytes()).unwrap();
                socket.write_all(reply.as_bytes()).unwrap();
                serde_json::from_slice(&request).unwrap()
            })
            .collect()
    }

    fn hear(mut wire: &UnixStream) -> Said {
        let mut start = [0; 3];
        wire.read_exact(&mut start).unwrap();
        let (letter, length) = head(start).unwrap();
        let mut text = vec![0; length];
        wire.read_exact(&mut text).unwrap();
        Said::of(letter, &text).unwrap()
    }

    /// Has the login screen say and hear this in turn, and gives what greetd was asked.
    fn talk(replies: Vec<Value>, turns: Vec<Result<Order, Said>>) -> Vec<Value> {
        let (screen, wire) = UnixStream::pair().unwrap();
        let (ours, theirs) = UnixStream::pair().unwrap();
        let daemon = thread::spawn(move || greetd(theirs, replies));
        let login = thread::spawn(move || listen(&wire, &ours));
        for turn in turns {
            match turn {
                Ok(order) => (&screen).write_all(&order.pack()).unwrap(),
                Err(said) => assert_eq!(hear(&screen), said),
            }
        }
        drop(screen);
        assert_eq!(login.join().unwrap().unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        daemon.join().unwrap()
    }

    fn message(kind: &str, text: &str) -> Value {
        json!({"type": "auth_message", "auth_message_type": kind, "auth_message": text})
    }

    fn success() -> Value {
        json!({"type": "success"})
    }

    fn answer(text: &str) -> Result<Order, Said> {
        Ok(Order::Answer(Zeroizing::new(text.into())))
    }

    #[test]
    fn a_login_goes_from_the_name_to_the_session() {
        let session = Session { cmd: vec!["dwerg-session".into()], env: vec!["XDG_VTNR=8".into()] };
        let asked = talk(
            vec![success(), message("info", "Hello"), message(SECRET, "Password: "), success(), success()],
            vec![
                Ok(Order::User("kai".into())),
                Err(Said::Tells("Hello".into())),
                Err(Said::Asks { text: "Password: ".into(), echo: false }),
                answer("pä\"ss"),
                Err(Said::Right),
                Ok(session.order().unwrap()),
                Err(Said::Right),
            ],
        );
        let expected = [
            json!({"type": "cancel_session"}),
            json!({"type": "create_session", "username": "kai"}),
            json!({"type": "post_auth_message_response", "response": null}),
            json!({"type": "post_auth_message_response", "response": "pä\"ss"}),
            json!({"type": "start_session", "cmd": ["dwerg-session"], "env": ["XDG_VTNR=8"]}),
        ];
        assert_eq!(asked, expected);
    }

    #[test]
    fn whoever_has_a_session_already_gets_no_other_one() {
        let asked = talk(
            vec![success(), message(SECRET, "Password: "), success(), success()],
            vec![
                Ok(Order::User("kai".into())),
                Err(Said::Asks { text: "Password: ".into(), echo: false }),
                answer("a"),
                Err(Said::Right),
                Ok(Order::Leave),
                Err(Said::Right),
            ],
        );
        assert_eq!(asked[3], json!({"type": "cancel_session"}));
    }

    #[test]
    fn whoever_is_refused_can_try_again() {
        let error = |kind: &str| json!({"type": "error", "error_type": kind, "description": "why"});
        let question = || Err(Said::Asks { text: "Code".into(), echo: true });
        let asked = talk(
            vec![
                success(),
                message("visible", "Code"),
                error("auth_error"),
                success(),
                message("visible", "Code"),
                error("error"),
            ],
            vec![
                // Of a question from before.
                answer("late"),
                Ok(Order::User("kai".into())),
                question(),
                answer("1"),
                Err(Said::Wrong),
                Ok(Order::User("kai".into())),
                question(),
                answer("2"),
                Err(Said::Unavailable("why".into())),
            ],
        );
        assert_eq!(asked[3], json!({"type": "cancel_session"}));
        assert_eq!(asked[5]["response"], "2");
    }

    #[test]
    fn the_longest_answer_never_moves() {
        let answer = "\u{1}".repeat(LONGEST_ANSWER);
        let request = Request::PostAuthMessageResponse { response: Some(&answer) };
        assert!(4 + serde_json::to_vec(&request).unwrap().len() <= ROOM);
    }

    #[test]
    fn a_session_that_does_not_fit_is_not_opened() {
        let long = Session { cmd: vec!["a".repeat(4096)], env: Vec::new() };
        let (screen, wire) = UnixStream::pair().unwrap();
        let (ours, _theirs) = UnixStream::pair().unwrap();
        (&screen).write_all(&long.order().unwrap().pack()).unwrap();
        thread::spawn(move || listen(&wire, &ours));
        assert!(matches!(hear(&screen), Said::Unavailable(_)));
    }
}
