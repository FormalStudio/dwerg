#![allow(dead_code, reason = "not every test file needs all of it")]
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

pub mod layouts;
pub mod tiles;

use dwerg_layout::{
    Change, Command, Count, Desktop, Displays, Insets, NewWindow, Output, OutputId, Rect, Rules, Size, Standing,
    WindowId, WindowState, WorkspaceId,
};

pub fn w(raw: u32) -> WindowId {
    WindowId::new(raw).unwrap()
}

pub fn o(raw: u32) -> OutputId {
    OutputId::new(raw).unwrap()
}

/// 1920 x 1080 with a panel of 32, the first at the left and each next one beside it.
pub fn output(raw: u32) -> Output {
    let x = f64::from(raw - 1) * 1920.;
    let reserved = Insets { top: 32., ..Insets::default() };
    Output { id: o(raw), rect: Rect::new(x, 0., 1920., 1080.), reserved, bar: reserved, notch: None }
}

pub fn window(raw: u32) -> NewWindow {
    NewWindow {
        id: w(raw),
        output: None,
        workspace: None,
        place: None,
        parent: None,
        size: Size::new(800., 600.),
        min_size: Size::default(),
        max_size: None,
        state: WindowState::default(),
        focus: true,
        standing: Standing::Listed,
        sized: false,
        floats: None,
        modal: false,
    }
}

pub fn rules(count: Count, displays: Displays) -> Rules {
    Rules { count, displays, ..Rules::default() }
}

/// Outputs 1 to `outputs`.
pub fn desktop(outputs: u32, rules: Rules) -> Desktop {
    let mut desktop = Desktop::new();
    desktop.apply(Command::SetRules(rules));
    connect(&mut desktop, &(1..=outputs).collect::<Vec<_>>());
    desktop
}

/// These are all outputs there are.
pub fn connect(desktop: &mut Desktop, outputs: &[u32]) -> Vec<Change> {
    desktop.apply(Command::SetOutputs(outputs.iter().copied().map(output).collect()))
}

pub fn row(desktop: &Desktop, raw: u32) -> Vec<WorkspaceId> {
    desktop.workspaces(o(raw)).map(|w| w.id).collect()
}

/// The windows of each workspace of an output, the active one in brackets: `"1 2 | [3] |"`.
pub fn shape(desktop: &Desktop, raw: u32) -> String {
    let active = desktop.active_workspace(o(raw));
    let one = |workspace: &dwerg_layout::Workspace| {
        let windows: Vec<_> = workspace.windows.iter().map(|id| id.raw().to_string()).collect();
        let windows = windows.join(" ");
        if Some(workspace.id) == active { format!("[{windows}]") } else { windows }
    };
    desktop.workspaces(o(raw)).map(one).collect::<Vec<_>>().join("|")
}

/// SplitMix64, so that a failure is the same failure on every run.
pub struct Random(pub u64);

impl Random {
    pub fn below(&mut self, end: u32) -> u32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % u64::from(end)) as u32
    }

    pub fn one_in(&mut self, of: u32) -> bool {
        self.below(of) == 0
    }

    pub fn pick<T: Copy>(&mut self, from: &[T]) -> Option<T> {
        (!from.is_empty()).then(|| from[self.below(from.len() as u32) as usize])
    }
}
