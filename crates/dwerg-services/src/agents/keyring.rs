//! The prompter of `gnome-keyring` and of everything else that asks with gcr, in the place of `gcr-prompter`. Must never have
//! a password on the bus as it is: it goes as gcr's `sx-aes-1` has it
//! (<https://gnome.pages.gitlab.gnome.org/gcr/gcr-4/class.SecretExchange.html>), Diffie-Hellman over the group of 1536 bits
//! of RFC 3526, HKDF with SHA-256 and AES with 128 bits.
//!
//! A program begins with the path of an object of its own. The prompter calls it back there when it is its turn, and again
//! with each answer, until the program stops. What a prompt says is told once and stays until it is told anew.

use std::{
    collections::{HashMap, VecDeque},
    sync::LazyLock,
    time::Duration,
};

use aes::Aes128;
use async_channel::{Receiver, Sender};
use async_io::Timer;
use base64::{Engine, prelude::BASE64_STANDARD};
use cbc::cipher::{BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
use futures_lite::future;
use hkdf::Hkdf;
use num_bigint::BigUint;
use sha2::Sha256;
use zbus::{
    Connection,
    fdo::{self, RequestNameFlags, RequestNameReply},
    interface,
    message::{Flags, Header, Message},
    names::OwnedUniqueName,
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};
use zeroize::Zeroizing;

use super::{Answer, Asker, CANCEL, Check, Field, Kind, PASSWORD, Pending, Question, leaves};

/// The one of the whole session, and the one that gcr has for a program's own prompts.
pub const NAMES: [&str; 2] = ["org.gnome.keyring.SystemPrompter", "org.gnome.keyring.PrivatePrompter"];
const PATH: &str = "/org/gnome/keyring/Prompter";
const CALLBACK: &str = "org.gnome.keyring.internal.Prompter.Callback";
/// How many programs can wait for their turn.
const MOST: usize = 64;
/// How long a program can take between being told and what it does next. gcr's prompter lets go of a program that has not
/// taken `PromptReady` within GDBus's default for a call, which is this.
pub const PATIENCE: Duration = Duration::from_secs(25);

const CONTINUE: &str = "Continue";
const CONFIRM_PASSWORD: &str = "Confirm Password";
const DIFFERENT: &str = "The passwords do not match.";

type Properties = HashMap<String, OwnedValue>;
/// A program and its object.
type Who = (OwnedUniqueName, OwnedObjectPath);

enum What {
    Begin,
    Perform { is_password: bool, properties: Properties, exchange: String },
    Stop,
}

/// Every call is answered at once. What comes of it is told to the program's object.
struct Prompter(Sender<(Who, What)>);

impl Prompter {
    fn tell(&self, header: &Header<'_>, path: OwnedObjectPath, what: What) -> fdo::Result<()> {
        let sender = header.sender().ok_or_else(|| fdo::Error::Failed("nobody has sent this".into()))?;
        self.0.try_send(((sender.to_owned().into(), path), what)).map_err(|error| fdo::Error::Failed(error.to_string()))
    }
}

#[interface(name = "org.gnome.keyring.internal.Prompter")]
impl Prompter {
    fn begin_prompting(&self, callback: OwnedObjectPath, #[zbus(header)] header: Header<'_>) -> fdo::Result<()> {
        self.tell(&header, callback, What::Begin)
    }

    fn perform_prompt(
        &self,
        callback: OwnedObjectPath,
        kind: &str,
        properties: Properties,
        exchange: String,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        let is_password = match kind {
            "password" => true,
            "confirm" => false,
            _ => return Err(fdo::Error::InvalidArgs("only password and confirm".into())),
        };
        self.tell(&header, callback, What::Perform { is_password, properties, exchange })
    }

    fn stop_prompting(&self, callback: OwnedObjectPath, #[zbus(header)] header: Header<'_>) -> fdo::Result<()> {
        self.tell(&header, callback, What::Stop)
    }
}

/// A program that has begun.
struct Prompt {
    who: Who,
    properties: Properties,
    exchange: Exchange,
    is_password: bool,
    asks: Option<Pending>,
    previous: Option<Pending>,
    caller: Option<String>,
    /// When it has taken too long. Never while the user is asked.
    late: Timer,
}

enum Happened {
    Told(Who, What),
    Answered(Option<Answer>),
    Left,
    Late,
}

/// Answers to the names of gcr's prompter for as long as the bus is there. Of several programs that ask at a time each waits
/// for the one before. That one loses its turn when it does nothing for `patience`, which is [`PATIENCE`].
pub async fn serve(bus: &Connection, asker: &Asker, patience: Duration) -> zbus::Result<()> {
    let (tells, told) = async_channel::unbounded();
    bus.object_server().at(PATH, Prompter(tells)).await?;
    for name in NAMES {
        // The login's process has them for the time before this one, and has them again after it.
        let flags = RequestNameFlags::ReplaceExisting.into();
        match bus.request_name_with_flags(name, flags).await? {
            RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner => {}
            _ => tracing::warn!("another program has {name}, so that one asks for the keyring"),
        }
    }
    let mut queue: VecDeque<Prompt> = VecDeque::new();
    loop {
        let happened = match queue.front_mut() {
            Some(front) => front.next(bus, &told).await,
            None => told.recv().await.ok().map(|(who, what)| Happened::Told(who, what)),
        };
        let Some(happened) = happened else { return Ok(()) };
        let front = queue.front().map(|front| front.who.clone());
        match happened {
            Happened::Told(who, What::Begin) => {
                if queue.len() < MOST && !queue.iter().any(|prompt| prompt.who == who) {
                    queue.push_back(Prompt::new(who)?);
                } else {
                    call(bus, &who, "PromptDone", &()).await?;
                }
            }
            Happened::Told(who, What::Perform { is_password, properties, exchange }) => {
                // Only the first has been told that it can.
                let Some(prompt) = queue.front_mut().filter(|front| front.who == who) else { continue };
                if prompt.exchange.receive(&exchange).is_none() {
                    tracing::warn!("a program asks for a password in a way that is not known");
                    queue.pop_front();
                    call(bus, &who, "PromptDone", &()).await?;
                } else {
                    prompt.properties.extend(properties);
                    prompt.is_password = is_password;
                    prompt.caller = crate::live::identity(bus, who.0.as_str()).await;
                    prompt.ask(asker, None);
                }
            }
            Happened::Told(who, What::Stop) => {
                queue.retain(|prompt| prompt.who != who);
                call(bus, &who, "PromptDone", &()).await?;
            }
            Happened::Answered(answer) => {
                if let Some(prompt) = queue.front_mut() {
                    prompt.answered(answer, bus, asker, patience).await?;
                }
            }
            Happened::Left => drop(queue.pop_front()),
            Happened::Late => {
                if let Some(prompt) = queue.pop_front() {
                    tracing::warn!("a program that asks for a password does not go on, so it is the next one's turn");
                    call(bus, &prompt.who, "PromptDone", &()).await?;
                }
            }
        }
        if let Some(next) = queue.front_mut().filter(|next| front.as_ref() != Some(&next.who)) {
            let nothing = HashMap::<&str, Value<'_>>::new();
            call(bus, &next.who, "PromptReady", &("", nothing, next.exchange.text(None)?)).await?;
            next.late = Timer::after(patience);
        }
    }
}

/// Calls a program back and waits for nothing: one that hangs would keep every other from asking.
async fn call<B>(bus: &Connection, who: &Who, method: &str, body: &B) -> zbus::Result<()>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    let message = Message::method_call(&who.1, method)?.destination(&who.0)?.interface(CALLBACK)?;
    bus.send(&message.with_flags(Flags::NoReplyExpected)?.build(body)?).await
}

