use crate::{OutputId, Tiling};

/// The settings `workspaces.*`, `tiling.*`, `windows.centre-new`, `windows.attach-dialogs` and `dock.icon-size`,
/// and which output is the first one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rules {
    /// `workspaces.count`.
    pub count: Count,
    /// `workspaces.displays`.
    pub displays: Displays,
    /// The output with the dash and the search. Without one, or while it is not connected, it is the first of
    /// [`Command::SetOutputs`](crate::Command::SetOutputs).
    pub primary: Option<OutputId>,
    /// `workspaces.pin`. They count with [`Displays::Separate`] and a fixed count, since only then a workspace has a
    /// number that stays. A pin is soft: while its output is not connected, the workspace is on the primary one, and it
    /// goes back when the output does. Of several for one workspace the first whose output is connected counts.
    pub pins: Vec<Pin>,
    /// How windows are laid out.
    pub tiling: Tiling,
    /// `windows.centre-new` is off: a new window lies where there is room for it, and not in the middle.
    pub uncentred: bool,
    /// `windows.attach-dialogs` is off: a modal dialog can be moved by itself.
    pub detached: bool,
    /// `dock.icon-size`: the largest icon of the dash, which the overview leaves room for.
    pub dash: Option<u32>,
}

/// How many workspaces there are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Count {
    /// As many as have windows and an empty one at the end, never fewer than two.
    #[default]
    Dynamic,
    /// Always this many, from 1 to 36.
    Fixed(u32),
}

/// Which outputs have workspaces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Displays {
    /// The primary one. Every other output has a single workspace that stays.
    #[default]
    Primary,
    /// All, and they switch together: each has the same number of workspaces and shows the same one of them.
    Together,
    /// All, and each switches by itself. A fixed count is that of all outputs together, and an output that would get none
    /// has one more.
    Separate,
}

/// A workspace that belongs to an output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pin {
    /// Its number, counted from 1.
    pub workspace: u32,
    /// Where it is shown.
    pub output: OutputId,
}

impl Count {
    pub(crate) fn fixed(self) -> Option<usize> {
        match self {
            Self::Dynamic => None,
            Self::Fixed(count) => Some(count.clamp(1, 36) as usize),
        }
    }
}

/// Which of a row of dynamic workspaces stay, and whether an empty one has to be added at the end.
///
/// Those with windows and the active one stay. Behind the last one with windows there is one empty workspace, the
/// active one if it is there, and two when there are no others.
pub(crate) fn trim(occupied: &[bool], active: usize) -> (Vec<bool>, usize) {
    let end = occupied.iter().rposition(|occupied| *occupied).map_or(0, |last| last + 1);
    let mut keep: Vec<bool> = occupied.iter().enumerate().map(|(i, occupied)| *occupied || i == active).collect();
    if !keep[end..].contains(&true) && end < keep.len() {
        keep[end] = true;
    }
    let mut count = keep.iter().filter(|keep| **keep).count();
    for keep in &mut keep[end..] {
        if count < 2 && !*keep {
            *keep = true;
            count += 1;
        }
    }
    let ends_empty = keep[end..].contains(&true);
    (keep, if ends_empty { 2usize.saturating_sub(count) } else { (2usize.saturating_sub(count)).max(1) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(occupied: &str, active: usize) -> String {
        let row: Vec<bool> = occupied.chars().map(|c| c == 'W').collect();
        let (keep, more) = trim(&row, active);
        let kept = occupied.chars().zip(keep).filter(|(_, keep)| *keep).map(|(c, _)| c);
        kept.chain(std::iter::repeat_n('+', more)).collect()
    }

    #[test]
    fn dynamic_workspaces_end_in_one_empty_one() {
        for (before, active, expected) in [
            ("", 0, "++"),
            (".", 0, ".+"),
            ("..", 1, ".."),
            ("W", 0, "W+"),
            ("W.", 0, "W."),
            ("W..", 1, "W."),
            ("W..", 2, "W."),
            ("W.W.", 0, "WW."),
            ("W.W.", 1, "W.W."),
            ("..W", 2, "W+"),
            ("....", 3, ".."),
        ] {
            assert_eq!(after(before, active), expected, "{before} at {active}");
        }
    }
}
