//! An optional second answer for Dwindle. A workspace always has a usable native tree.
//! Only the anonymous slot count crosses the wire. The local revision never does.

use std::{collections::BTreeMap, time::Duration};

use dwerg_anim::Time;
use dwerg_layout::{Arrangement, Axis, Command, Desktop, Node, WindowId, WorkspaceId};
use dwerg_protocol::server::dwerg_desktop_v1::DwergDesktopV1;
use serde_json::Value;
use smithay::reexports::wayland_server::Resource;

use crate::{State, TimerId};

const LIMIT: Duration = Duration::from_millis(100);
const WINDOWS: usize = 64;

#[derive(Default)]
pub(super) struct Provider {
    owner: Option<(DwergDesktopV1, String)>,
    serial: u32,
    dirty: bool,
    spaces: BTreeMap<WorkspaceId, Space>,
}

#[derive(Default)]
struct Space {
    pending: Option<Pending>,
    answered: Option<u32>,
    failures: u8,
}

struct Pending {
    serial: u32,
    revision: u32,
    slots: Vec<WindowId>,
    until: Time,
    timer: TimerId,
}

impl Provider {
    fn owns(&self, object: &DwergDesktopV1) -> bool {
        self.owner.as_ref().is_some_and(|(owner, _)| owner == object)
    }

    fn active(&self, chosen: &str) -> bool {
        self.owner.as_ref().is_some_and(|(owner, id)| id == chosen && owner.is_alive())
    }
}

// Use workspace order, independent of the order the plugin chose for the leaves.
// A window without a leaf stays free. An away leaf keeps its slot until it comes back.
fn slots(layout: &Desktop, on: WorkspaceId) -> Option<Vec<WindowId>> {
    let order = layout.order(on);
    if order.len() > WINDOWS || layout.layout(on)?.id() != "dwindle" {
        return None;
    }
    let Arrangement::Fill(tree) = layout.arrangement(on)? else { return None };
    let ids: Vec<_> = order.iter().copied().filter(|id| tree.contains(*id)).collect();
    (!ids.is_empty()).then_some(ids)
}

impl State {
    pub(super) fn layout_provider(&mut self, object: &DwergDesktopV1, id: String) {
        if id.is_empty() && !self.shell.layout.owns(object) {
            return;
        }
        self.shell.layout.owner = (!id.is_empty()).then(|| (object.clone(), id));
        self.reset_layout_provider();
    }

    pub(crate) fn reset_layout_provider(&mut self) {
        for space in std::mem::take(&mut self.shell.layout.spaces).into_values() {
            if let Some(pending) = space.pending {
                self.cancel(pending.timer);
            }
        }
        self.layout_may_have_changed();
    }

    pub(crate) fn layout_may_have_changed(&mut self) {
        self.shell.layout.dirty = true;
    }

    fn layout_is_held(&self) -> bool {
        self.is_locked()
            || self.ready.at_login()
            || self.has_window()
            || self.has_hand_down()
            || self.drags()
            || self.swiped().is_some()
    }

    /// Once per dispatch, after input. In-flight changes are coalesced until the old
    /// answer arrives or expires. During a gesture, withdraw without counting a miss.
    pub(crate) fn ask_layout_provider(&mut self) {
        if !self.shell.layout.active(&self.settings.tiling.plugin) {
            return;
        }
        if self.layout_is_held() {
            let timers: Vec<_> = self
                .shell
                .layout
                .spaces
                .values_mut()
                .filter_map(|space| space.pending.take().map(|pending| pending.timer))
                .collect();
            for timer in timers {
                self.cancel(timer);
                self.layout_may_have_changed();
            }
            return;
        }
        if !std::mem::take(&mut self.shell.layout.dirty) {
            return;
        }
        let layout = self.desktop.layout();
        let mut before = std::mem::take(&mut self.shell.layout.spaces);
        let mut ask = Vec::new();
        let mut cancel = Vec::new();
        for output in layout.outputs() {
            for workspace in layout.workspaces(output.id) {
                let on = workspace.id;
                let mut space = before.remove(&on).unwrap_or_default();
                let (Some(revision), Some(ids)) = (layout.layout_question(on), slots(layout, on)) else {
                    if let Some(pending) = space.pending.take() {
                        cancel.push(pending.timer);
                    }
                    // Temporary ineligibility must not clear a suspension.
                    if space.failures != 0 {
                        space.answered = None;
                        self.shell.layout.spaces.insert(on, space);
                    }
                    continue;
                };
                if space.pending.is_none() && space.answered != Some(revision) && space.failures < 3 {
                    ask.push((on, revision, ids));
                }
                self.shell.layout.spaces.insert(on, space);
            }
        }
        for timer in cancel {
            self.cancel(timer);
        }
        for space in before.into_values() {
            if let Some(pending) = space.pending {
                self.cancel(pending.timer);
            }
        }
        for (on, revision, slots) in ask {
            let serial = self.shell.layout.serial.wrapping_add(1).max(1);
            self.shell.layout.serial = serial;
            let until = self.now() + LIMIT;
            let timer = self.at(until, move |state| {
                state.finish_layout_question(on, serial, None);
                state.ask_layout_provider();
            });
            let count = slots.len() as u32;
            self.shell.layout.spaces.entry(on).or_default().pending =
                Some(Pending { serial, revision, slots, until, timer });
            if let Some((owner, _)) = &self.shell.layout.owner {
                owner.layout_question(serial, count);
            }
        }
    }

