//! Settings sent and echoed through AirPods opcode 9. Wire values are described in
//! docs/research/earbuds.md. The switches use 1 for on and 2 for off.
use super::Noise;
use super::airpods::Model;
use serde::{Deserialize, Serialize};

/// One change to a confirmed headphone preference.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Setting {
    /// Adaptive noise cancellation strength, from 0 to 100.
    Adaptive(u8),
    /// Allow noise cancellation with a single earbud.
    OneBud(bool),
    /// Adjust volume to match listening habits.
    Personalised(bool),
}

/// Each value stays absent until reported on the current connection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Advanced {
    /// Adaptive noise cancellation strength, from 0 to 100.
    pub adaptive: Option<u8>,
    /// Noise cancellation with a single earbud.
    pub one_bud: Option<bool>,
    /// Personalised volume.
    pub personalised: Option<bool>,
    /// The one change still awaiting its echo.
    pub pending: Option<Setting>,
    /// The last change the device did not confirm.
    pub unanswered: Option<Setting>,
}

impl Setting {
    pub(super) fn wire(self) -> (u8, u8) {
        let switch = |on| if on { 1 } else { 2 };
        match self {
            Self::Adaptive(value) => (0x2e, value),
            Self::OneBud(on) => (0x1b, switch(on)),
            Self::Personalised(on) => (0x26, switch(on)),
        }
    }
}

impl Advanced {
    pub(super) fn accepts(self, setting: Setting) -> bool {
        self.pending.is_none()
            && match setting {
                Setting::Adaptive(amount) => amount <= 100 && self.adaptive.is_some(),
                Setting::OneBud(_) => self.one_bud.is_some(),
                Setting::Personalised(_) => self.personalised.is_some(),
            }
    }

    pub(super) fn report(&mut self, model: Model, id: u8, value: u8) -> bool {
        let adaptive = model.modes.contains(&Noise::Adaptive);
        match (id, value) {
            (0x2e, 0..=100) if adaptive => self.adaptive = Some(value),
            (0x1b, 1 | 2) if !model.single && !model.modes.is_empty() => self.one_bud = Some(value == 1),
            (0x26, 1 | 2) if adaptive || model.art == "airpods_4" => self.personalised = Some(value == 1),
            _ => return false,
        }
        if self.pending.map(Setting::wire) == Some((id, value)) {
            self.pending = None;
        }
        if self.unanswered.map(Setting::wire) == Some((id, value)) {
            self.unanswered = None;
        }
        true
    }
}
