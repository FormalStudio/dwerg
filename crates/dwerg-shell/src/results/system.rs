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

    // The three endings ask Quick Settings for its question. Search cannot end a session.
    pub(super) fn wanted(self) -> &'static str {
        match self {
            Self::Lock => "lock-screen",
            Self::LogOut => "log-out",
            Self::Restart => "restart",
            Self::PowerOff => "power-off",
            Self::Suspend => "suspend",
        }
    }
}