impl Prompt {
    fn new(who: Who) -> zbus::Result<Self> {
        let exchange = Exchange::new()?;
        Ok(Self {
            who,
            properties: Properties::new(),
            exchange,
            is_password: false,
            asks: None,
            previous: None,
            caller: None,
            late: Timer::never(),
        })
    }

    async fn next(&mut self, bus: &Connection, told: &Receiver<(Who, What)>) -> Option<Happened> {
        let told = async { told.recv().await.ok().map(|(who, what)| Happened::Told(who, what)) };
        let answered = async {
            match &mut self.asks {
                Some(asks) => Some(Happened::Answered(asks.answer().await)),
                None => future::pending().await,
            }
        };
        let left = async {
            leaves(bus, &self.who.0).await;
            Some(Happened::Left)
        };
        let late = async {
            (&mut self.late).await;
            Some(Happened::Late)
        };
        future::or(told, future::or(answered, future::or(left, late))).await
    }

    fn text(&self, name: &str) -> String {
        self.properties.get(name).and_then(|value| <&str>::try_from(value).ok()).unwrap_or_default().to_owned()
    }

    fn is(&self, name: &str) -> bool {
        self.properties.get(name).is_some_and(|value| matches!(**value, Value::Bool(true)))
    }

    /// A button's label. GTK has a line under the letter after a `_`.
    fn label(&self, name: &str, otherwise: &str) -> String {
        let label = self.text(name).replacen('_', "", 1);
        if label.is_empty() { otherwise.into() } else { label }
    }

