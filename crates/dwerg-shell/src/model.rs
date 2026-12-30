//! The desktop as the compositor tells it: outputs, workspaces, windows and the overview.
//!
//! Everything that shows any of it reads the one [`Desktop`] entity, which changes in whole steps: observers hear of a
//! change once, at the compositor's `done`.

use std::{
    collections::{BTreeMap, VecDeque},
    path::Path,
    time::{Duration, Instant},
};

pub use dwerg_protocol::client::dwerg_desktop_v1::{ShareKind, SharePurpose, SwitcherMode, WindowAction, WindowState};
use dwerg_protocol::client::{
    dwerg_desktop_v1::{
        Answer, Arrangement, DwergDesktopV1, End as Leave, NightLight, OutputFlags, OverviewState, Question as About,
    },
    dwerg_input_method_v1::Modifiers,
    dwerg_surface_v1::DwergSurfaceV1,
};
use dwerg_services::{colord, machine::session::End};
use dwerg_ui::gpui::{App, Context, DisplayId, Entity, EventEmitter, SharedString};
use uuid::Uuid;
use wayland_client::{Proxy, WEnum};

use crate::{
    look::Look,
    surface::{self, DesktopEvent},
    words,
};

/// A display.
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    /// The connector, like `eDP-1`, which is also the name of its `wl_output`.
    pub name: String,
    /// What its monitor is, for people, which can be nothing.
    pub description: String,
    /// Its size in logical pixels.
    pub size: (i32, i32),
    /// Whether it is the main one.
    pub primary: bool,
    /// Whether it is one with the machine, as a laptop's.
    pub built_in: bool,
}

impl Output {
    /// The display's id, which GPUI makes from the connector.
    fn uuid(&self) -> Uuid {
        Uuid::new_v5(&Uuid::NAMESPACE_DNS, self.name.as_bytes())
    }
}

/// A workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Workspace {
    /// The output it is on.
    pub output: u32,
    /// Its place among those of the output, from 0.
    pub index: u32,
    /// What a rule of the settings calls it. None for one that no rule can name.
    pub number: Option<u32>,
    /// Whether the output shows it.
    pub active: bool,
}

/// A window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window {
    /// The workspace it is on, or 0.
    pub workspace: u32,
    /// The window it is a dialog of, or 0.
    pub parent: u32,
    /// The app's id, by which its desktop file is found.
    pub app_id: String,
    /// The title.
    pub title: String,
    /// Whether it is out of sight.
    pub minimized: bool,
    /// Whether it asks for attention.
    pub urgent: bool,
    /// Whether it is as large as its output has room for.
    pub maximized: bool,
    /// Whether it covers its display.
    pub fullscreen: bool,
    /// Whether it stays over other windows.
    pub above: bool,
    /// Whether it is on every workspace of its output.
    pub sticky: bool,
    /// Whether its app does not answer.
    pub hanging: bool,
    /// Whether it is a dialog that is one with its parent.
    pub attached: bool,
    /// Whether it is taken for a game.
    pub game: bool,
}

/// A keyboard layout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    /// Like `en`.
    pub short: SharedString,
    /// Like `English (US)`.
    pub name: SharedString,
}

/// The keys that stay on once they were pressed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LockKeys {
    /// Letters are capitals.
    pub caps: bool,
    /// The keys at the side are digits.
    pub num: bool,
}

/// What a surface on a display shows of the desktop.
///
/// A view keeps one and is drawn again when it has become another. One that reads the [`Desktop`] while it draws is drawn
/// for every title that changes, since GPUI remembers what was read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    /// The compositor's number of the output, once it has told of it.
    pub output: Option<u32>,
    /// The output's size in logical pixels.
    pub size: (i32, i32),
    /// How many workspaces it has.
    pub workspaces: usize,
    /// Which of them it shows.
    pub at: usize,
    /// Number in the settings, which can differ from the position on this display.
    pub number: Option<u32>,
    /// Where the overview is or is going.
    pub overview: Overview,
    /// The keyboard layout, when there are several.
    pub layout: Option<Layout>,
    /// What is on of Caps Lock and Num Lock.
    pub lock_keys: LockKeys,
    pub(crate) sticky: Option<(SharedString, SharedString)>,
}

/// Something that only the user can allow an app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    /// What the answer names it by.
    pub serial: u32,
    /// What it wants.
    pub about: About,
    /// The app, which can be nothing.
    pub app_id: String,
    /// Whether a sandbox vouches for that. Otherwise the app says it itself.
    pub vouched: bool,
    /// The shortcut that takes back what is allowed, which can be nothing.
    pub way_back: String,
}

/// An app wants to see something of the session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareQuestion {
    /// What the answer names it by.
    pub serial: u32,
    /// The app, which can be nothing.
    pub app_id: String,
    /// What for.
    pub purpose: SharePurpose,
    /// What it takes.
    pub kinds: ShareKind,
    /// Whether it takes more than one.
    pub several: bool,
    /// Whether the user can have the app remembered.
    pub can_be_remembered: bool,
}

