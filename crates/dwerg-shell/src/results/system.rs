//! The words people type in the overview and the requests they lead to.

use dwerg_services::machine::session::{Able, End};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum System {
    Lock,
    End(End),
    Suspend,
}

impl System {
    pub(super) fn matching(query: &str, able: Option<&Able>) -> impl Iterator<Item = Self> {
        [Self::Lock, Self::End(End::LogOut), Self::End(End::Restart), Self::End(End::PowerOff), Self::Suspend]
            .into_iter()
            .filter(move |action| {
                query.len() >= 2
                    && able.is_some_and(|able| action.available(able))
                    && action.names().iter().any(|name| name.starts_with(query))
            })
    }

    fn available(self, able: &Able) -> bool {
        match self {
            Self::Lock | Self::End(End::LogOut) => true,
            Self::End(End::Restart) => able.restart,
            Self::End(End::PowerOff) => able.power_off,
            Self::Suspend => able.suspend.is_some(),
        }
    }

    pub(super) fn names(self) -> &'static [&'static str] {
        match self {
            Self::Lock => &["lock", "lock screen"],
            Self::End(End::LogOut) => &["log out", "logout", "sign out"],
            Self::End(End::Restart) => &["restart", "reboot"],
            Self::End(End::PowerOff) => &["power off", "switch off", "shut down", "shutdown"],
            Self::Suspend => &["sleep", "suspend"],
        }
    }
}
