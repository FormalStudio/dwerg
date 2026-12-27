//! The drives that can be taken out, and the menu that opens their folders and lets go of them.

use std::{collections::HashMap, path::PathBuf};

use dwerg_services::drives::{self, Drive};
use dwerg_settings::Bar;
use dwerg_ui::gpui::{App, AppContext, Context, DisplayId, Entity, SharedString, Task};

use super::tray::Seat;
use crate::{
    dialog,
    menu::Row,
    popup::{Popup, Under, sheet},
    surface::activation_token,
    words,
};

/// The drives that can be taken out.
pub struct Drives {
    /// Whether this shell asks for them.
    asks: bool,
    follows: Option<Task<()>>,
    service: Option<drives::Drives>,
    drives: Vec<Drive>,
    /// Those that were asked to let go: nothing while they are at it, or why they did not.
    ejected: HashMap<String, Option<SharedString>>,
    pub(super) popup: Entity<Popup>,
    open: Option<Seat>,
}

impl Drives {
    /// Without any. With `asks` it has those of the machine, while the bar has a place for them.
    pub fn new(asks: bool, cx: &mut Context<Self>) -> Self {
        let popup = cx.new(|_| Popup::default());
        cx.observe(&popup, |drives, popup, cx| {
            if popup.read(cx).opened {
                cx.notify();
            } else if !popup.read(cx).is_open() && drives.open.take().is_some() {
                // Why something failed is said once.
                drives.ejected.retain(|_, failed| failed.is_none());
                cx.notify();
            }
        })
        .detach();
        let (service, drives, ejected) = (None, Vec::new(), HashMap::new());
        Self { asks, follows: None, service, drives, ejected, popup, open: None }
    }

    /// Follows the settings.
    pub fn set(&mut self, bar: &Bar, cx: &mut Context<Self>) {
        let has_room = [&bar.left, &bar.center, &bar.right].into_iter().flatten().any(|item| item == "drives");
        let follows = self.asks && has_room;
        if follows && self.follows.is_none() {
            self.follows = Some(cx.spawn(async move |this, cx| {
                let follow = async {
                    let service = drives::Drives::connect().await?;
                    this.update(cx, |this, _| this.service = Some(service.clone())).ok();
                    let hear = |now| drop(this.update(cx, |this, cx| this.hear(now, cx)));
                    service.follow(hear).await
                };
                if let Err(error) = follow.await {
                    tracing::warn!("no drives in the bar: {error}");
                }
            }));
        } else if !follows && self.follows.take().is_some() {
            self.service = None;
            self.hear(Vec::new(), cx);
        }
    }

    fn hear(&mut self, now: Vec<Drive>, cx: &mut Context<Self>) {
        self.drives = now;
        self.ejected.retain(|id, _| self.drives.iter().any(|drive| drive.id.as_str() == id));
        self.refresh(cx);
        cx.notify();
    }

    /// Whether there is one.
    pub fn are_there(&self) -> bool {
        !self.drives.is_empty()
    }

    /// Whether the menu is open on a display.
    pub fn is_open_on(&self, display: DisplayId) -> bool {
        self.open.as_ref().is_some_and(|seat| seat.display == display)
    }

    /// Opens the menu, or closes it.
    pub fn press(&mut self, seat: Seat, cx: &mut Context<Self>) {
        let is_its = self.is_open_on(seat.display);
        self.popup.read(cx).close();
        if !is_its {
            self.open_later(seat, cx);
        }
    }

    /// The bar's window has the press now, and the menu is measured in it.
    fn open_later(&self, seat: Seat, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        cx.defer(move |cx| drop(this.update(cx, |this, cx| this.show(seat, cx))));
    }

    fn show(&mut self, seat: Seat, cx: &mut Context<Self>) {
        if self.drives.is_empty() {
            return;
        }
        let (window, desktop, by_key) = (seat.bar.window(), seat.desktop.clone(), seat.by_key);
        let under = Under { bar: seat.bar.clone(), display: seat.display, rect: seat.rect };
        self.open = Some(seat);
        let rows = self.rows(cx);
        let opened = window.update(cx, |_, window, cx| sheet(rows, &desktop, window, cx)).and_then(|sheet| {
            self.popup
                .update(cx, |popup, cx| popup.open("drives", words::DRIVES.into(), sheet, Some(under), by_key, cx))
        });
        if let Err(error) = opened {
            tracing::error!("no menu of drives: {error:#}");
            self.open = None;
        }
        cx.notify();
    }

    fn refresh(&self, cx: &mut Context<Self>) {
        let Some(seat) = &self.open else { return };
        if self.drives.is_empty() {
            return self.popup.read(cx).close();
        }
        let (rows, desktop) = (self.rows(cx), seat.desktop.clone());
        self.popup.update(cx, |popup, cx| popup.set(rows, &desktop, cx));
    }

    fn rows(&self, cx: &Context<Self>) -> Vec<Vec<Row>> {
        let of_drive = |drive: &Drive| {
            let folder = |volume: &drives::Volume| {
                let folder = volume.folder.clone();
                Row::new(dialog::plain(&volume.name), move |cx: &mut App| open(folder.clone(), cx))
            };
            let mut rows: Vec<_> = drive.volumes.iter().map(folder).collect();
            if !drive.can_eject {
                return rows;
            }
            let name = dialog::plain(&drive.name);
            let asked = self.ejected.get(drive.id.as_str());
            let (this, of) = (cx.weak_entity(), drive.clone());
            let run = move |cx: &mut App| {
                let (this, of) = (this.clone(), of.clone());
                // The menu is in use while it calls this.
                cx.defer(move |cx| drop(this.update(cx, |this, cx| this.eject(of, cx))));
            };
            let is_at_it = asked.is_some_and(Option::is_none);
            let label = if is_at_it { words::ejecting(&name) } else { words::eject(&name) };
            rows.push(Row { enabled: !is_at_it, ..Row::new(label, run) });
            rows.extend(asked.cloned().flatten().map(|why| Row { enabled: false, ..Row::new(why, |_| {}) }));
            rows
        };
        self.drives.iter().map(of_drive).collect()
    }

    fn eject(&mut self, drive: Drive, cx: &mut Context<Self>) {
        let Some(service) = self.service.clone() else { return };
        // The menu closes with this, and it opens again with what went wrong. That can be known before it has closed.
        let (id, seat) = (drive.id.as_str().to_owned(), self.open.take());
        self.ejected.insert(id.clone(), None);
        cx.spawn(async move |this, cx| {
            let Err(error) = service.eject(&drive).await else { return };
            tracing::warn!("{} can not be taken out: {error}", drive.name);
            let why = if drives::is_busy(&error) { words::DRIVE_IS_BUSY } else { words::DRIVE_STAYS };
            let tell = |this: &mut Self, cx: &mut Context<Self>| {
                if !this.drives.iter().any(|drive| drive.id.as_str() == id) {
                    return;
                }
                this.ejected.insert(id, Some(why.into()));
                match seat {
                    Some(seat) if this.open.is_none() => this.open_later(seat, cx),
                    _ => this.refresh(cx),
                }
            };
            this.update(cx, tell).ok();
        })
        .detach();
        cx.notify();
    }
}

fn open(folder: PathBuf, cx: &mut App) {
    activation_token("", cx, move |token, cx| {
        cx.spawn(async move |_| {
            if let Err(error) = drives::show(&folder, &token.unwrap_or_default()).await {
                tracing::warn!("no file manager shows {}: {error}", folder.display());
            }
        })
        .detach();
    });
}