/// What the key that chooses how the displays are used is at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Displays {
    /// The way that is selected.
    pub selected: Arrangement,
    /// Whether the main one is the laptop's own.
    pub builtin: bool,
    /// How many there are beside the main one.
    pub others: u32,
}

type PlaceInX11 = Box<dyn FnOnce((i32, i32), &mut App)>;

/// All of it, by the compositor's numbers.
#[derive(Default)]
pub struct Desktop {
    /// The displays.
    pub outputs: BTreeMap<u32, Output>,
    /// What each of them says that it is.
    pub(crate) monitors: BTreeMap<u32, colord::Display>,
    /// The compositor's actual choice, including the fallback when no window has focus.
    popup_on: Option<u32>,
    /// The workspaces of all displays.
    pub workspaces: BTreeMap<u32, Workspace>,
    /// How each of them has its windows.
    pub laid_out: BTreeMap<u32, LaidOut>,
    /// The windows that belong in a list.
    pub windows: BTreeMap<u32, Window>,
    /// How large the previews of windows are in the overview.
    pub previews: BTreeMap<u32, (i32, i32)>,
    /// The windows, the one focused last at the end.
    recent: Vec<u32>,
    /// The focused window.
    pub focus: Option<u32>,
    turns: u64,
    /// All that can be done with the window whose menu was asked for last.
    pub can: Option<WindowAction>,
    /// The keyboard layouts, in the order they are switched in.
    pub layouts: Vec<Layout>,
    pub(crate) layout: usize,
    pub(crate) sources: crate::a11y::Sources,
    sticky: Option<(SharedString, SharedString)>,
    zoom: BTreeMap<u32, f64>,
    lock_keys: LockKeys,
    /// What the key that chooses a layout for windows has selected last: the workspace and the layout's name.
    pub selected: Option<(u32, String)>,
    /// What the key that chooses how the displays are used has selected last.
    pub displays: Option<Displays>,
    /// Where the overview is or is going.
    pub overview: Overview,
    /// Whether it is on its way there.
    pub moving: bool,
    /// The question that waits for an answer.
    pub question: Option<Question>,
    /// The same for what an app may see.
    share_question: Option<ShareQuestion>,
    /// What is shared now, each with the app it is for.
    pub shares: BTreeMap<u32, SharePurpose>,
    /// Whether the session is locked, and nobody sees what the shell shows.
    pub locked: bool,
    /// The local screen recording, independently stoppable from portal shares.
    pub(crate) recording: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// Until when the user keeps the machine awake: nothing while not at all, and without a time for good.
    pub awake: Option<Option<Instant>>,
    /// What the night light does, once the compositor has said so.
    pub(crate) night: Option<NightLight>,
    /// Points of X11 for each of the desktop's, while that runs.
    pub(crate) x11: Option<f64>,
    /// Who waits to hear where a point is in X11, in the order in which they have asked.
    x11_places: VecDeque<PlaceInX11>,
    /// Whether the user is asked for a password, and nothing else may ask then.
    proves: bool,
    /// Whether an agent's question is open, which only one of polkit's comes before.
    agents_ask: bool,
    /// Whether all of it has come once.
    whole: bool,
    commands: Option<DwergDesktopV1>,
}

/// A key that opens no surface was pressed: its name in the settings' key bindings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action(pub String, pub Option<u32>);

impl EventEmitter<Action> for Desktop {}
pub(crate) enum Target {
    Frozen(u32, u32, crate::capture::Mode),
    Window(u32, [f64; 4]),
    Ready(u32),
}
impl EventEmitter<Target> for Desktop {}

/// The compositor's answer, including loss of the built-in panel.
pub(crate) struct ExtraBrightness(pub Option<bool>);

impl EventEmitter<ExtraBrightness> for Desktop {}

/// The compositor is to open a surface that is not there: its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted(pub String);

impl EventEmitter<Wanted> for Desktop {}

/// A text did not reach the clipboard.
pub(crate) struct CopyFailed;

impl EventEmitter<CopyFailed> for Desktop {}

/// The menu of a window is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MenuOf(pub u32);

impl EventEmitter<MenuOf> for Desktop {}

/// What the switcher is at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Switching {
    /// The window that is selected.
    pub window: u32,
    /// All that it goes through, in this order.
    pub windows: Vec<u32>,
    /// How many of them each app has, or 1 for each window.
    pub counts: Vec<u32>,
    /// Whether it goes through apps, the windows of one or all windows.
    pub mode: SwitcherMode,
}

impl EventEmitter<Switching> for Desktop {}

/// How the windows of a workspace are laid out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaidOut {
    /// By its name in the settings.
    pub layout: String,
    /// Whether that is for this workspace alone, and not for its display.
    pub own: bool,
}

/// The menu of the desktop is wanted for a workspace.
#[derive(Clone, Copy, Debug)]
pub struct MenuOfDesktop(pub u32);

impl EventEmitter<MenuOfDesktop> for Desktop {}

/// The user chose how the windows of a numbered workspace are laid out, and the settings are to say so.
#[derive(Clone, Debug)]
pub struct SaveLayout {
    /// The workspace's number in the settings.
    pub number: u32,
    /// The layout by its name there, or none for that of its display.
    pub layout: Option<String>,
}