    fn ask(&mut self, asker: &Asker, note: Option<&str>) {
        self.late = Timer::never();
        let replaces = self.previous.take().map(Pending::replaced);
        let is_new = self.is_password && self.is("password-new");
        let field = |label: &str| Field { label: label.into(), hidden: true, ..Field::default() };
        let written: &[&str] = match self.is_password {
            true if is_new => &[PASSWORD, CONFIRM_PASSWORD],
            true => &[PASSWORD],
            false => &[],
        };
        let choice = self.text("choice-label").replacen('_', "", 1);
        let warning = Some(self.text("warning")).filter(|warning| !warning.is_empty());
        self.asks = Some(
            asker.ask(Question {
                replaces,
                caller: self.caller.clone(),
                kind: match self.is_password {
                    true if is_new => Kind::NewPassword,
                    true => Kind::Unlock,
                    false => Kind::Confirm,
                },
                title: self.text("message"),
                message: self.text("description"),
                note: note.map(Into::into).or(warning),
                fields: written.iter().copied().map(field).collect(),
                checks: (!choice.is_empty())
                    .then(|| Check { label: choice, on: self.is("choice-chosen") })
                    .into_iter()
                    .collect(),
                choices: vec![self.label("continue-label", CONTINUE)],
                cancel: Some(self.label("cancel-label", CANCEL)),
                ..Question::default()
            }),
        );
    }

    async fn answered(
        &mut self,
        answer: Option<Answer>,
        bus: &Connection,
        asker: &Asker,
        patience: Duration,
    ) -> zbus::Result<()> {
        self.previous = self.asks.take();
        self.late = Timer::after(patience);
        let mut told = HashMap::new();
        let Some(mut answer) = answer else {
            return call(bus, &self.who, "PromptReady", &("no", told, self.exchange.text(None)?)).await;
        };
        if !self.text("choice-label").is_empty() {
            let on = answer.is_on(0);
            told.insert("choice-chosen", wrapped(on.into()));
            self.properties.insert("choice-chosen".into(), on.into());
        }
        let secret = self.is_password.then(|| answer.take(0));
        if let Some(secret) = secret.as_ref().filter(|_| self.is("password-new")) {
            if **secret != *answer.take(1) {
                self.ask(asker, Some(DIFFERENT));
                return Ok(());
            }
            // gcr promises 0 for no password and more for any other one.
            told.insert("password-strength", wrapped(i32::from(!secret.is_empty()).into()));
        }
        let text = self.exchange.text(secret.as_ref().map(|secret| secret.as_str()))?;
        call(bus, &self.who, "PromptReady", &("yes", told, text)).await
    }
}

