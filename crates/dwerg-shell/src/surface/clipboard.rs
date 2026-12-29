//! Data control on the shell's connection, so a selection change precedes the request to paste it.

use std::{
    rc::Rc,
    sync::{Arc, Mutex},
};

use anyhow::Context as _;
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1::{self as device, ExtDataControlDeviceV1 as Device},
    ext_data_control_manager_v1::ExtDataControlManagerV1 as Manager,
    ext_data_control_offer_v1::{self as offer, ExtDataControlOfferV1 as Offer},
    ext_data_control_source_v1::{self as source, ExtDataControlSourceV1 as Source},
};

use super::{
    App, Connection, Dispatch, Event, Heard, InputMethod, Link, OwnedFd, Proxy, QueueHandle, WlSeat, wayland_flush,
};

pub(crate) enum Transfer {
    Copy(Offer, Vec<String>),
    Send(OwnedFd, Arc<[u8]>),
}

pub(crate) struct Control {
    manager: Manager,
    device: Device,
    queue: QueueHandle<Heard>,
}

impl Control {
    pub fn listen(cx: &App, listener: impl Fn(Transfer, &mut App) + 'static) -> anyhow::Result<Self> {
        let mut shared = cx.global::<Link>().0.borrow_mut();
        let wayland = shared.wayland.as_ref().context("no shell connection")?;
        anyhow::ensure!(wayland.shell.version() >= 10, "clipboard history needs shell protocol 10");
        let queue = wayland.queue.clone();
        let manager: Manager = wayland.globals.bind(&queue, 1..=1, ())?;
        let seat: WlSeat = wayland.globals.bind(&queue, 1..=1, ())?;
        let device = manager.get_data_device(&seat, &queue, ());
        shared.clipboard = Some(Rc::new(listener));
        wayland_flush(&device);
        Ok(Self { manager, device, queue })
    }

    pub fn restore(&self, bytes: Arc<[u8]>, types: &[&str], paste: Option<&InputMethod>) {
        let source = self.manager.create_data_source(&self.queue, bytes);
        for name in types {
            source.offer((*name).into());
        }
        // The history already knows this copy. Do not fetch it again from ourselves.
        source.offer(RESTORED.into());
        self.device.set_selection(Some(&source));
        if let Some(method) = paste {
            method.object.paste();
        }
        wayland_flush(&self.device);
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
