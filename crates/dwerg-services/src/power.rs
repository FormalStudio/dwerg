//! The power saver for a battery that is low.
//!
//! The daemon of the power profiles is asked to hold it, which leaves the profile that the user has chosen where it is, and
//! gives it back at the end. Choosing one meanwhile ends the hold.

use async_channel::{Receiver, Sender};
use futures_lite::{StreamExt, future, stream};
use zbus::{Connection, Proxy};

use crate::{
    bus,
    machine::power::{Battery, Flow, follow_battery},
};

/// A battery with this many percent is low.
pub const LOW: u8 = 20;

/// What says whether [`save_when_low`] may, at first and later on.
pub struct Saver(Sender<bool>);

/// The other end of it.
pub struct Allowed(Receiver<bool>);

impl Saver {
    /// Both ends.
    pub fn new() -> (Self, Allowed) {
        let (tell, hear) = async_channel::unbounded();
        (Self(tell), Allowed(hear))
    }

    /// Whether it may from now on.
    pub fn allow(&self, on: bool) {
        self.0.try_send(on).ok();
    }
}

/// Whether the power is to be saved.
#[derive(Clone, Copy, Debug, Default)]
struct Rule {
    battery: Option<Battery>,
    allowed: bool,
    saves: bool,
}

enum Heard {
    Battery(Option<Battery>),
    Allowed(bool),
}

impl Rule {
    /// Takes it in, and says so when something else is to be done now.
    fn hear(&mut self, heard: Heard) -> Option<bool> {
        match heard {
            Heard::Battery(battery) => self.battery = battery,
            Heard::Allowed(allowed) => self.allowed = allowed,
        }
        let runs_on = self.battery.filter(|battery| matches!(battery.flow, Flow::Out(_)));
        // A reading can go back up by a percent, which is no reason to end it.
        let saves = self.allowed && runs_on.is_some_and(|battery| battery.charge <= LOW || self.saves);
        (std::mem::replace(&mut self.saves, saves) != saves).then_some(saves)
    }
}

async fn profiles(bus: &Connection) -> zbus::Result<Proxy<'static>> {
    let name = "org.freedesktop.UPower.PowerProfiles";
    Proxy::new(bus, name, "/org/freedesktop/UPower/PowerProfiles", name).await
}

/// Has the machine save power for as long as it runs on a battery that is low, and that is allowed. Until the bus ends.
pub async fn save_when_low(bus: &Connection, Allowed(allowed): Allowed) -> zbus::Result<()> {
    let (tell, battery) = async_channel::unbounded();
    let follows = follow_battery(bus, |now| drop(tell.try_send(Heard::Battery(now))));
    let decides = async {
        let (mut rule, mut held) = (Rule::default(), None::<u32>);
        let mut all = std::pin::pin!(stream::or(battery, allowed.map(Heard::Allowed)));
        while let Some(heard) = all.next().await {
            let done = match (rule.hear(heard), held) {
                (Some(true), None) => {
                    let why = ("power-saver", "The battery is low", "dwerg");
                    let hold = async { profiles(bus).await?.call::<_, _, u32>("HoldProfile", &why).await };
                    hold.await.map(|cookie| held = Some(cookie))
                }
                (Some(false), Some(cookie)) => {
                    held = None;
                    // It is over already when the user has chosen a profile since.
                    async { profiles(bus).await?.call::<_, _, ()>("ReleaseProfile", &(cookie,)).await }.await
                }
                _ => Ok(()),
            };
            if let Err(error) = done {
                // Its daemon can still come, so the next reading that is low asks again.
                rule.saves = held.is_some();
                tracing::debug!("the power saver stays as it is: {}", bus::name_of(&error));
            }
        }
        Ok(())
    };
    future::or(follows, decides).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_begins_at_the_mark_and_ends_at_the_plug() {
        let mut rule = Rule::default();
        assert_eq!(rule.hear(Heard::Allowed(true)), None);
        let mut at = |charge, flow| rule.hear(Heard::Battery(Some(Battery { charge, flow })));
        assert_eq!(at(LOW + 1, Flow::Out(None)), None);
        assert_eq!(at(LOW, Flow::Out(None)), Some(true));
        assert_eq!(at(LOW - 5, Flow::Out(None)), None);
        assert_eq!(at(LOW + 1, Flow::Out(None)), None, "a reading that jumps");
        assert_eq!(at(LOW - 5, Flow::In(None)), Some(false));
        assert_eq!(at(LOW - 5, Flow::Out(None)), Some(true), "and again without the plug");
        assert_eq!(rule.hear(Heard::Allowed(false)), Some(false));
        assert_eq!(rule.hear(Heard::Battery(None)), None);
        assert_eq!(rule.hear(Heard::Allowed(true)), None, "a machine without one has nothing to save");
    }
}