impl EventEmitter<SaveLayout> for Desktop {}

/// A layout plugin gets a count of anonymous slots, never an identity from the desktop.
pub(crate) struct LayoutQuestion {
    pub serial: u32,
    pub count: u32,
}

impl EventEmitter<LayoutQuestion> for Desktop {}

/// The overview's places of rest.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Overview {
    /// The desktop.
    #[default]
    Closed,
    /// The previews of the windows.
    Windows,
    /// The app grid.
    Apps,
}

impl Desktop {
    /// Has the model follow the compositor. There has to be a surface already.
    pub fn follow(model: &Entity<Self>, cx: &mut App) -> anyhow::Result<()> {
        let heard = model.clone();
        let commands = surface::desktop(cx, move |event, cx| {
            heard.update(cx, |desktop, cx| match event {
                DesktopEvent::CaptureTarget { window, x, y, width, height } => {
                    cx.emit(Target::Window(window, [x, y, width, height]))
                }
                DesktopEvent::CaptureReady { output } => cx.emit(Target::Ready(output)),
                DesktopEvent::Frozen { name, output, serial } => {
                    let mode = crate::capture::Mode::named(&name);
                    cx.emit(Target::Frozen(output, serial, mode));
                }
                DesktopEvent::X11Place { x, y } => {
                    if let Some(then) = desktop.x11_places.pop_front() {
                        cx.defer(move |cx| then((x, y), cx));
                    }
                }
                DesktopEvent::GameFrames {
                    window,
                    output,
                    flags,
                    fps,
                    average,
                    p99,
                    worst,
                    hitches,
                    click,
                    reason,
                    driver,
                    card,
                    graph,
                } => cx.emit(crate::game_panel::Sample {
                    window,
                    output,
                    flags,
                    fps,
                    average,
                    p99,
                    worst,
                    hitches,
                    click,
                    reason,
                    driver,
                    card,
                    graph,
                }),
                DesktopEvent::PopupOn { output } => desktop.popup_on = Some(output),
                DesktopEvent::TextField { state: WEnum::Value(state), output, purpose: WEnum::Value(purpose) } => {
                    cx.emit(crate::a11y::Event::Field(state, output, purpose));
                }
                DesktopEvent::Zoom { output, level } => {
                    // Output descriptions repeat the level even when only the work area changed.
                    if desktop.zoom.insert(output, level).is_some_and(|before| before != level) {
                        cx.emit(crate::a11y::Event::Zoom(output, level));
                    }
                }
                DesktopEvent::StickyKeys { latched, locked, .. } => {
                    desktop.sticky = crate::a11y::sticky(latched.into(), locked.into());
                    cx.notify();
                }
                DesktopEvent::KeyFeedback {
                    way: WEnum::Value(dwerg_protocol::client::dwerg_desktop_v1::KeyFeedbackWay::Sound),
                    ..
                } => cx.emit(crate::a11y::Event::Sound),
                DesktopEvent::ActiveLayout { index } => {
                    if desktop.layout != index as usize {
                        cx.emit(crate::a11y::Event::Layout);
                    }
                    desktop.layout = index as usize;
                    cx.notify();
                }
                DesktopEvent::Action { name } => cx.emit(Action(name, None)),
                DesktopEvent::ActionOn { name, output } => cx.emit(Action(name, Some(output))),
                DesktopEvent::LayoutQuestion { serial, count } => cx.emit(LayoutQuestion { serial, count }),
                DesktopEvent::ExtraBrightness { available, enabled } => {
                    cx.emit(ExtraBrightness((available == 1).then_some(enabled == 1)));
                }
                DesktopEvent::Wanted { name, .. } => cx.emit(Wanted(name)),
                DesktopEvent::DesktopMenu { workspace } => cx.emit(MenuOfDesktop(workspace)),
                DesktopEvent::SaveWorkspaceLayout { number, layout } => cx.emit(SaveLayout { number, layout }),
                DesktopEvent::WindowMenu { window, can } => {
                    desktop.can = Some(WindowAction::from_bits_truncate(can.into()));
                    cx.emit(MenuOf(window));
                }
                DesktopEvent::Switcher { window, windows, counts, mode: WEnum::Value(mode) } => {
                    desktop.turns += 1;
                    let numbers = |bytes: &[u8]| bytes.as_chunks().0.iter().copied().map(u32::from_ne_bytes).collect();
                    cx.emit(Switching { window, windows: numbers(&windows), counts: numbers(&counts), mode });
                }
                event => {
                    if desktop.apply(event) {
                        cx.notify();
                    }
                }
            });
        })?;
        // The compositor has the arrow keys while something is chosen with held keys.
        commands.set_direction(Look::of(cx).desktop.is_rtl().into());
        model.update(cx, |desktop, _| desktop.commands = Some(commands));
        Ok(())
    }

    /// Whether it follows the compositor.
    pub fn is_followed(&self) -> bool {
        self.commands.is_some()
    }

