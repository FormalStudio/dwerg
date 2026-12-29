//! Search past copies without taking the keyboard focus from the destination.

mod history;
mod transfer;
mod view;

use std::{io, os::fd::AsFd, path::PathBuf};

use dwerg_ui::{
    caret_popup::RADIUS,
    gpui::{App, AppContext, Context, Entity, ScrollHandle, Task},
};
use wayland_client::WEnum;

use crate::{
    emoji::keys,
    look::Look,
    model::Desktop,
    surface::{
        InputMethod, KeyState, Modifiers, Placement, Role, State, Surface, SurfaceEvent, SurfaceOptions, TypingEvent,
        clipboard::{Control, Transfer},
        open_for_app, open_surface, wayland_flush,
    },
};
use history::{Entry, History};

const DELETE: u32 = 0xffff;

pub struct Clipboard {
    desktop: Entity<Desktop>,
    surface: Option<Surface>,
    method: Option<InputMethod>,
    control: Option<Control>,
    opened: Option<Option<u32>>,
    history: History,
    preview_page: Option<(usize, usize)>,
    scroll: ScrollHandle,
    preview_scroll: ScrollHandle,
    showing: Option<(usize, Option<(usize, usize)>)>,
    file: Option<PathBuf>,
    saving: Option<Task<()>>,
    order: usize,
    reading: usize,
    sending: usize,
    cleared: usize,
    confirming: bool,
    notice: Option<&'static str>,
}

impl Clipboard {
    pub fn open(desktop: Entity<Desktop>, cx: &mut App) -> anyhow::Result<Entity<Self>> {
        let file =
            dwerg_settings::kept_file(|name| std::env::var_os(name)).map(|path| path.with_file_name("clipboard-pins"));
        let picker = cx.new(|cx| {
            cx.observe(&desktop, |picker: &mut Self, desktop, cx| {
                if picker.opened.is_some_and(|window| window != desktop.read(cx).focus) {
                    picker.close();
                }
            })
            .detach();
            Self {
                desktop,
                surface: None,
                method: None,
                control: None,
                opened: None,
                history: History::default(),
                scroll: ScrollHandle::new(),
                preview_scroll: ScrollHandle::new(),
                showing: None,
                file: None,
                saving: None,
                preview_page: None,
                order: history::RECENT,
                reading: 0,
                sending: 0,
                cleared: 0,
                confirming: false,
                notice: None,
            }
        });
        let heard = picker.downgrade();
        let control = Control::listen(cx, move |event, cx| {
            heard.update(cx, |picker, cx| picker.transfer(event, cx)).ok();
        })?;
        let options = SurfaceOptions {
            role: Role::Popup,
            name: "clipboard".into(),
            display: None,
            size: view::size_of(&Look::of(cx).desktop),
        };
        let (view, heard) = (picker.clone(), picker.downgrade());
        let surface = open_surface(
            cx,
            options,
            move |event, cx| {
                heard.update(cx, |picker, cx| picker.hear(event, cx)).ok();
            },
            move |_, _| view,
        )?;
        surface.role().set_radius(RADIUS.into());
        surface.role().set_placement(Placement::Caret);
        let heard = picker.downgrade();
        let method = surface.input_method(cx, move |event, cx| {
            if let TypingEvent::Key { keysym, text, modifiers, state: WEnum::Value(state), .. } = event
                && state != KeyState::Released
            {
                heard
                    .update(cx, |picker, cx| {
                        picker.key(
                            keys::plain(keysym),
                            &text,
                            Modifiers::from_bits_truncate(modifiers.into()),
                            state,
                            cx,
                        );
                        cx.notify();
                    })
                    .ok();
            }
        });
        picker.update(cx, |picker, cx| {
            picker.surface = Some(surface);
            picker.method = method;
            picker.control = Some(control);
            if let Some(path) = file {
                let read = path.clone();
                let pins = cx.background_spawn(async move { history::load(&read) });
                cx.spawn(async move |picker, cx| {
                    let loaded = pins.await;
                    picker
                        .update(cx, |picker, cx| {
                            match loaded {
                                Ok(entries) => {
                                    for entry in entries {
                                        picker.add(entry, cx);
                                    }
                                }
                                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                                Err(error) => {
                                    tracing::warn!("cannot read clipboard pins: {error}");
                                    return;
                                }
                            }
                            picker.file = Some(path);
                        })
                        .ok();
                })
                .detach();
            }
        });
        Ok(picker)
    }

