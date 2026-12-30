//! A panel made for one game and discarded as soon as the compositor closes it.
mod chart;
mod gpu;
mod profile;
mod view;

use crate::{
    dialog,
    emoji::keys,
    look::Look,
    model::Desktop,
    notifications::{LIST, Notifications},
    surface::{
        InputMethod, KeyState, Placement, Role, State, Surface, SurfaceEvent, SurfaceOptions, TypingEvent, open_surface,
    },
};
use dwerg_settings::Settings;
use dwerg_ui::gpui::{App, AppContext, Context, Entity, EventEmitter, size};
pub(crate) use profile::Power;
use profile::{Change, Choice, Row};
use std::path::PathBuf;
use wayland_client::WEnum;

#[derive(Clone, Default, PartialEq)]
pub(crate) struct Sample {
    pub window: u32,
    pub output: u32,
    pub flags: u32,
    pub fps: u32,
    pub average: u32,
    pub p99: u32,
    pub worst: u32,
    pub hitches: u32,
    pub click: u32,
    pub reason: String,
    pub driver: String,
    pub card: String,
    pub graph: Vec<u8>,
}
impl EventEmitter<Sample> for Desktop {}

struct Panel {
    desktop: Entity<Desktop>,
    notices: Entity<Notifications>,
    surface: Option<Surface>,
    method: Option<InputMethod>,
    window: u32,
    title: String,
    graph: Option<chart::Graph>,
    refresh: Option<bool>,
    choices: Vec<Choice>,
    selected: Row,
    save: Option<async_channel::Sender<Change>>,
    failed: bool,
}

pub(crate) fn open(
    desktop: Entity<Desktop>,
    notices: Entity<Notifications>,
    settings: &Settings,
    file: Option<PathBuf>,
    cx: &mut App,
) -> anyhow::Result<()> {
    let model = desktop.read(cx);
    let Some(window) = model.focus else { return Ok(()) };
    let Some(game) = model.windows.get(&window).filter(|game| game.game) else { return Ok(()) };
    let id = game.app_id.clone();
    let title = dialog::clean(if game.title.is_empty() { &id } else { &game.title }, 65);
    let choices = Choice::all(settings, &id, model);
    let panel = cx.new(|cx| {
        cx.subscribe(&desktop, |panel: &mut Panel, _, sample: &Sample, cx| {
            if panel.window == sample.window {
                let refresh = sample.flags & 1 != 0;
                if panel.refresh != Some(refresh) {
                    if panel.refresh.is_none() && refresh {
                        panel.selected = Row::Refresh;
                    } else if !refresh && panel.selected == Row::Refresh {
                        panel.selected = Row::Tear;
                    }
                    panel.refresh = Some(refresh);
                    cx.notify();
                }
                if let Some(graph) = &panel.graph {
                    graph.update(sample, cx);
                }
            }
        })
        .detach();
        cx.observe(&desktop, |panel: &mut Panel, desktop, cx| {
            if desktop.read(cx).focus != Some(panel.window) {
                panel.close();
            }
        })
        .detach();
        cx.observe(&notices, |_, _, cx| cx.notify()).detach();
        let save = file.filter(|_| !id.is_empty()).map(|file| {
            let (send, recv) = async_channel::unbounded::<Change>();
            let (errors, failed) = async_channel::bounded(1);
            cx.background_spawn(async move {
                while let Ok(change) = recv.recv().await {
                    if let Err(error) = change.save(&file, &id) {
                        tracing::warn!("game profile: {error}");
                        let _ = errors.try_send(());
                    }
                }
            })
            .detach();
            cx.spawn(async move |this, cx| {
                if failed.recv().await.is_ok() {
                    this.update(cx, |this, cx| {
                        this.failed = true;
                        cx.notify();
                    })
                    .ok();
                }
            })
            .detach();
            send
        });
        Panel {
            desktop,
            notices,
            surface: None,
            method: None,
            window,
            title,
            graph: None,
            refresh: None,
            choices,
            selected: Row::Tear,
            save,
            failed: false,
        }
    });
    let style = &Look::of(cx).desktop;
    let options = SurfaceOptions {
        role: Role::Popup,
        name: "game".into(),
        display: None,
        size: size(style.em(view::WIDTH), style.em(view::height(true))),
    };
    let weak = panel.downgrade();
    let listener = move |event, cx: &mut App| {
        weak.update(cx, |panel, cx| match event {
            SurfaceEvent::Update(serial) => {
                if let Some(surface) = &panel.surface {
                    surface.ready(serial);
                    cx.notify();
                }
            }
            SurfaceEvent::Settled(State::Closed) => {
                if let Some(graph) = panel.graph.take() {
                    graph.close(cx);
                }
                if let Some(surface) = panel.surface.take() {
                    surface.window().update(cx, |_, window, _| window.remove_window()).ok();
                }
            }
            _ => {}
        })
        .ok();
    };
    let view = panel.clone();
    let surface = open_surface(cx, options, listener, move |_, _| view)?;
    surface.role().set_placement(Placement::Center);
    let weak = panel.downgrade();
    let method = surface.input_method(cx, move |event, cx| {
        if let TypingEvent::Key { keysym, state: WEnum::Value(state), .. } = event
            && state == KeyState::Pressed
        {
            weak.update(cx, |panel, cx| panel.key(keysym, cx)).ok();
        }
    });
    let graph = chart::Graph::open(&surface, cx).inspect_err(|_| surface.close())?;
    panel.update(cx, |panel, _| {
        panel.graph = Some(graph);
        panel.surface = Some(surface);
        panel.method = method;
    });
    Ok(())
}

impl Panel {
    fn close(&self) {
        if let Some(surface) = &self.surface {
            surface.close();
        }
    }
    fn visible(&self, choice: &Choice) -> bool {
        choice.row != Row::Refresh || self.refresh == Some(true)
    }
    fn key(&mut self, sym: u32, cx: &mut Context<Self>) {
        let mut rows: Vec<_> = self.choices.iter().filter(|c| self.visible(c)).map(|c| c.row).collect();
        rows.push(Row::Reset);
        if self.notices.read(cx).waiting() > 0 {
            rows.push(Row::Notices);
        }
        rows.push(Row::Close);
        let at = rows.iter().position(|row| *row == self.selected).unwrap_or_default();
        match keys::plain(sym) {
            keys::ESCAPE => self.close(),
            keys::TAB | keys::DOWN | keys::UP => {
                let back = sym == keys::UP || sym == 0xfe20;
                self.selected = rows[(at + if back { rows.len() - 1 } else { 1 }) % rows.len()];
                cx.notify();
            }
            keys::ENTER | 32 => self.choose(self.selected, 1, cx),
            keys::LEFT | keys::RIGHT if self.choices.iter().any(|c| c.row == self.selected) => {
                self.choose(self.selected, if sym == keys::LEFT { -1 } else { 1 }, cx);
            }
            _ => {}
        }
    }
    fn choose(&mut self, row: Row, by: i32, cx: &mut Context<Self>) {
        self.selected = row;
        match row {
            Row::Close => return self.close(),
            Row::Notices => return self.desktop.read(cx).toggle(LIST),
            _ => {}
        }
        let Some(save) = &self.save else {
            return;
        };
        for choice in &mut self.choices {
            let change = if row == Row::Reset {
                choice.at = 0;
                choice.step(0)
            } else if row == choice.row {
                choice.step(by)
            } else {
                continue;
            };
            self.failed |= save.try_send(change).is_err();
        }
        cx.notify();
    }
}