    /// Takes an event in. Returns whether everything is whole again.
    fn apply(&mut self, event: DesktopEvent) -> bool {
        let moves = matches!(event, DesktopEvent::Overview { .. });
        match event {
            DesktopEvent::Output { output, name, description, width, height, flags, .. } => {
                let flags = OutputFlags::from_bits_truncate(flags.into());
                let [primary, built_in] = [OutputFlags::Primary, OutputFlags::Builtin].map(|one| flags.contains(one));
                self.outputs.insert(output, Output { name, description, size: (width, height), primary, built_in });
            }
            DesktopEvent::OutputRemoved { output } => {
                self.outputs.remove(&output);
                self.monitors.remove(&output);
                self.zoom.remove(&output);
            }
            DesktopEvent::Monitor { output, maker, model, serial } => {
                let connector = self.outputs.get(&output).map(|output| output.name.clone()).unwrap_or_default();
                self.monitors.insert(output, colord::Display { maker, model, serial, connector });
            }
            DesktopEvent::NightLight { state: WEnum::Value(state) } => {
                return self.night.replace(state) != Some(state);
            }
            DesktopEvent::Workspace { workspace, output, index, number, active } => {
                let number = Some(number).filter(|number| *number != 0);
                let now = Workspace { output, index, number, active: active != 0 };
                let before = self.workspaces.insert(workspace, now);
                self.turns += u64::from(before.is_some_and(|before| before.active != now.active));
            }
            DesktopEvent::WorkspaceRemoved { workspace } => {
                self.workspaces.remove(&workspace);
                self.laid_out.remove(&workspace);
            }
            DesktopEvent::WorkspaceLayout { workspace, layout, own } => {
                self.laid_out.insert(workspace, LaidOut { layout, own: own != 0 });
            }
            DesktopEvent::Window { window, workspace, parent, app_id, title, state } => {
                let state = WindowState::from_bits_truncate(state.into());
                let is = |one| state.contains(one);
                let known = Window {
                    workspace,
                    parent,
                    app_id,
                    title,
                    minimized: is(WindowState::Minimized),
                    urgent: is(WindowState::Urgent),
                    maximized: is(WindowState::Maximized),
                    fullscreen: is(WindowState::Fullscreen),
                    above: is(WindowState::Above),
                    sticky: is(WindowState::Sticky),
                    hanging: is(WindowState::Hanging),
                    attached: is(WindowState::Attached),
                    game: is(WindowState::Game),
                };
                if self.windows.insert(window, known).is_none() {
                    // The model comes in the order of the focus. Later, one that opens without it was never used.
                    let at = if self.whole { 0 } else { self.recent.len() };
                    self.recent.insert(at, window);
                }
            }
            DesktopEvent::WindowRemoved { window } => {
                self.windows.remove(&window);
                self.previews.remove(&window);
                self.recent.retain(|known| *known != window);
            }
            DesktopEvent::Preview { window, width, height } => drop(self.previews.insert(window, (width, height))),
            DesktopEvent::Focus { window } => {
                let before = std::mem::replace(&mut self.focus, (window != 0).then_some(window));
                self.turns += u64::from(before != self.focus);
                if self.recent.contains(&window) {
                    self.recent.retain(|known| *known != window);
                    self.recent.push(window);
                }
            }
            DesktopEvent::WindowCan { can, .. } => {
                self.can = Some(WindowAction::from_bits_truncate(can.into()));
            }
            DesktopEvent::Layout { index, short_name, name } => {
                self.layouts.truncate(index as usize);
                self.layouts.push(Layout { short: short_name.into(), name: name.into() });
            }
            DesktopEvent::ActiveLayout { index } => {
                self.layout = index as usize;
                return true;
            }
            DesktopEvent::LockKeys { on } => {
                let on = Modifiers::from_bits_truncate(on.into());
                self.lock_keys =
                    LockKeys { caps: on.contains(Modifiers::CapsLock), num: on.contains(Modifiers::NumLock) };
                return true;
            }
            DesktopEvent::LayoutSelected { workspace, layout } => {
                self.selected = Some((workspace, layout));
                return true;
            }
            DesktopEvent::DisplaysSelected { arrangement: WEnum::Value(selected), builtin, others } => {
                self.displays = Some(Displays { selected, builtin: builtin != 0, others });
                return true;
            }
            DesktopEvent::Overview { state } | DesktopEvent::OverviewSettled { state } => {
                let going = match state {
                    WEnum::Value(OverviewState::Windows) => Overview::Windows,
                    WEnum::Value(OverviewState::Apps) => Overview::Apps,
                    _ => Overview::Closed,
                };
                let before = (self.overview, self.moving);
                self.turns += u64::from(before.0 == Overview::Closed && going != Overview::Closed);
                (self.overview, self.moving) = (going, moves);
                return before != (going, moves);
            }
            // One of a kind that is not known gets no answer.
            DesktopEvent::Question { serial, about: WEnum::Value(about), app_id, vouched, way_back } => {
                self.question = Some(Question { serial, about, app_id, vouched: vouched == 1, way_back });
                return true;
            }
            DesktopEvent::QuestionGone { serial } => {
                let is_share = self.share_question.take_if(|open| open.serial == serial).is_some();
                return self.question.take_if(|open| open.serial == serial).is_some() || is_share;
            }
            DesktopEvent::ShareQuestion {
                serial,
                app_id,
                purpose: WEnum::Value(purpose),
                kinds: WEnum::Value(kinds),
                several,
                can_be_remembered,
            } => {
                let (several, can_be_remembered) = (several == 1, can_be_remembered == 1);
                self.share_question =
                    Some(ShareQuestion { serial, app_id, purpose, kinds, several, can_be_remembered });
                return true;
            }
            DesktopEvent::Share { share, .. } => {
                self.shares.insert(share, SharePurpose::Cast);
                return true;
            }
            DesktopEvent::ShareIs { share, purpose: WEnum::Value(purpose) } => {
                self.shares.insert(share, purpose);
                return true;
            }
            DesktopEvent::ShareGone { share } => return self.shares.remove(&share).is_some(),
            DesktopEvent::Locked { on } => {
                return std::mem::replace(&mut self.locked, on == 1) != self.locked;
            }
            DesktopEvent::Awake { seconds } => {
                self.awake = match seconds {
                    0 => None,
                    u32::MAX => Some(None),
                    seconds => Some(Some(Instant::now() + Duration::from_secs(seconds.into()))),
                };
                return true;
            }
            DesktopEvent::X11 { scale } => {
                let scale = (scale > 0.).then_some(scale);
                return std::mem::replace(&mut self.x11, scale) != scale;
            }
            DesktopEvent::Done => {
                self.whole = true;
                return true;
            }
            _ => {}
        }
        false
    }