    pub fn measure(&self, cx: &mut App) {
        let Some(surface) = self.surface.clone() else { return };
        cx.defer(move |cx| {
            let wanted = view::size_of(&Look::of(cx).desktop);
            surface.window().update(cx, |_, window, _| surface.fit(window, wanted)).ok();
        });
    }

    pub fn open_for_app(&self, token: String, cx: &mut App) {
        if let Some(surface) = &self.surface {
            open_for_app(surface, token, cx);
        }
    }

    fn close(&self) {
        self.surface.iter().for_each(Surface::close);
    }

    fn hear(&mut self, event: SurfaceEvent, cx: &mut Context<Self>) {
        match event {
            SurfaceEvent::Update(serial) => self.surface.iter().for_each(|surface| surface.ready(serial)),
            SurfaceEvent::Opened(_) => self.opened = Some(self.desktop.read(cx).focus),
            SurfaceEvent::Closed(_) => {
                self.opened = None;
            }
            SurfaceEvent::Settled(State::Closed) => {
                self.preview_page = None;
                self.notice = None;
                self.confirming = false;
                self.history.query.clear();
                self.history.entries.sort_by_key(|e| std::cmp::Reverse(e.order));
                self.history.filter(None);
                self.scroll.set_offset(Default::default());
            }
            _ => return,
        }
        cx.notify();
    }

    fn transfer(&mut self, event: Transfer, cx: &mut Context<Self>) {
        match event {
            Transfer::Copy(offer, types) => {
                if self.reading < 4
                    && let Some((mime, name)) = history::choose(&types)
                    && let Ok((reader, writer)) = io::pipe()
                {
                    offer.receive(name, writer.as_fd());
                    self.order += 1;
                    self.reading += 1;
                    let order = self.order;
                    let read =
                        cx.background_spawn(async move { Entry::new(mime, transfer::read(reader).await.ok()?, order) });
                    cx.spawn(async move |picker, cx| {
                        let entry = read.await;
                        picker
                            .update(cx, |picker, cx| {
                                picker.reading -= 1;
                                if let Some(entry) = entry
                                    && order > picker.cleared
                                {
                                    picker.add(entry, cx);
                                }
                            })
                            .ok();
                    })
                    .detach();
                }
                offer.destroy();
                wayland_flush(&offer);
            }
            Transfer::Send(fd, bytes) if self.sending < 16 => {
                self.sending += 1;
                let send = cx.background_spawn(async move { transfer::send(fd, &bytes).await });
                cx.spawn(async move |picker, cx| {
                    if let Err(error) = send.await {
                        tracing::debug!("clipboard reader stopped: {error}");
                    }
                    picker.update(cx, |picker, _| picker.sending -= 1).ok();
                })
                .detach();
            }
            _ => {}
        }
    }

    fn add(&mut self, entry: Entry, cx: &mut Context<Self>) {
        for removed in self.history.add(entry, self.opened.is_some()) {
            if let Some(image) = removed.image {
                cx.drop_image(image, None);
            }
        }
        self.reveal(cx);
    }

    fn reveal(&self, cx: &mut Context<Self>) {
        self.scroll.scroll_to_item(self.history.at);
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.file.clone() else { return };
        let pins: Vec<_> =
            self.history.entries.iter().filter(|e| e.pinned).map(|e| (e.mime, e.bytes.clone())).collect();
        let previous = self.saving.take();
        self.saving = Some(cx.spawn(async move |picker, cx| {
            if let Some(before) = previous {
                before.await;
            }
            let saved = cx.background_spawn(async move { history::save(&file, &pins) }).await;
            if let Err(error) = saved {
                tracing::warn!("cannot save clipboard pins: {error}");
                picker
                    .update(cx, |picker, cx| {
                        picker.notice = Some("Couldn’t save pins");
                        cx.notify();
                    })
                    .ok();
            }
        }));
    }

