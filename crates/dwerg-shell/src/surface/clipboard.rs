//! Data control on the shell's connection, so a selection change precedes the request to paste it.

use std::{
    cell::Cell,
    rc::Rc,
    sync::{Arc, Mutex},
};

use anyhow::Context as _;
use dwerg_ui::gpui::{AppContext as _, Entity};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1::{self as device, ExtDataControlDeviceV1 as Device},
    ext_data_control_manager_v1::ExtDataControlManagerV1 as Manager,
    ext_data_control_offer_v1::{self as offer, ExtDataControlOfferV1 as Offer},
    ext_data_control_source_v1::{self as source, ExtDataControlSourceV1 as Source},
};

use super::{
    App, Connection, Dispatch, Event, Heard, InputMethod, Link, OwnedFd, Proxy, QueueHandle, Shared, WlSeat,
    wayland_flush,
};
use crate::{
    clipboard::{TEXT, transfer},
    model::{CopyFailed, Desktop},
};

/// How many programs can read what the shell copied at the same time.
const READERS: usize = 64;

type Listener = Rc<dyn Fn(Offer, Vec<String>, &mut App)>;

pub(super) enum Transfer {
    Copy(Offer, Vec<String>),
    Send(OwnedFd, Arc<[u8]>),
}

pub(super) struct Control {
    manager: Manager,
    device: Device,
    queue: QueueHandle<Heard>,
    listener: Option<Listener>,
    readers: Rc<Cell<usize>>,
}

impl Control {
    fn own(&self, bytes: Arc<[u8]>, types: &[&str]) {
        let source = self.manager.create_data_source(&self.queue, bytes);
        for name in types {
            source.offer((*name).into());
        }
        self.device.set_selection(Some(&source));
    }
}

impl Shared {
    /// Each device hears of every copy, so the shell has one.
    fn control(&mut self) -> anyhow::Result<&mut Control> {
        if self.clipboard.is_none() {
            let wayland = self.wayland.as_ref().context("no shell connection")?;
            let queue = wayland.queue.clone();
            let manager: Manager = wayland.globals.bind(&queue, 1..=1, ())?;
            let seat: WlSeat = wayland.globals.bind(&queue, 1..=1, ())?;
            let device = manager.get_data_device(&seat, &queue, ());
            wayland_flush(&device);
            self.clipboard = Some(Control { manager, device, queue, listener: None, readers: Rc::default() });
        }
        self.clipboard.as_mut().context("no clipboard")
    }
}

/// Has every copy from now on go to a listener, which destroys the offer.
pub(crate) fn listen(cx: &App, listener: impl Fn(Offer, Vec<String>, &mut App) + 'static) -> anyhow::Result<()> {
    let mut shared = cx.global::<Link>().0.borrow_mut();
    let version = shared.wayland.as_ref().context("no shell connection")?.shell.version();
    anyhow::ensure!(version >= 10, "clipboard history needs shell protocol 10");
    shared.control()?.listener = Some(Rc::new(listener));
    Ok(())
}

/// Puts something on the clipboard, whatever has the keyboard. The compositor drops a copy without a word when it comes
/// over `wl_data_device` from a client that has just lost the keyboard, as it does when a surface of the shell closes.
pub(crate) fn copy(cx: &App, bytes: Arc<[u8]>, types: &[&str]) -> anyhow::Result<()> {
    let link = cx.try_global::<Link>().context("no shell connection")?;
    let mut shared = link.0.borrow_mut();
    let control = shared.control()?;
    control.own(bytes, types);
    wayland_flush(&control.device);
    Ok(())
}

/// Copies a text, or has a notification say that it did not.
pub(crate) fn copy_text(desktop: &Entity<Desktop>, text: &str, cx: &mut App) {
    if let Err(error) = copy(cx, text.as_bytes().into(), TEXT) {
        tracing::warn!("cannot copy: {error:#}");
        desktop.update(cx, |_, cx| cx.emit(CopyFailed));
    }
}

/// Copies an entry of the history again, and has the app of an input method paste it.
pub(crate) fn restore(cx: &App, bytes: Arc<[u8]>, types: &[&str], paste: Option<&InputMethod>) -> anyhow::Result<()> {
    let mut shared = cx.global::<Link>().0.borrow_mut();
    let control = shared.control()?;
    // The history already knows this copy. Do not fetch it again from ourselves.
    control.own(bytes, &[types, &[RESTORED]].concat());
    if let Some(method) = paste {
        method.object.paste();
    }
    wayland_flush(&control.device);
    Ok(())
}

pub(super) fn deliver(link: &Link, event: Transfer, cx: &mut App) {
    let shared = link.0.borrow();
    let Some(control) = &shared.clipboard else { return };
    match event {
        Transfer::Copy(offer, types) => {
            let listener = control.listener.clone();
            drop(shared);
            if let Some(listener) = listener {
                listener(offer, types, cx);
            } else {
                offer.destroy();
                wayland_flush(&offer);
            }
        }
        Transfer::Send(fd, bytes) => {
            let readers = control.readers.clone();
            drop(shared);
            if readers.get() >= READERS {
                tracing::warn!("{READERS} programs read the clipboard already, one more gets nothing");
                return;
            }
            readers.set(readers.get() + 1);
            let send = cx.background_spawn(async move { transfer::send(fd, &bytes).await });
            cx.spawn(async move |_| {
                if let Err(error) = send.await {
                    tracing::debug!("clipboard reader stopped: {error}");
                }
                readers.set(readers.get() - 1);
            })
            .detach();
        }
    }
}

pub(crate) const RESTORED: &str = "application/x-dwerg-history";
type Types = Mutex<Vec<String>>;

wayland_client::delegate_noop!(Heard: ignore Manager);

impl Dispatch<Device, ()> for Heard {
    wayland_client::event_created_child!(Heard, Device, [
        device::EVT_DATA_OFFER_OPCODE => (Offer, Types::default()),
    ]);

    fn event(heard: &mut Self, _: &Device, event: device::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            device::Event::Selection { id: Some(offer) } => {
                let types =
                    offer.data::<Types>().and_then(|types| types.lock().ok().map(|mut t| std::mem::take(&mut *t)));
                heard.0.push(Event::Clipboard(Transfer::Copy(offer, types.unwrap_or_default())));
            }
            device::Event::PrimarySelection { id: Some(offer) } => offer.destroy(),
            _ => {}
        }
    }
}

impl Dispatch<Offer, Types> for Heard {
    fn event(_: &mut Self, _: &Offer, event: offer::Event, types: &Types, _: &Connection, _: &QueueHandle<Self>) {
        if let offer::Event::Offer { mime_type } = event
            && let Ok(mut types) = types.lock()
        {
            types.push(mime_type);
        }
    }
}

impl Dispatch<Source, Arc<[u8]>> for Heard {
    fn event(
        heard: &mut Self,
        source: &Source,
        event: source::Event,
        bytes: &Arc<[u8]>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            source::Event::Send { fd, mime_type } if mime_type != RESTORED => {
                heard.0.push(Event::Clipboard(Transfer::Send(fd, bytes.clone())));
            }
            source::Event::Cancelled => source.destroy(),
            _ => {}
        }
    }
}