    /// The output that is a display of GPUI's, once the compositor has told of it.
    pub fn output(&self, display: DisplayId, cx: &App) -> Option<(u32, &Output)> {
        let uuid = cx.find_display(display)?.uuid().ok()?;
        self.outputs.iter().find(|(_, output)| output.uuid() == uuid).map(|(id, output)| (*id, output))
    }

    /// What there is to see of it on a display.
    pub fn seen(&self, display: DisplayId, cx: &App) -> Seen {
        let (output, size) = self.output(display, cx).map(|(id, output)| (id, output.size)).unzip();
        let (workspaces, at, number) = output.map_or((0, 0, None), |output| self.view(output));
        Seen {
            output,
            size: size.unwrap_or_default(),
            workspaces,
            at,
            number,
            overview: self.overview,
            layout: self.sources.shown(self),
            sticky: self.sticky.clone(),
            lock_keys: self.lock_keys,
        }
    }

    /// GPUI's display of the primary output.
    pub fn primary(&self, cx: &App) -> Option<DisplayId> {
        self.display(self.outputs.values().find(|output| output.primary)?, cx)
    }

    pub(crate) fn display(&self, output: &Output, cx: &App) -> Option<DisplayId> {
        let uuid = output.uuid();
        cx.displays().iter().find(|display| display.uuid().ok() == Some(uuid)).map(|display| display.id())
    }

    /// The display that is one with the machine.
    pub fn built_in(&self, cx: &App) -> Option<DisplayId> {
        self.display(self.outputs.values().find(|output| output.built_in)?, cx)
    }

    pub(crate) fn popup_display(&self, cx: &App) -> Option<DisplayId> {
        self.popup_on.and_then(|id| self.display(self.outputs.get(&id)?, cx)).or_else(|| self.in_use(cx))
    }

    /// The display of the focused window, or else the primary one.
    pub fn in_use(&self, cx: &App) -> Option<DisplayId> {
        let window = self.focus.and_then(|focus| self.windows.get(&focus));
        let output = window.and_then(|window| self.outputs.get(&self.workspaces.get(&window.workspace)?.output));
        output.and_then(|output| self.display(output, cx)).or_else(|| self.primary(cx))
    }

    /// Workspace count, local position and settings number of the active workspace.
    pub fn view(&self, output: u32) -> (usize, usize, Option<u32>) {
        let mut count = 0;
        let mut active = None;
        for workspace in self.workspaces.values().filter(|workspace| workspace.output == output) {
            count += 1;
            if workspace.active {
                active = Some(workspace);
            }
        }
        (count, active.map_or(0, |workspace| workspace.index as usize), active.and_then(|workspace| workspace.number))
    }

    /// Whether a window covers the whole display.
    pub fn is_covered(&self, display: DisplayId, cx: &App) -> bool {
        let Some((output, _)) = self.output(display, cx) else { return false };
        self.windows
            .values()
            .filter(|window| window.fullscreen && !window.minimized)
            .any(|window| self.workspaces.get(&window.workspace).is_some_and(|on| on.output == output && on.active))
    }

    /// The windows from the one used last to the one used longest ago.
    pub fn recent(&self) -> impl Iterator<Item = (u32, &Window)> {
        self.recent.iter().rev().filter_map(|id| Some((*id, self.windows.get(id)?)))
    }

    /// The game that is played: it covers a display and has the keyboard.
    pub fn game(&self) -> Option<u32> {
        self.focus.filter(|focus| self.windows.get(focus).is_some_and(|window| window.game && window.fullscreen))
    }