    fn pin(&mut self, cx: &mut Context<Self>) {
        let Some(i) = self.history.selected() else { return };
        if self.file.is_none() {
            self.notice = Some("Pins unavailable");
            return;
        }
        if !self.history.entries[i].pinned && !self.history.can_pin(i) {
            self.notice = Some("Pins full");
            return;
        }
        let entry = &mut self.history.entries[i];
        entry.pinned = !entry.pinned;
        let order = entry.order;
        for removed in self.history.trim() {
            if let Some(image) = removed.image {
                cx.drop_image(image, None);
            }
        }
        self.history.filter(Some(order));
        self.save(cx);
        self.reveal(cx);
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        let Some(i) = self.history.selected() else { return };
        let at = self.history.at;
        let removed = self.history.entries.remove(i);
        if removed.pinned {
            self.save(cx);
        }
        if let Some(image) = removed.image {
            cx.drop_image(image, None);
        }
        self.history.filter(None);
        self.history.at = at.min(self.history.matches.len().saturating_sub(1));
        self.reveal(cx);
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        self.confirming = false;
        self.cleared = self.order;
        for removed in self.history.entries.extract_if(.., |e| !e.pinned) {
            if let Some(image) = removed.image {
                cx.drop_image(image, None);
            }
        }
        self.history.query.clear();
        self.history.filter(None);
        self.reveal(cx);
    }

    fn choose(&mut self, copy_only: bool) {
        let (Some(i), Some(control), Some(focus)) = (self.history.selected(), &self.control, self.opened) else {
            return;
        };
        let entry = &mut self.history.entries[i];
        let paste = self.method.as_ref().filter(|_| focus.is_some() && !copy_only);
        control.restore(entry.bytes.clone(), entry.types(), paste);
        self.order += 1;
        entry.order = self.order;
        entry.time = dwerg_services::clock::now().format("%H:%M").to_string();
        self.close();
    }

    fn key(&mut self, sym: u32, text: &str, mods: Modifiers, state: KeyState, cx: &mut Context<Self>) {
        let first = state == KeyState::Pressed;
        self.notice = None;
        if self.confirming {
            if matches!(sym, keys::ESCAPE | keys::ENTER) {
                self.confirming = false;
            }
            if sym == keys::ENTER && first {
                self.clear(cx);
            }
            return;
        }
        let ctrl = mods.contains(Modifiers::Ctrl);
        let last = self.history.matches.len().saturating_sub(1);
        match sym {
            keys::UP => self.history.at = self.history.at.saturating_sub(1),
            keys::DOWN => self.history.at = (self.history.at + 1).min(last),
            keys::PAGE_UP => self.history.at = self.history.at.saturating_sub(8),
            keys::PAGE_DOWN => self.history.at = (self.history.at + 8).min(last),
            0xff50 => self.history.at = 0,
            0xff57 => self.history.at = last,
            keys::ESCAPE if first && self.history.query.is_empty() => return self.close(),
            keys::ENTER if first => return self.choose(mods.contains(Modifiers::Shift)),
            DELETE if first => return self.remove(cx),
            _ if first && ctrl && matches!(sym, 0x70 | 0x50) => return self.pin(cx),
            _ if first && ctrl && matches!(sym, 0x63 | 0x43) => return self.choose(true),
            _ => {
                match sym {
                    keys::ESCAPE if first => self.history.query.clear(),
                    keys::BACKSPACE if ctrl => self.history.query.clear(),
                    keys::BACKSPACE => {
                        self.history.query.pop();
                    }
                    _ if !text.is_empty() && self.history.query.len() < 1024 => self.history.query.push_str(text),
                    _ => return,
                }
                self.history.filter(None);
            }
        }
        self.reveal(cx);
    }
}
