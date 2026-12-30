use crate::model::Desktop;
use dwerg_services::bus::{Inbox, hear_from};
use dwerg_settings::{GamePower, GameRefresh, NotWritten, OverlayPlane, Settings, Tearing, Value, write, write_app};
use dwerg_ui::gpui::{App, AppContext};
use std::{
    collections::{HashMap, VecDeque},
    future::poll_fn,
    path::Path,
    pin::pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::Poll,
};
use zbus::{Connection, MatchRule, Message, message::Type};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Row {
    Refresh,
    Tear,
    Screen,
    Power,
    Overlay,
    Reset,
    Notices,
    Close,
}

pub(super) struct Choice {
    pub row: Row,
    pub label: &'static str,
    key: &'static str,
    values: Vec<(String, String)>,
    pub at: usize,
}

impl Choice {
    fn new(row: Row, label: &'static str, key: &'static str, options: &[(&str, &str)], at: usize) -> Self {
        let values = options.iter().map(|(value, name)| (value.to_string(), name.to_string())).collect();
        Self { row, label, key, values, at }
    }
    pub fn all(settings: &Settings, id: &str, desktop: &Desktop) -> Vec<Self> {
        let app = settings.apps.get(id);
        let vrr = match app.and_then(|a| a.vrr) {
            Some(GameRefresh::On) => 1,
            Some(GameRefresh::Off) => 2,
            _ => 0,
        };
        let tear = match app.and_then(|a| a.tearing) {
            Some(Tearing::Always) => 1,
            Some(Tearing::Never) => 2,
            _ => 0,
        };
        let power = match app.and_then(|a| a.power_profile) {
            Some(GamePower::Performance) => 1,
            Some(GamePower::Saver) => 2,
            _ => 0,
        };
        let overlay = usize::from(app.and_then(|a| a.overlay_plane) == Some(OverlayPlane::Off));
        let mut screen = Self::new(Row::Screen, "Screen at next start", "output", &[("", "Game’s choice")], 0);
        let selected = settings
            .windows
            .rule
            .iter()
            .rev()
            .filter(|rule| rule.app.as_deref() == Some(id) && rule.title.is_none())
            .find_map(|r| r.output.as_ref());
        for output in desktop.outputs.values() {
            if selected == Some(&output.name) {
                screen.at = screen.values.len();
            }
            screen.values.push((output.name.clone(), output.name.clone()));
        }
        vec![
            Self::new(Row::Refresh, "Variable refresh", "vrr", &[("", "As usual"), ("on", "On"), ("off", "Off")], vrr),
            Self::new(
                Row::Tear,
                "Tearing",
                "tearing",
                &[("", "When requested"), ("always", "Always"), ("never", "Never")],
                tear,
            ),
            screen,
            Self::new(
                Row::Power,
                "Power mode",
                "power-profile",
                &[("", "As usual"), ("performance", "Performance"), ("power-saver", "Power saver")],
                power,
            ),
            Self::new(Row::Overlay, "Overlay plane", "overlay-plane", &[("", "Automatic"), ("off", "Off")], overlay),
        ]
    }
    pub fn text(&self) -> String {
        self.values[self.at].1.clone()
    }
    pub fn step(&mut self, by: i32) -> Change {
        self.at = (self.at as i32 + by).rem_euclid(self.values.len() as i32) as usize;
        Change(self.key, (self.at != 0).then(|| self.values[self.at].0.clone()))
    }
}

