//! The displays that are connected, as the compositor tells programs that arrange them. They are only read here: what is
//! changed goes into the settings.

use std::thread;

use async_channel::Sender;
use dwerg_settings::{Monitor, Place, Size, Turn};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, WEnum, event_created_child,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_output::Transform, wl_registry::WlRegistry},
};
use wayland_protocols_wlr::output_management::v1::client::{
    zwlr_output_head_v1::{self, AdaptiveSyncState, EVT_MODE_OPCODE, ZwlrOutputHeadV1},
    zwlr_output_manager_v1::{self, EVT_HEAD_OPCODE, ZwlrOutputManagerV1},
    zwlr_output_mode_v1::{self, ZwlrOutputModeV1},
};

use crate::News;

/// What a display can show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mode {
    /// Its pixels.
    pub size: Size,
    /// How often in a thousand seconds it shows a new picture.
    pub rate: u32,
    /// Whether the monitor likes it best.
    pub is_preferred: bool,
}

/// How a display is shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Showing {
    /// What it shows, if it is one of its modes.
    pub mode: Option<Mode>,
    /// Where it is among the others.
    pub place: Place,
    /// How it is turned.
    pub turn: Turn,
    /// How much larger everything is drawn on it.
    pub scale: f64,
    /// Whether it can wait for a picture that is late, and may.
    pub varies: bool,
}

/// A display that is connected.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Output {
    /// What it says it is, and where it is connected.
    pub monitor: Monitor,
    /// What it can show.
    pub modes: Vec<Mode>,
    /// What it shows, unless it is off.
    pub showing: Option<Showing>,
}

/// Tells of the displays from now on, until nobody listens or the compositor is gone.
pub fn follow(news: Sender<News>) {
    let run = move || {
        if let Err(error) = read(news) {
            tracing::warn!("the displays are not known: {error}");
        }
    };
    if let Err(error) = thread::Builder::new().name("displays".into()).spawn(run) {
        tracing::error!("the displays are not known: {error}");
    }
}

fn read(news: Sender<News>) -> Result<(), Box<dyn std::error::Error>> {
    let connection = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<Heads>(&connection)?;
    let _manager: ZwlrOutputManagerV1 = globals.bind(&queue.handle(), 2..=4, ())?;
    let mut heads = Heads { news, all: Vec::new() };
    while !heads.news.is_closed() {
        queue.blocking_dispatch(&mut heads)?;
    }
    Ok(())
}

struct Heads {
    news: Sender<News>,
    all: Vec<Head>,
}

struct Head {
    object: ZwlrOutputHeadV1,
    monitor: Monitor,
    modes: Vec<(ZwlrOutputModeV1, Mode)>,
    is_on: bool,
    mode: Option<ZwlrOutputModeV1>,
    place: Place,
    turn: Turn,
    scale: f64,
    varies: bool,
}

impl Head {
    fn output(&self) -> Output {
        let mode = self.modes.iter().find(|(object, _)| Some(object) == self.mode.as_ref()).map(|(_, mode)| *mode);
        let showing = Showing { mode, place: self.place, turn: self.turn, scale: self.scale, varies: self.varies };
        Output {
            monitor: self.monitor.clone(),
            modes: self.modes.iter().map(|(_, mode)| *mode).collect(),
            showing: self.is_on.then_some(showing),
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Heads {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrOutputManagerV1, ()> for Heads {
    fn event(
        heads: &mut Self,
        _: &ZwlrOutputManagerV1,
        event: zwlr_output_manager_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_output_manager_v1::Event::Head { head } => heads.all.push(Head {
                object: head,
                monitor: Monitor::default(),
                modes: Vec::new(),
                is_on: false,
                mode: None,
                place: Place(0, 0),
                turn: Turn::Normal,
                scale: 1.,
                varies: false,
            }),
            zwlr_output_manager_v1::Event::Done { .. } => {
                // In the compositor's order, whose first one is the primary display while nobody says which is.
                let all = heads.all.iter().map(Head::output).collect();
                heads.news.send_blocking(News::Outputs(all)).ok();
            }
            _ => {}
        }
    }

    event_created_child!(Heads, ZwlrOutputManagerV1, [EVT_HEAD_OPCODE => (ZwlrOutputHeadV1, ())]);
}

impl Dispatch<ZwlrOutputHeadV1, ()> for Heads {
    fn event(
        heads: &mut Self,
        object: &ZwlrOutputHeadV1,
        event: zwlr_output_head_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwlr_output_head_v1::Event;
        if matches!(event, Event::Finished) {
            heads.all.retain(|head| head.object != *object);
            object.release();
            return;
        }
        let Some(head) = heads.all.iter_mut().find(|head| head.object == *object) else { return };
        match event {
            Event::Name { name } => head.monitor.connector = name,
            Event::Make { make } => head.monitor.make = make,
            Event::Model { model } => head.monitor.model = model,
            Event::SerialNumber { serial_number } => head.monitor.serial = serial_number,
            Event::Mode { mode } => {
                let nothing = Mode { size: Size { width: 0, height: 0 }, rate: 0, is_preferred: false };
                head.modes.push((mode, nothing));
            }
            Event::Enabled { enabled } => head.is_on = enabled != 0,
            Event::CurrentMode { mode } => head.mode = Some(mode),
            Event::Position { x, y } => head.place = Place(x, y),
            Event::Transform { transform: WEnum::Value(transform) } => head.turn = turn(transform),
            Event::Scale { scale } => head.scale = scale,
            Event::AdaptiveSync { state } => head.varies = state == WEnum::Value(AdaptiveSyncState::Enabled),
            _ => {}
        }
    }

    event_created_child!(Heads, ZwlrOutputHeadV1, [EVT_MODE_OPCODE => (ZwlrOutputModeV1, ())]);
}

impl Dispatch<ZwlrOutputModeV1, ()> for Heads {
    fn event(
        heads: &mut Self,
        object: &ZwlrOutputModeV1,
        event: zwlr_output_mode_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwlr_output_mode_v1::Event;
        if matches!(event, Event::Finished) {
            heads.all.iter_mut().for_each(|head| head.modes.retain(|(mode, _)| mode != object));
            object.release();
            return;
        }
        let mut modes = heads.all.iter_mut().flat_map(|head| &mut head.modes);
        let Some((_, mode)) = modes.find(|(mode, _)| mode == object) else { return };
        match event {
            Event::Size { width, height } => {
                let [width, height] = [width, height].map(|side| side.try_into().unwrap_or(0));
                mode.size = Size { width, height };
            }
            Event::Refresh { refresh } => mode.rate = refresh.try_into().unwrap_or(0),
            Event::Preferred => mode.is_preferred = true,
            _ => {}
        }
    }
}

/// What the settings call it.
fn turn(transform: Transform) -> Turn {
    match transform {
        Transform::_90 => Turn::Quarter,
        Transform::_180 => Turn::Half,
        Transform::_270 => Turn::ThreeQuarters,
        Transform::Flipped => Turn::Flipped,
        Transform::Flipped90 => Turn::FlippedQuarter,
        Transform::Flipped180 => Turn::FlippedHalf,
        Transform::Flipped270 => Turn::FlippedThreeQuarters,
        _ => Turn::Normal,
    }
}