    pub(super) fn layout_answer(&mut self, object: &DwergDesktopV1, serial: u32, tree: &str) {
        if !self.shell.layout.owns(object) {
            return;
        }
        let found = self
            .shell
            .layout
            .spaces
            .iter()
            .find(|(_, space)| space.pending.as_ref().is_some_and(|pending| pending.serial == serial));
        if let Some((&on, _)) = found {
            self.finish_layout_question(on, serial, Some(tree));
        }
    }

    fn finish_layout_question(&mut self, on: WorkspaceId, serial: u32, tree: Option<&str>) {
        let Some(space) = self.shell.layout.spaces.get_mut(&on) else { return };
        let Some(pending) = space.pending.take_if(|pending| pending.serial == serial) else { return };
        self.cancel(pending.timer);
        self.layout_may_have_changed();
        let layout = self.desktop.layout();
        if self.layout_is_held() || !self.shell.layout.active(&self.settings.tiling.plugin) {
            return;
        }
        // A slow host also misses its deadline when another window has opened in the meantime.
        if self.now() >= pending.until || tree.is_none_or(str::is_empty) {
            self.shell.layout.spaces.entry(on).or_default().failures += 1;
            return;
        }
        if layout.layout_question(on) != Some(pending.revision) || slots(layout, on).as_ref() != Some(&pending.slots) {
            return;
        }
        let answer = tree.and_then(|text| parse(text, &pending.slots)).filter(|tree| layout.keeps_tiles(on, tree));
        let space = self.shell.layout.spaces.entry(on).or_default();
        let Some(arrangement) = answer else {
            space.failures += 1;
            return;
        };
        space.failures = 0;
        self.apply(Command::Arrange { workspace: on, question: pending.revision, arrangement, focus: None });
        // Arrange itself can advance the revision. An answer must not ask another question.
        if let Some(space) = self.shell.layout.spaces.get_mut(&on) {
            space.answered = self.desktop.layout().layout_question(on);
        }
    }
}

fn parse(text: &str, slots: &[WindowId]) -> Option<Arrangement> {
    fn node(value: &Value, slots: &[WindowId], used: &mut u64, depth: usize) -> Option<Node> {
        if depth > 32 {
            return None;
        }
        if let Some(slot) = value.as_u64() {
            let index = usize::try_from(slot.checked_sub(1)?).ok()?;
            let id = *slots.get(index)?;
            let bit = 1u64 << index;
            if *used & bit != 0 {
                return None;
            }
            *used |= bit;
            return Some(Node::Window(id));
        }
        let [axis, share, first, second] = value.as_array()?.as_slice() else { return None };
        let axis = match axis.as_u64()? {
            0 => Axis::Horizontal,
            1 => Axis::Vertical,
            _ => return None,
        };
        let share = share.as_f64()?;
        if !(0.05..=0.95).contains(&share) {
            return None;
        }
        let first = node(first, slots, used, depth + 1)?;
        let second = node(second, slots, used, depth + 1)?;
        Some(Node::split(axis, share, first, second))
    }
    if slots.is_empty() || slots.len() > WINDOWS || text.len() > 3500 {
        return None;
    }
    let mut used = 0;
    let tree = node(&serde_json::from_str(text).ok()?, slots, &mut used, 1)?;
    (used.count_ones() as usize == slots.len()).then_some(Arrangement::Fill(tree))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn windows(count: u32) -> Vec<WindowId> {
        (1..=count).map(|id| WindowId::new(id * 10).unwrap()).collect()
    }

    #[test]
    fn only_a_complete_tree_of_anonymous_slots_is_an_answer() {
        let slots = windows(2);
        for bad in [
            "",
            "1",
            "[]",
            "null",
            "{}",
            "[0,0.5,1,1]",
            "[0,0.5,1,3]",
            "[0,0.5,10,20]",
            "[0,0.5,0,1]",
            "[0,0.5,1,2,3]",
            "[2,0.5,1,2]",
            "[0,1e99,1,2]",
            "[0,0.049,1,2]",
            "[0,0.951,1,2]",
            "[0,0.5,1.0,2]",
            "{\"focus\":1}",
            "[0,0.5,1,2] trailing",
        ] {
            assert!(parse(bad, &slots).is_none(), "{bad}");
        }
        let answer = parse("[1,0.05,2,1]", &slots).unwrap();
        assert_eq!(answer.windows(), [slots[1], slots[0]]);
        assert!(parse("[0,0.95,1,2]", &slots).is_some());
        assert!(parse(&format!("{:3500}", "1"), &slots[..1]).is_some());
        assert!(parse(&format!("{:3501}", "1"), &slots[..1]).is_none());
    }

    #[test]
    fn the_last_slot_fits_and_the_limit_on_depth_is_inclusive() {
        fn balanced(first: u32, n: u32) -> String {
            if n == 1 {
                return first.to_string();
            }
            format!("[0,0.5,{},{}]", balanced(first, n / 2), balanced(first + n / 2, n - n / 2))
        }
        assert!(parse(&balanced(1, 64), &windows(64)).is_some());
        assert!(parse(&balanced(1, 65), &windows(65)).is_none());
        let deep = (2..=32).fold("1".to_owned(), |tree, id| format!("[1,0.5,{tree},{id}]"));
        assert!(parse(&deep, &windows(32)).is_some());
        assert!(parse(&format!("[1,0.5,{deep},33]"), &windows(33)).is_none());
    }
}