    /// Another number once the user has gone elsewhere: to a window or a workspace, into the switcher or the overview.
    /// That the overview closes is no such thing.
    pub(crate) fn turns(&self) -> u64 {
        self.turns
    }

    /// The keyboard layout in use.
    pub fn layout(&self) -> Option<&Layout> {
        self.layouts.get(self.layout)
    }

    pub(crate) fn select_layout(&self, index: usize) {
        self.command(|desktop| desktop.set_layout(index as u32));
    }

    pub(crate) fn visual_alert(&self) {
        self.newer(11, |desktop| desktop.visual_alert());
    }

    /// Goes to the next keyboard layout.
    pub fn next_layout(&self) {
        let next = (self.layout + 1) % self.layouts.len().max(1);
        self.command(|desktop| desktop.set_layout(next as u32));
    }

    /// Has the windows of a workspace laid out in another way, or as those of its display.
    pub fn lay_out(&self, workspace: u32, layout: Option<&str>) {
        self.command(|desktop| desktop.set_workspace_layout(workspace, layout.map(ToOwned::to_owned)));
    }

    /// Has the displays used in this way.
    pub fn arrange(&self, way: Arrangement) {
        self.command(|desktop| desktop.set_displays(way));
    }

    /// Goes to a window.
    pub fn activate(&self, window: u32) {
        self.command(|desktop| desktop.activate_window(window));
    }

    /// Has the switcher at another window.
    pub fn select(&self, window: u32) {
        self.command(|desktop| desktop.select_window(window));
    }

    /// Gives a window that hangs more time.
    pub fn wait_for(&self, window: u32) {
        self.command(|desktop| desktop.wait_for_window(window));
    }

    /// Ends the app of a window that hangs.
    pub fn end(&self, window: u32) {
        self.command(|desktop| desktop.end_window(window));
    }

    /// Asks a window to close.
    pub fn close(&self, window: u32) {
        self.command(|desktop| desktop.close_window(window));
    }

    /// Asks a window to close, and before it the dialogs that are attached to it, since many an app stays open for those.
    pub fn close_whole(&self, window: u32) {
        let dialogs = self.windows.iter().filter(|(_, other)| other.attached && other.parent == window);
        dialogs.for_each(|(dialog, _)| self.close_whole(*dialog));
        self.close(window);
    }

    /// Turns one state of a window on or off.
    pub fn set_state(&self, window: u32, state: WindowState, on: bool) {
        self.command(|desktop| desktop.set_window_state(window, state, on.into()));
    }

    /// Does one thing of the window menu.
    pub fn act_on(&self, window: u32, action: WindowAction) {
        self.command(|desktop| desktop.act_on_window(window, action));
    }

    /// The question to show now.
    pub fn asks(&self) -> Option<&Question> {
        self.question.as_ref().filter(|_| !self.proves && !self.agents_ask)
    }

    /// Whether something else than the end of the session is asked now.
    pub fn is_asking(&self) -> bool {
        self.proves || self.agents_ask || self.question.is_some() || self.share_question.is_some()
    }

    /// Whether the user is asked for a password from now on.
    pub fn set_proves(&mut self, proves: bool, cx: &mut Context<Self>) {
        self.proves = proves;
        cx.notify();
    }

    /// Whether polkit asks for a password now.
    pub fn is_proving(&self) -> bool {
        self.proves
    }

