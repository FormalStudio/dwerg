//! A stranger on the bus that answers in the place of the one that was asked.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
#![allow(clippy::disallowed_methods, reason = "this process has nothing to protect what it starts from")]

use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    time::Duration,
};

use async_io::{Timer, block_on};
use dwerg_calls::{call, is_from, owner};
use futures_lite::{StreamExt, future::or};
use zbus::{Connection, Message, MessageStream, connection::Builder, message::Type};

const NAME: &str = "org.example.Asked";
const METHOD: [&str; 3] = ["/", "org.example.Asked", "Ask"];

struct Bus(Child, String);

impl Bus {
    fn start() -> Self {
        let mut daemon = Command::new("dbus-daemon");
        daemon.args(["--session", "--nofork", "--print-address"]).stdout(Stdio::piped());
        let mut daemon = daemon.spawn().unwrap();
        let mut address = String::new();
        BufReader::new(daemon.stdout.take().unwrap()).read_line(&mut address).unwrap();
        Self(daemon, address.trim().to_owned())
    }

    fn connects(&self) -> Connection {
        block_on(Builder::address(&*self.1).unwrap().build()).unwrap()
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

/// Calls who has the name, has `answers` send what it likes once that has the call, and returns what came back within a while.
fn asks(bus: &Bus, answers: impl AsyncFnOnce(&Connection, &Message)) -> Option<Result<String, zbus::Error>> {
    let (asked, asks) = (bus.connects(), bus.connects());
    let mut calls = MessageStream::from(&asked);
    block_on(asked.request_name(NAME)).unwrap();
    let answer = async {
        let reply = call(&asks, NAME, METHOD, &()).await;
        Some(reply.and_then(|reply| reply.body().deserialize::<String>()))
    };
    let others = async {
        loop {
            let call = calls.next().await.unwrap().unwrap();
            if call.message_type() == Type::MethodCall {
                answers(&asked, &call).await;
                break;
            }
        }
        Timer::after(Duration::from_secs(5)).await;
        None
    };
    block_on(or(answer, others))
}

#[test]
fn the_answer_is_from_who_was_asked() {
    let bus = Bus::start();
    let said = asks(&bus, async |asked, call| asked.reply(&call.header(), &("theirs",)).await.unwrap());
    assert_eq!(said.unwrap().unwrap(), "theirs");
    let said = asks(&bus, async |asked, call| {
        asked.reply_error(&call.header(), "org.example.No", &("no",)).await.unwrap();
    });
    assert!(matches!(said, Some(Err(zbus::Error::MethodError(name, ..))) if name.as_str() == "org.example.No"));
}

#[test]
fn a_stranger_does_not_answer_for_who_was_asked() {
    let bus = Bus::start();
    let stranger = bus.connects();
    let said = asks(&bus, async |_, call| stranger.reply(&call.header(), &("forged",)).await.unwrap());
    assert!(matches!(said, Some(Err(zbus::Error::Failure(_)))), "{said:?}");
    let said = asks(&bus, async |_, call| {
        stranger.reply_error(&call.header(), "org.example.No", &("forged",)).await.unwrap();
    });
    assert!(matches!(said, Some(Err(zbus::Error::Failure(_)))), "{said:?}");
}

#[test]
fn a_call_ends_with_who_was_asked() {
    let bus = Bus::start();
    let said = asks(&bus, async |asked, _| asked.clone().close().await.unwrap());
    assert!(matches!(said, Some(Err(zbus::Error::MethodError(..)))), "{said:?}");
}

#[test]
fn a_name_has_an_owner_or_none_and_a_message_is_from_the_owner_only() {
    let bus = Bus::start();
    let (one, other) = (bus.connects(), bus.connects());
    assert_eq!(block_on(owner(&other, NAME)).unwrap(), None);
    let signal = |from: &Connection| {
        let signal = Message::signal("/", NAME, "Said").unwrap().sender(from.unique_name().unwrap()).unwrap();
        signal.build(&()).unwrap()
    };
    assert!(!block_on(is_from(&other, &signal(&one), NAME)));
    block_on(one.request_name(NAME)).unwrap();
    assert_eq!(block_on(owner(&other, NAME)).unwrap().as_ref(), one.unique_name());
    assert!(block_on(is_from(&other, &signal(&one), NAME)));
    assert!(!block_on(is_from(&other, &signal(&other), NAME)));
    assert!(block_on(call(&other, "org.example.Nobody", METHOD, &())).is_err());
}
