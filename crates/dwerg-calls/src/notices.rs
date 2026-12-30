//! What whoever shows notifications says of them, and of which.
//!
//! A number alone names none: whoever shows notifications after a restart begins to count again, and gives a number once
//! more to somebody else. So one is known by the connection that shows it and its number ([`Shown`]). What is said before the
//! answer with the number has come is kept under the question ([`Early`]).

use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};

use zbus::{Message, message::Type};

use crate::signals::new_owner;

/// The name of whoever shows notifications, which is that of the interface as well.
pub const NAME: &str = "org.freedesktop.Notifications";
/// Where it answers.
pub const PATH: &str = "/org/freedesktop/Notifications";

/// The longest token to let an app come to the front, in bytes.
const MAX_TOKEN: usize = 1024;
/// The longest name of a button, in bytes.
const MAX_KEY: usize = 255;

/// A notification that is shown, or none by default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Shown {
    by: Arc<str>,
    number: u32,
}

impl Shown {
    /// The one of this number of a connection.
    pub fn new(by: &str, number: u32) -> Self {
        if number == 0 { Self::default() } else { Self { by: by.into(), number } }
    }

    /// The one that an answer to `Notify` gives the number of.
    pub fn answered(answer: &Message) -> zbus::Result<Self> {
        let by = answer.header().sender().map(ToString::to_string).unwrap_or_default();
        Ok(Self::new(&by, answer.body().deserialize()?))
    }

    /// Whether there is none.
    pub fn is_none(&self) -> bool {
        self.number == 0
    }

    /// The connection that shows it.
    pub fn by(&self) -> &str {
        &self.by
    }

    /// Its number there.
    pub fn number(&self) -> u32 {
        self.number
    }

    /// What this connection has to be told to put another one in its place: 0 for one that somebody else has shown.
    pub fn number_at(&self, who: &str) -> u32 {
        if *self.by == *who { self.number } else { 0 }
    }
}

/// What is said of a notification of whoever shows them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    /// A button of it was pressed.
    Pressed {
        /// The name of the button.
        key: String,
        /// What lets an app come to the front, or nothing.
        token: String,
    },
    /// It is gone.
    Closed,
}

/// What a message of [`crate::signals::hear_from`] says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum News {
    /// Somebody else shows notifications now, or nobody. All that there were have gone.
    Another(String),
    /// Of the one with this number.
    Of(u32, Said),
}

/// Reads what whoever shows notifications says. A token comes right before the press that it is of.
#[derive(Debug, Default)]
pub struct Reader(Option<(u32, String)>);

impl Reader {
    /// What a signal says, if that is something.
    pub fn read(&mut self, message: &Message) -> Option<News> {
        if message.message_type() != Type::Signal {
            return None;
        }
        if let Some((_, new)) = new_owner(message).filter(|(name, _)| name == NAME) {
            self.0 = None;
            return Some(News::Another(new));
        }
        let (header, body) = (message.header(), message.body());
        match header.member()?.as_str() {
            "ActivationToken" => {
                self.0 = body.deserialize().ok().filter(|(_, token): &(_, String)| token.len() <= MAX_TOKEN);
                None
            }
            "ActionInvoked" => {
                let (number, key): (u32, String) = body.deserialize().ok()?;
                let token = self.0.take_if(|(of, _)| *of == number).map(|(_, token)| token).unwrap_or_default();
                (key.len() <= MAX_KEY).then_some(News::Of(number, Said::Pressed { key, token }))
            }
            "NotificationClosed" => {
                let (number, _): (u32, u32) = body.deserialize().ok()?;
                Some(News::Of(number, Said::Closed))
            }
            _ => None,
        }
    }
}

/// How much is kept of notifications that can be any.
const MAX_OTHERS: usize = 4096;
/// How much is kept of the one that is expected.
const MAX_OWN: usize = 64;

/// What is said between a question to show a notification and its answer, which brings the number.
///
/// What is said first of a number is never given up for another one: once there is no room, what is not kept is known to be
/// missing. The number that is expected has a place of its own, which nothing that is said of others can fill.
#[derive(Debug, Default)]
pub struct Early {
    expected: u32,
    own: Vec<Said>,
    others: HashMap<u32, VecDeque<Said>>,
    count: usize,
    is_missed: bool,
}

impl Early {
    /// Before the answer to a question that names a number, or 0.
    pub fn expecting(number: u32) -> Self {
        Self { expected: number, ..Self::default() }
    }

    /// Keeps what is said of a number.
    pub fn put(&mut self, number: u32, said: Said) {
        if number == self.expected {
            if self.own.len() < MAX_OWN {
                self.own.push(said);
            }
        } else if self.count < MAX_OTHERS {
            self.count += 1;
            self.others.entry(number).or_default().push_back(said);
        } else if !self.others.contains_key(&number) {
            self.is_missed = true;
        }
    }

    /// What was said of the number that the answer has, in its order, or nothing when that is not known.
    pub fn of(mut self, number: u32) -> Option<Vec<Said>> {
        if number == self.expected {
            return Some(self.own);
        }
        match self.others.remove(&number) {
            Some(said) => Some(said.into()),
            None => (!self.is_missed).then(Vec::new),
        }
    }
}