/// gcr reads what it is told only from a variant in the variant, though it does not send its own that way.
fn wrapped(value: Value<'_>) -> Value<'_> {
    Value::Value(Box::new(value))
}

/// What both ends of `sx-aes-1` begin with.
const PROTOCOL: &str = "[sx-aes-1]";

/// The group of 1536 bits of RFC 3526, whose generator is 2.
static PRIME: LazyLock<BigUint> = LazyLock::new(|| {
    BigUint::from_bytes_be(&[
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xc9, 0x0f, 0xda, 0xa2, 0x21, 0x68, 0xc2, 0x34, 0xc4, 0xc6,
        0x62, 0x8b, 0x80, 0xdc, 0x1c, 0xd1, 0x29, 0x02, 0x4e, 0x08, 0x8a, 0x67, 0xcc, 0x74, 0x02, 0x0b, 0xbe, 0xa6,
        0x3b, 0x13, 0x9b, 0x22, 0x51, 0x4a, 0x08, 0x79, 0x8e, 0x34, 0x04, 0xdd, 0xef, 0x95, 0x19, 0xb3, 0xcd, 0x3a,
        0x43, 0x1b, 0x30, 0x2b, 0x0a, 0x6d, 0xf2, 0x5f, 0x14, 0x37, 0x4f, 0xe1, 0x35, 0x6d, 0x6d, 0x51, 0xc2, 0x45,
        0xe4, 0x85, 0xb5, 0x76, 0x62, 0x5e, 0x7e, 0xc6, 0xf4, 0x4c, 0x42, 0xe9, 0xa6, 0x37, 0xed, 0x6b, 0x0b, 0xff,
        0x5c, 0xb6, 0xf4, 0x06, 0xb7, 0xed, 0xee, 0x38, 0x6b, 0xfb, 0x5a, 0x89, 0x9f, 0xa5, 0xae, 0x9f, 0x24, 0x11,
        0x7c, 0x4b, 0x1f, 0xe6, 0x49, 0x28, 0x66, 0x51, 0xec, 0xe4, 0x5b, 0x3d, 0xc2, 0x00, 0x7c, 0xb8, 0xa1, 0x63,
        0xbf, 0x05, 0x98, 0xda, 0x48, 0x36, 0x1c, 0x55, 0xd3, 0x9a, 0x69, 0x16, 0x3f, 0xa8, 0xfd, 0x24, 0xcf, 0x5f,
        0x83, 0x65, 0x5d, 0x23, 0xdc, 0xa3, 0xad, 0x96, 0x1c, 0x62, 0xf3, 0x56, 0x20, 0x85, 0x52, 0xbb, 0x9e, 0xd5,
        0x29, 0x07, 0x70, 0x96, 0x96, 0x6d, 0x67, 0x0c, 0x35, 0x4e, 0x4a, 0xbc, 0x98, 0x04, 0xf1, 0x74, 0x6c, 0x08,
        0xca, 0x23, 0x73, 0x27, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    ])
});

fn random<const COUNT: usize>() -> zbus::Result<Zeroizing<[u8; COUNT]>> {
    let mut bytes = Zeroizing::new([0; COUNT]);
    getrandom::fill(&mut *bytes).map_err(|error| zbus::Error::Failure(error.to_string()))?;
    Ok(bytes)
}

/// The prompter's end of an exchange.
struct Exchange {
    private: BigUint,
    /// The one that both ends have, once the other one has said its part.
    key: Option<Zeroizing<[u8; 16]>>,
}

impl Exchange {
    fn new() -> zbus::Result<Self> {
        Ok(Self { private: BigUint::from_bytes_be(&*random::<192>()?), key: None })
    }

    /// Takes the other end's part. Nothing when it is none.
    fn receive(&mut self, text: &str) -> Option<()> {
        let mut lines = text.lines().map(str::trim);
        lines.find(|line| *line == PROTOCOL)?;
        let public = lines.find_map(|line| line.strip_prefix("public="))?;
        let public = BigUint::from_bytes_be(&BASE64_STANDARD.decode(public).ok()?);
        // With these everybody would know the key.
        if public < BigUint::from(2u8) || public >= &*PRIME - 1u8 {
            return None;
        }
        // gcr takes it without the zeros it can begin with.
        let shared = Zeroizing::new(public.modpow(&self.private, &PRIME).to_bytes_be());
        let mut key = Zeroizing::new([0; 16]);
        Hkdf::<Sha256>::new(None, &shared).expand(&[], &mut *key).ok()?;
        self.key = Some(key);
        Some(())
    }

    /// Our part, with a secret if there is one.
    fn text(&self, secret: Option<&str>) -> zbus::Result<String> {
        self.text_with(secret, &*random()?)
    }

    fn text_with(&self, secret: Option<&str>, iv: &[u8; 16]) -> zbus::Result<String> {
        let public = BigUint::from(2u8).modpow(&self.private, &PRIME);
        let mut text = format!("{PROTOCOL}\npublic={}\n", BASE64_STANDARD.encode(public.to_bytes_be()));
        if let Some(secret) = secret {
            let key = self.key.as_ref().ok_or_else(|| zbus::Error::Failure("there is no key yet".into()))?;
            let cipher = cbc::Encryptor::<Aes128>::new((&**key).into(), iv.into());
            let hidden = cipher.encrypt_padded_vec_mut::<Pkcs7>(secret.as_bytes());
            text.push_str(&format!("secret={}\niv={}\n", BASE64_STANDARD.encode(&hidden), BASE64_STANDARD.encode(iv)));
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What gcr 4.4.1 has sent to this private key, with `hunter2` in it. What both ends share begins with a zero in the
    /// second one.
    const OF_GCR: [[&str; 3]; 2] = [
        [
            "C+TJ4yh4A2nEB5P5DAUPJv4XjQeRYNM1GDpopAMajisg2tA0SlsXUvA56+jXNy/IFkekD7y62c3msx0L79FqSKZ7Bphr3wska+yfZ/tsX0bDVGCmbms4tL2GyC57Uso66LPhpkGg+MZwMyb9KMg9z4b5/Of7kXc/cv6Uuha87XDNhuVK5/4HtyUT9RfYh2GeO4TIhRwTi1M/ttZBvQo0lvZChU/jESVl73ynsZ5dt6Q4KxZzYeJDTziXo8qNQc1g",
            "TmoxlpJF7HLb9k2mdVrpSA==",
            "mK0SdeOAZ/7KKJq3p6qQ/w==",
        ],
        [
            "dU0rno3jObi0hMTWQGG6Lu1fNb7+Oxb1BTMhjgRKMY6S0hGrd7Y20K33XsVFEOeoZWctlH3kvqdGCM6H55tV2vPFRy3cLanDSceiKkpdMemC/jktVmgPgIGssCCXwMmzYLNzq2g5SEBy+UU5qQTzzntshb+eDZY5aQqyUjFYgqbNXgntQV+ed4ve5JVr92boZVe373Ih9ft1TzQT4YfuJlKjY6exGM1TjVsPMR2Hukjfn3wkHFV+gg44II5MFeeV",
            "x5SkpE9kKwJRkyL0m9Jnag==",
            "s0QxCiowgRg3Ql1Z10e5CQ==",
        ],
    ];
    const PRIVATE: [u8; 64] = [
        0x48, 0xc1, 0x40, 0xa1, 0x01, 0x9d, 0xb3, 0x95, 0xb1, 0x22, 0x04, 0x50, 0xb8, 0xe0, 0x2f, 0xc7, 0x7b, 0x72,
        0x10, 0x40, 0x5a, 0x88, 0x6e, 0x73, 0x0c, 0xbf, 0x91, 0x57, 0x3e, 0x8a, 0xe1, 0x24, 0x1a, 0xbe, 0x44, 0xe0,
        0x73, 0x56, 0x0a, 0x91, 0x56, 0x2b, 0xd3, 0x49, 0x4a, 0x27, 0x6e, 0x93, 0x49, 0x75, 0x4f, 0x22, 0x9e, 0x42,
        0xc0, 0xd1, 0x26, 0xe1, 0x7b, 0x20, 0x8d, 0x4e, 0xef, 0xaa,
    ];

    #[test]
    fn a_secret_is_what_gcr_makes_of_it() {
        for [public, secret, iv] in OF_GCR {
            let mut exchange = Exchange { private: BigUint::from_bytes_be(&PRIVATE.repeat(3)), key: None };
            assert!(exchange.text(Some("hunter2")).is_err(), "nobody can read it yet");
            exchange.receive(&format!("[sx-aes-1]\npublic={public}\n")).unwrap();
            let iv = BASE64_STANDARD.decode(iv).unwrap().try_into().unwrap();
            let text = exchange.text_with(Some("hunter2"), &iv).unwrap();
            assert!(text.contains(&format!("\nsecret={secret}\n")), "{text}");
            assert!(!exchange.text(None).unwrap().contains("secret="));
        }
    }

    #[test]
    fn a_part_with_which_everybody_knows_the_key_is_none() {
        let mut exchange = Exchange::new().unwrap();
        let public =
            |number: &BigUint| format!("[sx-aes-1]\npublic={}\n", BASE64_STANDARD.encode(number.to_bytes_be()));
        for weak in [BigUint::ZERO, 1u8.into(), &*PRIME - 1u8, PRIME.clone(), &*PRIME + 1u8] {
            assert!(exchange.receive(&public(&weak)).is_none());
        }
        for text in ["", "public=AAAA", "[sx-aes-1]", "[sx-aes-1]\npublic=?", "[sx-aes-2]\npublic=BBBB"] {
            assert!(exchange.receive(text).is_none(), "{text}");
        }
        assert!(exchange.receive(&public(&2u8.into())).is_some());
    }
}
