//! The words people type in the overview and the requests they lead to.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum System {
    Lock,
    LogOut,
    Restart,
    PowerOff,
    Suspend,
}

impl System {
    pub(super) fn matching(query: &str) -> impl Iterator<Item = Self> {
        [Self::Lock, Self::LogOut, Self::Restart, Self::PowerOff, Self::Suspend]
            .into_iter()
            .filter(move |action| query.len() >= 2 && action.names().iter().any(|name| name.starts_with(query)))
    }

    pub(super) fn names(self) -> &'static [&'static str] {
        match self {
            Self::Lock => &["lock", "lock screen"],
            Self::LogOut => &["log out", "logout", "sign out"],
            Self::Restart => &["restart", "reboot"],
            Self::PowerOff => &["power off", "switch off", "shut down", "shutdown"],
            Self::Suspend => &["sleep", "suspend"],
        }
    }

    // Search can ask for the question. Only the dialog can end a session.
    pub(super) fn question(self) -> Option<&'static str> {
        match self {
            Self::LogOut => Some("log-out"),
            Self::Restart => Some("restart"),
            Self::PowerOff => Some("power-off"),
            Self::Lock | Self::Suspend => None,
        }
    }
}
