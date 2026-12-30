//! The two NetworkManager subscriptions live only while the network list is visible.

use async_channel::{Receiver, Sender};
use dwerg_services::{
    hotspot::{self, Running},
    network::{self, SignIn},
    proxy::{self, ProxyMode, ProxyStore},
};
use futures_lite::future::or;
use nd::prelude::*;
use zbus::Connection;

use super::sharing::{Sharing, why};
use crate::Machine;

enum Event {
    Ready(Connection, Option<&'static str>),
    Failed,
    Running(Option<Running>),
    Portal(Option<SignIn>),
}

pub struct Visit {
    _stop: Sender<()>,
    pub(super) sharing: Entity<Sharing>,
    pub sign_in: Option<SignIn>,
    pub failed: bool,
    pub mode: Option<ProxyMode>,
    devices: Vec<(String, bool)>,
}

impl Visit {
    pub fn private(&self, cx: &App) -> bool {
        let state = self.sharing.read(cx);
        state.fields.is_some() || state.pending
    }
    pub fn new(cx: &mut App) -> Entity<Self> {
        let (stop, until) = async_channel::bounded(1);
        let (send, events) = async_channel::unbounded();
        let visit = cx.new(|cx| {
            let sharing = cx.new(|_| Sharing::default());
            cx.observe(&sharing, |_, _, cx| cx.notify()).detach();
            Self { _stop: stop, sharing, sign_in: None, failed: false, mode: None, devices: Vec::new() }
        });
        let weak = visit.downgrade();
        nd::system::spawn(async { proxy::read(&ProxyStore::default()).await }, move |result, cx| {
            let _ = weak.update(cx, |this, cx| {
                this.mode = result.ok().map(|p| p.mode);
                cx.notify();
            });
        });
        nd::system::spawn(
            async move {
                let listen = async {
                    let Ok(bus) = Connection::system().await else {
                        let _ = send.try_send(Event::Failed);
                        return;
                    };
                    let reason = hotspot::check(&bus).await.err().map(why);
                    let _ = send.try_send(Event::Ready(bus.clone(), reason));
                    let portal = network::follow_sign_in(&bus, |value| {
                        let _ = send.try_send(Event::Portal(value));
                    });
                    let sharing = hotspot::follow(&bus, hotspot::clients, |value| {
                        let _ = send.try_send(Event::Running(value));
                    });
                    let _ = futures_lite::future::zip(portal, sharing).await;
                };
                or(listen, async {
                    let _ = until.recv().await;
                })
                .await;
            },
            |_, _| {},
        );
        receive(visit.downgrade(), events);
        visit
    }

    pub fn sync(&mut self, model: &Entity<crate::Model>, cx: &mut Context<Self>) {
        let machine = model.read(cx).machine();
        let devices = adapters(machine);
        let Some(now) = &machine.known().network else { return };
        let wifi = now.networks.iter().any(|n| n.connected())
            || now.devices.iter().any(|d| d.kind == dwerg_setup::wifi::DeviceKind::Wifi && d.connected());
        let only = wifi && !machine.wired().any(|d| d.connected());
        self.sharing.update(cx, |state, _| {
            state.wifi_active = wifi;
            if only && !state.only_wifi && state.running.is_none() && !state.pending {
                state.fields = None;
            }
            state.only_wifi = only;
        });
        if devices == self.devices {
            return;
        }
        self.devices.clone_from(&devices);
        let Some(bus) = self.sharing.read(cx).bus.clone() else { return };
        self.sharing.update(cx, |state, _| {
            state.checked = false;
            state.fields = None;
        });
        let weak = cx.weak_entity();
        nd::system::spawn(async move { hotspot::check(&bus).await }, move |result, cx| {
            let _ = weak.update(cx, |this, cx| {
                if this.devices == devices {
                    this.sharing.update(cx, |state, cx| {
                        state.blocked = result.err().map(why);
                        state.checked = true;
                        cx.notify();
                    });
                }
            });
        });
    }

    pub fn open(&mut self, network: &str, cx: &mut Context<Self>) {
        let Some(portal) = self.sign_in.clone().filter(|p| p.network == network) else { return };
        let weak = cx.weak_entity();
        self.failed = false;
        nd::system::spawn(
            async move {
                let result = match Connection::session().await {
                    Ok(bus) => network::open_sign_in(&bus, &portal, "").await.is_ok(),
                    Err(_) => false,
                };
                (portal, result)
            },
            move |(portal, opened), cx| {
                let _ = weak.update(cx, |this, cx| {
                    if this.sign_in.as_ref() == Some(&portal) {
                        this.failed = !opened;
                        cx.notify();
                    }
                });
            },
        );
    }
}

fn adapters(machine: &Machine) -> Vec<(String, bool)> {
    let Some(network) = &machine.known().network else { return Vec::new() };
    network
        .devices
        .iter()
        .filter(|d| d.kind == dwerg_setup::wifi::DeviceKind::Wifi && d.managed())
        .map(|d| (d.path.to_string(), network.wifi_enabled))
        .collect()
}

fn receive(weak: WeakEntity<Visit>, events: Receiver<Event>) {
    nd::system::spawn(async move { (events.recv().await, events) }, move |(event, events), cx| {
        let _ = weak.update(cx, |this, cx| {
            match event {
                Ok(Event::Ready(bus, reason)) => this.sharing.update(cx, |state, _| {
                    state.bus = Some(bus);
                    state.blocked = reason;
                    state.checked = true;
                }),
                Ok(Event::Running(now)) => this.sharing.update(cx, |state, cx| state.running(now, cx)),
                Ok(Event::Portal(portal)) => {
                    this.sign_in = portal;
                    this.failed = false;
                }
                Ok(Event::Failed) => {
                    this.sharing.update(cx, |state, _| state.blocked = Some("NetworkManager is unavailable."))
                }
                Err(_) => return,
            }
            receive(cx.weak_entity(), events);
            cx.notify();
        });
    });
}
