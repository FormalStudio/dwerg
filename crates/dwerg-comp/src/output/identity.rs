//! Which monitor it is, so that one that comes back is the same output to everything else.

use dwerg_layout::OutputId;
use dwerg_settings::Monitor;

/// What a display says it is, and where it hangs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Identity {
    /// Its maker from the EDID, or nothing without one.
    pub maker: String,
    /// Its model.
    pub model: String,
    /// Its serial number. Many cheap monitors have none, or all the same.
    pub serial: String,
    /// The connector, `eDP-1`, with the way through a dock where there is one.
    pub connector: String,
}

impl From<Identity> for Monitor {
    fn from(Identity { maker, model, serial, connector }: Identity) -> Self {
        Self { make: maker, model, serial, connector }
    }
}

impl Identity {
    /// Maker and model, for people.
    pub(crate) fn label(&self) -> String {
        let words = [self.maker.as_str(), &self.model].into_iter().filter(|word| !word.is_empty());
        words.collect::<Vec<_>>().join(" ")
    }

    fn is_like(&self, other: &Self) -> bool {
        (&self.maker, &self.model, &self.serial) == (&other.maker, &other.model, &other.serial)
    }

    /// The one display of these that is this monitor, as [`recognise`] tells them apart. None when two could be.
    pub(crate) fn among(&self, all: &[(OutputId, Self)]) -> Option<OutputId> {
        let mut alike = all.iter().filter(|(_, other)| self.is_like(other));
        let in_place = alike.clone().find(|(_, other)| self.connector == other.connector);
        let only = alike.next().filter(|_| self.has_edid() && alike.next().is_none());
        in_place.or(only).map(|(id, _)| *id)
    }

    fn has_edid(&self) -> bool {
        !(self.maker.is_empty() && self.model.is_empty() && self.serial.is_empty())
    }
}

/// The number each of the displays found had before, or none for one that is new here. `known` are all of this session, the
/// one that was seen last at the end.
///
/// Maker, model and serial decide, whatever the connector. It counts only between displays that are alike in all three, and
/// for those without an EDID.
pub fn recognise(known: &[(OutputId, Identity)], found: &[Identity]) -> Vec<Option<OutputId>> {
    let mut free: Vec<_> = known.iter().collect();
    let mut take = |fits: &dyn Fn(&Identity) -> bool| {
        let at = free.iter().rposition(|(_, known)| fits(known))?;
        Some(free.remove(at).0)
    };
    let in_place: Vec<_> =
        found.iter().map(|new| take(&|known| known.is_like(new) && known.connector == new.connector)).collect();
    let mut elsewhere = |new: &Identity| new.has_edid().then(|| take(&|known| known.is_like(new))).flatten();
    in_place.into_iter().zip(found).map(|(id, new)| id.or_else(|| elsewhere(new))).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use super::*;

    fn monitor(serial: &str, connector: &str) -> Identity {
        Identity { maker: "Dell".into(), model: "U2723".into(), serial: serial.into(), connector: connector.into() }
    }

    fn bare(connector: &str) -> Identity {
        Identity { connector: connector.into(), ..Identity::default() }
    }

    /// The numbers of the displays found, when the known ones have the numbers from 1 on, and 0 for a new one.
    fn numbers(known: &[Identity], found: &[Identity]) -> Vec<u32> {
        let known: Vec<_> = (1..).filter_map(OutputId::new).zip(known.iter().cloned()).collect();
        recognise(&known, found).into_iter().map(|id| id.map_or(0, OutputId::raw)).collect()
    }

    #[test]
    fn a_monitor_is_the_same_one_in_another_socket() {
        let known = [monitor("a", "DP-1"), monitor("b", "DP-2")];
        assert_eq!(numbers(&known, &[monitor("b", "DP-1"), monitor("a", "HDMI-A-1")]), [2, 1]);
        assert_eq!(numbers(&known, &[monitor("c", "DP-1")]), [0]);
    }

    #[test]
    fn a_monitor_is_found_again_only_when_no_other_could_be_meant() {
        let all = |all: &[Identity]| (1..).filter_map(OutputId::new).zip(all.iter().cloned()).collect::<Vec<_>>();
        let found = |own: Identity, others: &[Identity]| own.among(&all(others)).map_or(0, OutputId::raw);
        let there = [monitor("a", "DP-1"), monitor("", "DP-2"), monitor("", "DP-3"), bare("DP-4")];
        assert_eq!(found(monitor("a", "HDMI-A-1"), &there), 1);
        assert_eq!(found(monitor("b", "DP-1"), &there), 0);
        assert_eq!(found(monitor("", "DP-3"), &there), 3);
        assert_eq!(found(monitor("", "DP-1"), &there), 0);
        assert_eq!(found(bare("DP-4"), &there), 4);
        assert_eq!(found(bare("DP-5"), &there), 0);
    }

    #[test]
    fn of_two_that_are_alike_the_connector_says_which_is_which() {
        let known = [monitor("", "DP-1"), monitor("", "DP-2")];
        assert_eq!(numbers(&known, &[monitor("", "DP-2"), monitor("", "DP-1")]), [2, 1]);
        // The one in its place comes first, also when it is named last.
        assert_eq!(numbers(&known, &[monitor("", "DP-3"), monitor("", "DP-2")]), [1, 2]);
    }

    #[test]
    fn of_two_that_are_alike_and_both_elsewhere_the_one_seen_last_comes_back() {
        let known = [monitor("", "DP-1"), monitor("", "DP-2")];
        assert_eq!(numbers(&known, &[monitor("", "DP-5")]), [2]);
        assert_eq!(numbers(&known, &[monitor("", "DP-5"), monitor("", "DP-6"), monitor("", "DP-7")]), [2, 1, 0]);
    }

    #[test]
    fn without_an_edid_the_connector_is_all_there_is() {
        let known = [bare("DP-1"), monitor("a", "DP-2")];
        assert_eq!(numbers(&known, &[bare("DP-1")]), [1]);
        assert_eq!(numbers(&known, &[bare("DP-2"), bare("DP-3")]), [0, 0]);
    }
}
