//! What an app asks the shell for on the user's bus, as it would ask any app: an action of
//! `org.freedesktop.Application`, with the token of the press that it is for. Anybody on the bus can call this, so nothing
//! here says that the user wanted it. That the token does, which only the compositor can read.

use std::collections::HashMap;

use futures_lite::StreamExt;
use zbus::{Connection, Message, MessageStream, connection::Builder, message::Type, zvariant::Value};

use crate::bus::wait_for;

/// Who the shell is on the bus.
pub const NAME: &str = "org.dwerg.Shell";
/// Where it is there.
pub const PATH: &str = "/org/dwerg/Shell";
const APPLICATION: &str = "org.freedesktop.Application";

/// The action that opens the emoji picker.
pub const EMOJI_PICKER: &str = "emoji-picker";

/// The picker an app wants to open with the token of a press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picker {
    /// Emoji and characters.
    Emoji,
    /// Past copies.
    Clipboard,
}

/// No token of the compositor's is longer. One goes on to it in a Wayland message, which ends the connection when it is
/// over 4096 bytes.
const LONGEST_TOKEN: usize = 256;

/// Hears the apps for as long as it is there.
#[derive(Debug)]
pub struct Asks {
    bus: Connection,
    messages: MessageStream,
}

impl Asks {
    /// Takes the shell's name on the user's bus.
    pub async fn start() -> zbus::Result<Self> {
        Self::start_on(Builder::session()?).await
    }

    /// The same on any bus.
    pub async fn start_on(bus: Builder<'_>) -> zbus::Result<Self> {
        let bus = bus.build().await?;
        let messages = MessageStream::from(&bus);
        wait_for(&bus, NAME).await?;
        Ok(Self { bus, messages })
    }

    /// The token of the next app that asks for a picker, or none when the bus is gone.
    pub async fn next(&mut self) -> zbus::Result<Option<(Picker, String)>> {
        while let Some(message) = self.messages.next().await {
            let message = message?;
            if message.message_type() != Type::MethodCall {
                continue;
            }
            let header = message.header();
            let (token, answered) = match asked(&message) {
                Ok(token) => (token, self.bus.reply(&header, &()).await),
                Err((error, why)) => (None, self.bus.reply_error(&header, error, &why).await),
            };
            // One caller that can not be answered ends nothing for the others.
            if let Err(error) = answered {
                tracing::debug!(%error, "an app has no answer");
            }
            if token.is_some() {
                return Ok(token);
            }
        }
        Ok(None)
    }
}

/// The token in a call, if it has one, or what is wrong with the call.
fn asked(call: &Message) -> Result<Option<(Picker, String)>, (&'static str, String)> {
    let header = call.header();
    let is = |name: Option<&str>, wanted: &str| name == Some(wanted);
    let at_path = is(header.path().map(|path| path.as_str()), PATH);
    let of_app = header.interface().is_none_or(|interface| interface.as_str() == APPLICATION);
    if !(at_path && of_app && is(header.member().map(|member| member.as_str()), "ActivateAction")) {
        return Err(("org.freedesktop.DBus.Error.UnknownMethod", format!("only ActivateAction at {PATH}")));
    }
    let body = call.body();
    let said = body.deserialize::<(&str, Vec<Value<'_>>, HashMap<&str, Value<'_>>)>();
    let invalid = |why: String| ("org.freedesktop.DBus.Error.InvalidArgs", why);
    let (action, _, platform) = said.map_err(|error| invalid(error.to_string()))?;
    let picker = match action {
        EMOJI_PICKER => Picker::Emoji,
        "clipboard-history" => Picker::Clipboard,
        _ => return Err(invalid("unknown picker".into())),
    };
    // GTK has the second one from when tokens were of X11.
    let token = ["activation-token", "desktop-startup-id"].iter().find_map(|name| match platform.get(name) {
        Some(Value::Str(token)) => Some(token.as_str()),
        _ => None,
    });
    Ok(token.filter(|token| !token.is_empty() && token.len() <= LONGEST_TOKEN).map(|token| (picker, token.to_owned())))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use super::*;

    type Platform<'a> = HashMap<&'a str, Value<'a>>;

    fn call(path: &str, action: &str, platform: Platform<'_>) -> Message {
        let message = Message::method_call(path, "ActivateAction").unwrap().interface(APPLICATION).unwrap();
        message.build(&(action, Vec::<Value<'_>>::new(), platform)).unwrap()
    }

    #[test]
    fn an_app_hands_over_its_token_by_either_name() {
        for name in ["activation-token", "desktop-startup-id"] {
            let asks = call(PATH, EMOJI_PICKER, [(name, Value::from("a-token"))].into());
            assert_eq!(asked(&asks).unwrap(), Some((Picker::Emoji, "a-token".into())));
            let history = call(PATH, "clipboard-history", [(name, Value::from("a-token"))].into());
            assert_eq!(asked(&history).unwrap(), Some((Picker::Clipboard, "a-token".into())));
        }
    }

    #[test]
    fn what_is_no_token_is_none() {
        let long = "x".repeat(LONGEST_TOKEN + 1);
        for value in [Value::from(""), Value::from(&*long), Value::from(7u32)] {
            assert_eq!(asked(&call(PATH, EMOJI_PICKER, [("activation-token", value)].into())), Ok(None));
        }
        assert_eq!(asked(&call(PATH, EMOJI_PICKER, Platform::new())), Ok(None));
    }

    #[test]
    fn another_action_or_place_is_an_error_that_an_app_can_tell() {
        let (_, why) = asked(&call(PATH, &"\n".repeat(1 << 20), Platform::new())).unwrap_err();
        assert!(why.len() < 100, "as long as what was asked");
        assert!(asked(&call("/org/dwerg/Other", EMOJI_PICKER, Platform::new())).is_err());
        let other = Message::method_call(PATH, "Activate").unwrap().interface(APPLICATION).unwrap();
        assert!(asked(&other.build(&()).unwrap()).is_err());
        let wrong = Message::method_call(PATH, "ActivateAction").unwrap().interface(APPLICATION).unwrap();
        assert!(asked(&wrong.build(&EMOJI_PICKER).unwrap()).is_err());
    }
}