pub(super) struct Change(&'static str, Option<String>);
impl Change {
    pub fn save(&self, file: &Path, id: &str) -> Result<(), NotWritten> {
        if self.0 != "output" {
            return write_app(file, id, self.0, self.1.as_deref().map(Value::from));
        }
        // A screen choice must leave a workspace or placement rule for this same app intact.
        write(file, "windows.rule", |old| {
            let mut rules = match old {
                Some(Value::Array(rows)) => rows,
                _ => Vec::new(),
            };
            rules.retain_mut(|row| {
                if row.get("app").and_then(Value::as_str) != Some(id) || row.get("title").is_some() {
                    return true;
                }
                let Some(table) = row.as_table_mut() else { return true };
                table.remove("output").is_none() || table.len() > 1
            });
            if let Some(output) = &self.1 {
                let mut row = Value::Table(Default::default());
                if let Some(table) = row.as_table_mut() {
                    table.insert("app".into(), id.into());
                    table.insert("output".into(), output.clone().into());
                }
                rules.push(row);
            }
            (!rules.is_empty()).then_some(Value::Array(rules))
        })
        .map(drop)
    }
}

#[derive(Default)]
pub(crate) struct Power {
    held: Option<(u32, GamePower, async_channel::Sender<()>)>,
    overrides: HashMap<u32, (GamePower, Arc<AtomicBool>)>,
}

impl Power {
    pub(crate) fn follow(&mut self, desktop: &Desktop, settings: &Settings, cx: &App) {
        let profile_for = |id| {
            let window = desktop.windows.get(&id).filter(|w| w.game)?;
            let mode = settings.apps.get(&window.app_id)?.power_profile?;
            (mode != GamePower::Unchanged).then_some(mode)
        };
        self.overrides.retain(|&id, (mode, _)| profile_for(id) == Some(*mode));
        let wanted = desktop.focus.filter(|_| !desktop.locked).and_then(|id| Some((id, profile_for(id)?)));
        if self.held.as_ref().map(|(id, mode, _)| (*id, *mode)) == wanted {
            return;
        }
        self.held = None;
        let Some((id, mode)) = wanted else { return };
        let (_, overridden) = self.overrides.entry(id).or_insert_with(|| (mode, Arc::default()));
        if overridden.load(Ordering::Acquire) {
            return;
        }
        let overridden = overridden.clone();
        let (stop, ended) = async_channel::bounded(1);
        self.held = Some((id, mode, stop));
        cx.background_spawn(async move {
            let profile = if mode == GamePower::Performance { "performance" } else { "power-saver" };
            let holds = async { hold(&dwerg_services::bus::system().await?, profile, ended, overridden).await };
            if let Err(error) = holds.await {
                tracing::debug!("power profile: {error}");
            }
        })
        .detach();
    }
}

/// The daemon that gave a hold, and its number there. After a restart the daemon counts from the start.
type Hold = (String, u32);

/// Whether the daemon has let go of a hold because the user chose a profile. It answers who holds one before it says anything
/// of that hold, so of what comes before our number is known only the newest can be ours.
#[derive(Default)]
struct Releases {
    ours: Option<Hold>,
    early: VecDeque<Hold>,
    is_released: bool,
}

const MAX_EARLY: usize = 256;

impl Inbox for Releases {
    fn put(&mut self, message: &Message) {
        let header = message.header();
        let (Some(daemon), Ok(cookie)) = (header.sender(), message.body().deserialize::<u32>()) else { return };
        let hold = (daemon.to_string(), cookie);
        if self.ours.is_some() {
            self.is_released |= self.ours.as_ref() == Some(&hold);
            return;
        }
        if self.early.len() == MAX_EARLY {
            self.early.pop_front();
        }
        self.early.push_back(hold);
    }
}

const DAEMON: &str = "org.freedesktop.UPower.PowerProfiles";
const PATH: &str = "/org/freedesktop/UPower/PowerProfiles";

async fn hold(
    bus: &Connection,
    profile: &str,
    ended: async_channel::Receiver<()>,
    overridden: Arc<AtomicBool>,
) -> zbus::Result<()> {
    let rule = MatchRule::builder().msg_type(Type::Signal).sender(DAEMON)?.interface(DAEMON)?;
    let rule = rule.member("ProfileReleased")?.build();
    let mut releases = hear_from(bus, DAEMON, [rule], Releases::default()).await?;
    if ended.is_closed() || overridden.load(Ordering::Acquire) {
        return Ok(());
    }
    let what = &(profile, "Playing a game", "dwerg");
    let held = bus.call_method(Some(DAEMON), PATH, Some(DAEMON), "HoldProfile", what).await?;
    let ours: Hold = (held.header().sender().map(ToString::to_string).unwrap_or_default(), held.body().deserialize()?);
    releases.with(|all| {
        all.is_released = std::mem::take(&mut all.early).contains(&ours);
        all.ours = Some(ours.clone());
    });
    let mut ended = pin!(ended.recv());
    let mut released = pin!(releases.next_of(|all| all.is_released.then_some(())));
    let mut is_gone = false;
    let cancelled = poll_fn(|cx| {
        if !is_gone && let Poll::Ready(released) = released.as_mut().poll(cx) {
            if released.is_some() {
                return Poll::Ready(true);
            }
            is_gone = true;
        }
        ended.as_mut().poll(cx).map(|_| false)
    })
    .await;
    if cancelled {
        overridden.store(true, Ordering::Release);
        return Ok(());
    }
    // Another daemon can have given the number to somebody else.
    bus.call_method(Some(&*ours.0), PATH, Some(DAEMON), "ReleaseProfile", &(ours.1,)).await.map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resetting_the_display_preserves_workspace_and_other_settings() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        let id = "org.example.Game";
        std::fs::write(&file, "[[windows.rule]]\napp='org.example.Game'\nworkspace=2\n").unwrap();
        for (key, value) in [
            ("power-profile", "performance"),
            ("tearing", "always"),
            ("vrr", "off"),
            ("overlay-plane", "off"),
            ("output", "DP-1"),
        ] {
            Change(key, Some(value.into())).save(&file, id).unwrap();
        }
        let settings = dwerg_settings::read_settings(&file, None).0;
        assert_eq!(settings.apps[id].tearing, Some(Tearing::Always));
        assert_eq!(settings.apps[id].vrr, Some(GameRefresh::Off));
        assert_eq!(settings.apps[id].power_profile, Some(GamePower::Performance));
        assert_eq!(settings.apps[id].overlay_plane, Some(OverlayPlane::Off));
        assert_eq!(settings.windows.rule.last().unwrap().output.as_deref(), Some("DP-1"));
        for key in ["power-profile", "tearing", "vrr", "overlay-plane", "output"] {
            Change(key, None).save(&file, id).unwrap();
        }
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(
            !["power-profile", "tearing", "vrr", "overlay-plane", "output"].iter().any(|key| text.contains(key)),
            "{text}"
        );
        let settings = dwerg_settings::read_settings(&file, None).0;
        assert_eq!(settings.windows.rule.len(), 1);
        assert_eq!(settings.windows.rule[0].workspace, Some(2));
    }
}
