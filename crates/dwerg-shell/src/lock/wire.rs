//! What the lock or the login screen and the process of its conversation say to each other, over a socket pair: a letter, a
//! length and a text.

use std::{
    io::{self, Read, Write},
    time::Duration,
};

use zeroize::Zeroizing;

/// PAM takes no longer answer (`PAM_MAX_RESP_SIZE`), its zero included.
pub const LONGEST_ANSWER: usize = 511;
/// A module's text can be anything. The rest of a longer one is left out.
const LONGEST_TEXT: usize = 2048;

/// To the conversation.
pub enum Order {
    /// Try once more whether it is the user.
    Begin,
    /// The answer to what was asked.
    Answer(Zeroizing<String>),
    /// Log this user in. Only at the login screen.
    User(String),
    /// Open the session of who was let in, as [`super::login::Session`] writes it. Only at the login screen.
    Open(String),
    /// Forget who was let in: they have a session already. Only at the login screen.
    Leave,
}

/// From the conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    /// It needs an answer, which is only shown while it is written with `echo`.
    Asks { text: String, echo: bool },
    /// Something to know.
    Tells(String),
    /// Something that went wrong.
    Warns(String),
    /// It is not the user, and that is said only after so long.
    Waits(Duration),
    /// It is the user. After [`Order::Open`] the session begins once the login screen has gone, and after
    /// [`Order::Leave`] none does.
    Right,
    /// It is not, or it was not found out.
    Wrong,
    /// There is nothing to find it out with: no module, no reader, no finger that is known.
    Unavailable(String),
}

/// One message as bytes.
fn pack(letter: u8, text: &str) -> Zeroizing<Vec<u8>> {
    let end = text.floor_char_boundary(LONGEST_TEXT);
    let mut bytes = Zeroizing::new(Vec::with_capacity(3 + end));
    bytes.push(letter);
    bytes.extend((end as u16).to_le_bytes());
    bytes.extend(&text.as_bytes()[..end]);
    bytes
}

/// The letter and the length at the start of a message.
pub fn head([letter, low, high]: [u8; 3]) -> io::Result<(u8, usize)> {
    let length = usize::from(u16::from_le_bytes([low, high]));
    if length > LONGEST_TEXT { Err(io::ErrorKind::InvalidData.into()) } else { Ok((letter, length)) }
}

impl Order {
    pub fn pack(&self) -> Zeroizing<Vec<u8>> {
        match self {
            Self::Begin => pack(b'b', ""),
            Self::Answer(text) => pack(b'a', text),
            Self::User(name) => pack(b'u', name),
            Self::Open(session) => pack(b'o', session),
            Self::Leave => pack(b'l', ""),
        }
    }

    /// Waits for the next one.
    pub fn read(mut from: impl Read) -> io::Result<Self> {
        let mut start = [0; 3];
        from.read_exact(&mut start)?;
        let (letter, length) = head(start)?;
        let mut text = Zeroizing::new(vec![0; length]);
        from.read_exact(&mut text)?;
        let text = std::str::from_utf8(&text).map_err(|_| io::ErrorKind::InvalidData)?;
        match letter {
            b'b' => Ok(Self::Begin),
            b'a' => Ok(Self::Answer(Zeroizing::new(text.to_owned()))),
            b'u' => Ok(Self::User(text.to_owned())),
            b'o' => Ok(Self::Open(text.to_owned())),
            b'l' => Ok(Self::Leave),
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    }
}

impl Said {
    pub fn write(&self, mut to: impl Write) -> io::Result<()> {
        let number;
        let (letter, text) = match self {
            Self::Waits(time) => {
                number = time.as_millis().to_string();
                (b'd', number.as_str())
            }
            Self::Asks { text, echo: false } => (b'p', text.as_str()),
            Self::Asks { text, echo: true } => (b'e', text.as_str()),
            Self::Tells(text) => (b't', text.as_str()),
            Self::Warns(text) => (b'w', text.as_str()),
            Self::Right => (b'r', ""),
            Self::Wrong => (b'n', ""),
            Self::Unavailable(text) => (b'u', text.as_str()),
        };
        to.write_all(&pack(letter, text))
    }

    /// The message with this letter.
    pub fn of(letter: u8, text: &[u8]) -> io::Result<Self> {
        let text = String::from_utf8_lossy(text).into_owned();
        Ok(match letter {
            b'p' => Self::Asks { text, echo: false },
            b'e' => Self::Asks { text, echo: true },
            b't' => Self::Tells(text),
            b'w' => Self::Warns(text),
            b'd' => Self::Waits(Duration::from_millis(text.parse().map_err(|_| io::ErrorKind::InvalidData)?)),
            b'r' => Self::Right,
            b'n' => Self::Wrong,
            b'u' => Self::Unavailable(text),
            _ => return Err(io::ErrorKind::InvalidData.into()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_said_is_heard() {
        let asks = |echo| Said::Asks { text: "Contraseña: ".into(), echo };
        let all = [
            asks(true),
            asks(false),
            Said::Tells("a".into()),
            Said::Warns(String::new()),
            Said::Waits(Duration::from_millis(u32::MAX.into())),
            Said::Right,
            Said::Wrong,
            Said::Unavailable("b".into()),
        ];
        for said in all {
            let mut bytes = Vec::new();
            said.write(&mut bytes).unwrap();
            let (letter, length) = head([bytes[0], bytes[1], bytes[2]]).unwrap();
            assert_eq!(length, bytes.len() - 3);
            assert_eq!(Said::of(letter, &bytes[3..]).unwrap(), said);
        }
        let long = "é".repeat(LONGEST_TEXT);
        assert_eq!(pack(b't', &long).len(), 3 + LONGEST_TEXT);
        assert!(matches!(Order::read(&**Order::Begin.pack()), Ok(Order::Begin)));
        let answer = Order::Answer(Zeroizing::new("ß".into())).pack();
        assert!(matches!(Order::read(&**answer), Ok(Order::Answer(text)) if *text == "ß"));
        let user = Order::User("kai".into()).pack();
        assert!(matches!(Order::read(&**user), Ok(Order::User(name)) if name == "kai"));
        let open = Order::Open("{}".into()).pack();
        assert!(matches!(Order::read(&**open), Ok(Order::Open(session)) if session == "{}"));
        assert!(matches!(Order::read(&**Order::Leave.pack()), Ok(Order::Leave)));
    }

    #[test]
    fn anything_else_is_an_error() {
        for bytes in [&b"x\0\0"[..], b"a\x02\0\xff\xff", b"a\x02\0a", b"a\xff\xff", b"b", b""] {
            assert!(Order::read(bytes).is_err(), "{bytes:?}");
        }
        assert!(Said::of(b'a', b"").is_err() && Said::of(b'd', b"-1").is_err());
    }
}