    /// Whether an agent asks something from now on.
    pub fn set_agents_ask(&mut self, asks: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.agents_ask, asks) != asks {
            cx.notify();
        }
    }

    /// Answers the question of this serial, if it is still open.
    pub fn answer(&mut self, serial: u32, answer: Answer, cx: &mut Context<Self>) {
        if self.question.take_if(|open| open.serial == serial).is_some() {
            self.command(|desktop| desktop.answer(serial, answer));
            cx.notify();
        }
    }

    /// The question what to share, to show now.
    pub fn asks_to_share(&self) -> Option<&ShareQuestion> {
        self.share_question.as_ref().filter(|_| !self.proves && !self.agents_ask)
    }

    /// Chooses a display for it.
    pub fn choose_display(&self, serial: u32, output: u32) {
        self.command(|desktop| desktop.choose_display(serial, output));
    }

    /// Chooses a window for it.
    pub fn choose_window(&self, serial: u32, window: u32) {
        self.command(|desktop| desktop.choose_window(serial, window));
    }

    /// Chooses a piece of a display for it.
    pub fn choose_area(&self, serial: u32, output: u32, [x, y, width, height]: [f64; 4]) {
        self.command(|desktop| desktop.choose_area(serial, output, x, y, width, height));
    }

    /// Has the app remembered with the answer.
    pub fn remember_share(&self, serial: u32) {
        self.command(|desktop| desktop.remember(serial));
    }

    /// Answers it, if it is still open.
    pub fn answer_to_share(&mut self, serial: u32, answer: Answer, cx: &mut Context<Self>) {
        if self.share_question.take_if(|open| open.serial == serial).is_some() {
            self.command(|desktop| desktop.answer(serial, answer));
            cx.notify();
        }
    }

    /// Whether an app may show the session to somebody.
    pub fn is_seen_by_others(&self) -> bool {
        self.shares.values().any(|purpose| *purpose != SharePurpose::Capture)
    }

    /// What the stop of everything that is shared says: that of the most that an app can do.
    pub fn stop_label(&self) -> &'static str {
        let has = |of| self.shares.values().any(|purpose| *purpose == of);
        if has(SharePurpose::Control) {
            words::STOP_CONTROL
        } else if has(SharePurpose::Capture) && !has(SharePurpose::Cast) {
            words::STOP_CAPTURE
        } else {
            words::STOP_SHARING
        }
    }

    /// Ends everything that is shared.
    pub fn end_shares(&self) {
        self.command(|desktop| self.shares.keys().for_each(|share| desktop.end_share(*share)));
    }

    /// Scroll to the nearest occupied workspace in this direction on this output.
    pub fn step(&self, output: u32, by: i32, together: bool) {
        let (_, at, _) = self.view(output);
        let to = self
            .workspaces
            .iter()
            .filter(|(id, workspace)| {
                workspace.output == output
                    && (workspace.index as usize).cmp(&at) == by.cmp(&0)
                    && self.windows.values().any(|window| {
                        window.workspace == **id
                            || together
                                && self.workspaces.get(&window.workspace).is_some_and(|w| w.index == workspace.index)
                    })
            })
            .min_by_key(|(_, workspace)| (workspace.index as usize).abs_diff(at));
        if let Some((id, _)) = to {
            self.command(|desktop| desktop.activate_workspace(*id));
        }
    }

    /// Keeps the machine awake for so long, or for good, or no more.
    pub fn keep_awake(&self, wanted: Option<Option<Duration>>) {
        let seconds = match wanted {
            None => 0,
            Some(None) => u32::MAX,
            Some(Some(time)) => u32::try_from(time.as_secs()).unwrap_or(u32::MAX),
        };
        self.command(|desktop| desktop.keep_awake(seconds));
    }

    /// Locks the session, with the motion that a user sees who asked for it.
    pub fn lock(&self) {
        self.newer(3, DwergDesktopV1::lock);
    }

    /// Ends the session, which the user has said yes to.
    pub fn end_session(&self, end: End) {
        let how = match end {
            End::LogOut => Leave::LogOut,
            End::Restart => Leave::Restart,
            End::PowerOff => Leave::PowerOff,
        };
        self.newer(2, |desktop| desktop.end_session(how));
    }

    /// Opens or closes the overview.
    pub fn show(&self, overview: Overview) {
        let state = match overview {
            Overview::Closed => OverviewState::Closed,
            Overview::Windows => OverviewState::Windows,
            Overview::Apps => OverviewState::Apps,
        };
        self.command(|desktop| desktop.show_overview(state));
    }

    pub(crate) fn capture_desktop(&self) -> Option<DwergDesktopV1> {
        self.commands.clone().filter(|desktop| desktop.version() >= 5)
    }

    pub(crate) fn capture_targets(&self, output: u32) -> bool {
        if self.commands.as_ref().is_none_or(|desktop| desktop.version() < 5) {
            return false;
        }
        self.command(|desktop| desktop.capture_targets(output));
        true
    }

    pub(crate) fn set_extra_brightness(&self, enabled: bool) {
        self.newer(4, |desktop| desktop.set_extra_brightness(enabled.into()));
    }

    pub(crate) fn set_place(&self, latitude: f64, longitude: f64) {
        self.newer(11, |desktop| desktop.set_place(latitude, longitude));
    }

    /// Has no night light until tomorrow, or takes that back.
    pub(crate) fn skip_night_light(&self, skip: bool) {
        self.newer(11, |desktop| desktop.skip_night_light(skip.into()));
    }

    /// The colour of the light in the room in kelvin, or 0.
    pub(crate) fn set_room_light(&self, kelvin: u32) {
        self.newer(11, |desktop| desktop.set_room_light(kelvin));
    }

    pub(crate) fn offer_colour_profile(&self, output: u32, file: Option<&Path>) {
        let file = file.and_then(Path::to_str).map(ToOwned::to_owned);
        self.newer(11, |desktop| desktop.offer_colour_profile(output, file));
    }

    /// Says where a point of the bar is in X11. Without X11 that is nowhere. The next menu of the old program with this icon
    /// opens there.
    pub(crate) fn place_x11(
        &mut self,
        panel: &DwergSurfaceV1,
        (x, y): (f64, f64),
        icon: Option<u32>,
        then: impl FnOnce((i32, i32), &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.x11.is_none() {
            return cx.defer(move |cx| then((0, 0), cx));
        }
        self.x11_places.push_back(Box::new(then));
        self.command(|desktop| desktop.place_x11(panel, x, y));
        if let Some(icon) = icon {
            self.newer(13, |desktop| desktop.x11_icon_clicked(icon));
        }
    }

    /// Opens or closes the popup of this name on the output in use, as its key does.
    pub fn toggle(&self, name: &str) {
        self.command(|desktop| desktop.toggle_surface(name.to_owned()));
    }

    pub(crate) fn layout_provider(&self, id: &str) {
        self.newer(7, |desktop| desktop.layout_provider(id.to_owned()));
    }

    pub(crate) fn layout_answer(&self, serial: u32, tree: String) {
        self.newer(7, |desktop| desktop.layout_answer(serial, tree));
    }

    /// The same for what a compositor from before the last update does not know. To send it that would end the connection.
    fn newer(&self, since: u32, send: impl FnOnce(&DwergDesktopV1)) {
        self.command(|desktop| match desktop.version() {
            version if version >= since => send(desktop),
            _ => tracing::warn!("the compositor is older than the shell, until the next login"),
        });
    }

    fn command(&self, send: impl FnOnce(&DwergDesktopV1)) {
        if let Some(desktop) = &self.commands {
            send(desktop);
            surface::wayland_flush(desktop);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A desktop with a window of each of these apps, numbered from 1 and each used after the one before it.
    pub(crate) fn with_windows(apps: &[&str]) -> Desktop {
        let mut desktop = Desktop::default();
        for (app_id, number) in apps.iter().zip(1..) {
            let mut opened = window(number, app_id);
            if let DesktopEvent::Window { title, .. } = &mut opened {
                *title = format!("Title {number}");
            }
            desktop.apply(opened);
            desktop.apply(DesktopEvent::Focus { window: number });
        }
        desktop
    }

    fn window(window: u32, app_id: &str) -> DesktopEvent {
        let state = WEnum::Value(WindowState::empty());
        DesktopEvent::Window { window, workspace: 1, parent: 0, app_id: app_id.into(), title: String::new(), state }
    }

    fn recent(desktop: &Desktop) -> Vec<u32> {
        desktop.recent().map(|(id, _)| id).collect()
    }

    #[test]
    fn windows_are_in_the_order_of_their_last_use() {
        let mut desktop = Desktop::default();
        [window(1, "a"), window(2, "b"), window(3, "c"), DesktopEvent::Focus { window: 2 }, DesktopEvent::Done]
            .into_iter()
            .for_each(|event| {
                desktop.apply(event);
            });
        assert_eq!(recent(&desktop), [2, 3, 1]);
        desktop.apply(window(4, "d"));
        assert_eq!(recent(&desktop), [2, 3, 1, 4], "it opened behind the others");
        desktop.apply(DesktopEvent::Focus { window: 4 });
        desktop.apply(DesktopEvent::Focus { window: 0 });
        assert_eq!((recent(&desktop), desktop.focus), (vec![4, 2, 3, 1], None));
        desktop.apply(DesktopEvent::WindowRemoved { window: 2 });
        assert_eq!(recent(&desktop), [4, 3, 1]);
    }

    #[test]
    fn the_user_goes_elsewhere_with_the_focus_a_workspace_and_the_overview_that_opens() {
        let mut desktop = with_windows(&["a", "b"]);
        let overview = |state| DesktopEvent::Overview { state: WEnum::Value(state) };
        let settled = |state| DesktopEvent::OverviewSettled { state: WEnum::Value(state) };
        let workspace = |active| DesktopEvent::Workspace { workspace: 1, output: 7, index: 0, number: 1, active };
        for (event, goes) in [
            (overview(OverviewState::Windows), true),
            (settled(OverviewState::Windows), false),
            (overview(OverviewState::Closed), false),
            (settled(OverviewState::Closed), false),
            (DesktopEvent::Focus { window: 2 }, false),
            (DesktopEvent::Focus { window: 1 }, true),
            (window(3, "c"), false),
            (workspace(1), false),
            (workspace(1), false),
            (workspace(0), true),
        ] {
            let (before, said) = (desktop.turns(), format!("{event:?}"));
            desktop.apply(event);
            assert_eq!(desktop.turns() != before, goes, "{said}");
        }
    }

    #[test]
    fn a_change_is_seen_when_it_is_whole() {
        let mut desktop = Desktop::default();
        let on = |output, workspace, index, active| {
            let number = index + 1;
            DesktopEvent::Workspace { workspace, output, index, number, active }
        };
        let workspace = |workspace, index, active| on(7, workspace, index, active);
        assert!(!desktop.apply(workspace(1, 0, 0)));
        assert!(!desktop.apply(workspace(2, 1, 1)));
        assert!(!desktop.apply(on(8, 3, 0, 1)));
        assert!(desktop.apply(DesktopEvent::Done));
        assert_eq!(
            (desktop.view(7), desktop.view(8), desktop.view(9)),
            ((2, 1, Some(2)), (1, 0, Some(1)), (0, 0, None))
        );
        desktop.apply(DesktopEvent::Workspace { workspace: 4, output: 9, index: 0, number: 0, active: 1 });
        desktop.apply(DesktopEvent::Done);
        assert_eq!(desktop.view(9), (1, 0, None));
        desktop.apply(DesktopEvent::Workspace { workspace: 3, output: 8, index: 0, number: 4, active: 1 });
        assert_eq!(desktop.view(8), (1, 0, Some(4)));
        assert_eq!([2, 4].map(|id| desktop.workspaces[&id].number), [Some(2), None]);
    }
}
