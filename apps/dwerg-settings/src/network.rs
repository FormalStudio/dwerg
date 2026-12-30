//! The page of the networks: airplane mode, the wireless networks in reach, the wired ones and the private ones.

mod details;
mod sharing;
mod watch;

use std::rc::Rc;

pub use details::{Details, Edit};
pub use dwerg_setup_ui::wifi_join::PASSWORD;
use dwerg_setup_ui::{user_form::password_entry, wifi_join};
pub use watch::Visit;

use dwerg_services::machine::{
    Ask,
    network::{ConnectionState, Failure, Security, WifiNetwork, can_be_password},
};
use dwerg_services::network::connection::Target;
use nd::{components::spinner, prelude::*};

use crate::{
    Model,
    machine::{Machine, is_on},
    prefs,
};

/// What is done with a wireless network, by its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wish {
    /// Join it, or be asked for its password first. It has to be secured as the user has seen it.
    Join(String, Security),
    /// Join it with the password that is typed.
    Send(String),
    /// Leave it.
    Leave(String),
    /// Type no password.
    Stop,
    Reveal,
    Open(Edit),
    SignIn(String),
}

/// Does that.
pub type Does = Rc<dyn Fn(Wish, &mut Window, &mut App)>;

/// The network whose password the user is asked for, by its name and what it is secured with, and that password.
pub struct Joining {
    pub to: Option<(String, Security)>,
    pub password: Entity<TextFieldState>,
    pub visible: bool,
    pub submitted: bool,
    pub visit: Option<Entity<Visit>>,
    pub details: Option<Entity<Details>>,
}

impl Joining {
    /// Whether the password is that of this network: the user wants to join it, or the one there was is not right. Another
    /// network can take its name while it is typed.
    pub fn asks(&self, network: &WifiNetwork, machine: &Machine) -> bool {
        match &self.to {
            Some((name, security)) => (name, *security) == (&network.ssid, network.security),
            None => machine
                .wants_password()
                .is_some_and(|other| other.ssid == network.ssid && other.security == network.security),
        }
    }
}

/// The groups of the page.
pub fn groups(joining: &Joining, does: &Does, model: &Entity<Model>, cx: &mut App) -> Vec<prefs::Group> {
    let hotspot = joining.visit.as_ref().map(|visit| {
        let sharing = visit.read(cx).sharing.clone();
        sharing.update(cx, |state, cx| state.row(cx))
    });
    let machine = model.read(cx).machine();
    let known = machine.known();
    if !machine.has_networks() {
        let row = prefs::row("no-network-row".into(), "No Network Devices").build(cx);
        return vec![prefs::group(None).rows([row])];
    }
    let mut switches = Vec::new();
    if known.radios.any() {
        let is_held = known.radios.are_held_off();
        let mut help = is_held.then_some("A switch on this computer turns it on.");
        if machine.refused(|ask| matches!(ask, Ask::Airplane(_))).is_some() {
            help = Some("Airplane Mode couldn’t be changed. Try again.");
        }
        let help = help.map(str::to_owned);
        let row = prefs::row("airplane-row".into(), "Airplane Mode").help(help);
        switches.push(toggled(row, "airplane", "Airplane Mode", known.radios.are_off(), is_held, model, Ask::Airplane));
    }
    let has_wifi = known.network.as_ref().filter(|_| machine.has_wifi());
    if let Some(network) = has_wifi {
        let is_refused = machine.refused(|ask| matches!(ask, Ask::Wifi(_))).is_some();
        let help = is_refused.then(|| "Wi-Fi couldn’t be changed. Try again.".to_owned());
        let row = prefs::row("wifi-row".into(), "Wi-Fi").help(help);
        switches.push(toggled(row, "wifi", "Wi-Fi", network.wifi_enabled, false, model, Ask::Wifi));
    }
    let mut groups = vec![prefs::group(None).rows(switches.into_iter().map(|row| row.build(cx)))];
    if let Some(network) = has_wifi.filter(|network| network.wifi_enabled) {
        let all = wifi_join::networks(&network.networks);
        if all.is_empty() {
            let row = prefs::row("no-networks-row".into(), "No Networks in Reach").build(cx);
            groups.push(prefs::group(Some("Networks".into())).rows([row]));
        }
        let (mine, others): (Vec<_>, Vec<_>) = all.into_iter().partition(|one| one.known || is_on(one.state));
        for (title, networks) in [("Known Networks", mine), ("Other Networks", others)] {
            let rows: Vec<_> = networks.into_iter().map(|one| wireless(one, joining, does, model, cx)).collect();
            groups.push(prefs::group(Some(title.into())).rows(rows));
        }
    }
    if has_wifi.is_some_and(|n| n.wifi_enabled) {
        let open = does.clone();
        let hidden = button(wifi_join::HIDDEN, "Join a Hidden Network…")
            .bezel(Bezel::Borderless)
            .focusable()
            .on_click(move |_: &ClickEvent, w, cx| open(Wish::Open(Edit::Hidden), w, cx));
        groups.push(prefs::group(None).above(h_flex().w_full().justify_center().child(hidden).into_any_element()));
    }
    if let Some(network) = has_wifi {
        let mut saved: Vec<_> = network
            .networks
            .iter()
            .filter(|one| (one.known || one.connected()) && (!one.visible || !network.wifi_enabled))
            .collect();
        saved.sort_by_key(|one| one.ssid.to_lowercase());
        let rows = saved.into_iter().map(|one| {
            let row = prefs::row(format!("network-{}-row", one.ssid), one.ssid.clone());
            let actions =
                h_flex().items_center().gap(px(8.)).children(details(one, does)).child(forget(one, model, cx));
            open_row(row, Target::Wifi(Box::new(one.clone())), does)
                .help(not_forgotten(one, machine))
                .control(actions)
                .build(cx)
        });
        groups.push(prefs::group(Some("Not in Reach".into())).rows(rows.collect::<Vec<_>>()));
    }
    groups.push(prefs::group(Some("Wired".into())).rows(wired(machine, model, does, cx)));
    let tunnels = known.tunnels.iter().map(|tunnel| {
        let (id, path) = (format!("vpn-{}", tunnel.path), tunnel.path.clone());
        let is_refused = machine.refused(|ask| matches!(ask, Ask::Tunnel(of, _) if of.path == path)).is_some();
        let help = is_refused.then(|| not_changed(tunnel.state).to_owned());
        let wanted = machine.wanted(|ask| match ask {
            Ask::Tunnel(of, on) if of.path == tunnel.path => Some(*on),
            _ => None,
        });
        let row = prefs::row(format!("{id}-row"), tunnel.name.clone()).help(help);
        let row = row.note(on_its_way(tunnel.state).or(wanted.map(changing)));
        let is_on = wanted.unwrap_or(is_on(tunnel.state));
        let (name, tunnel) = (tunnel.name.clone(), tunnel.clone());
        toggled(row, &id, &name, is_on, false, model, move |on| Ask::Tunnel(tunnel.clone(), on)).build(cx)
    });
    groups.push(prefs::group(Some("VPN".into())).rows(tunnels.collect::<Vec<_>>()));
    let mode = joining.visit.as_ref().and_then(|v| v.read(cx).mode).map(details::label);
    let press = does.clone();
    let open = does.clone();
    let arrow = icon_button("network-proxy", Icon::symbolic("go-next-symbolic", Icon::ChevronRight))
        .tooltip("Network Proxy")
        .focusable()
        .on_click(move |_: &ClickEvent, w, cx| open(Wish::Open(Edit::Proxy), w, cx));
    let proxy = prefs::row("network-proxy-row".into(), "Network Proxy")
        .note(mode)
        .control(arrow)
        .on_press(move |w, cx| press(Wish::Open(Edit::Proxy), w, cx))
        .build(cx);
    let hotspot = hotspot.filter(|_| has_wifi.is_some());
    groups.push(prefs::group(None).rows(hotspot.into_iter().chain([proxy])));
    groups
}

fn open_row(row: prefs::Row, target: Target, does: &Does) -> prefs::Row {
    let open = does.clone();
    row.on_press(move |w, cx| open(Wish::Open(Edit::Connection(target.clone())), w, cx))
}

fn detail_button(name: &str, target: Target, does: &Does) -> AnyElement {
    let open = does.clone();
    icon_button(format!("network-details-{name}"), Icon::symbolic("emblem-system-symbolic", Icon::Settings))
        .tooltip(format!("Details for {name}"))
        .focusable()
        .on_click(move |_: &ClickEvent, w, cx| open(Wish::Open(Edit::Connection(target.clone())), w, cx))
        .into_any_element()
}

fn details(network: &WifiNetwork, does: &Does) -> Option<AnyElement> {
    (network.known || network.connected())
        .then(|| detail_button(&network.ssid, Target::Wifi(Box::new(network.clone())), does))
}

fn changing_wifi(model: &Model) -> bool {
    model.machine().known().network.as_ref().is_some_and(|snapshot| {
        snapshot.networks.iter().any(|n| is_on(n.state))
            || snapshot.devices.iter().any(|d| d.kind == dwerg_setup::wifi::DeviceKind::Wifi && d.connected())
    })
}

pub(crate) fn ask_before_disconnect(ask: Ask, model: &Entity<Model>, window: &mut Window, cx: &mut App) {
    let warning = match &ask {
        Ask::Wifi(false) => Some(("Turn off Wi-Fi?", "This disconnects Wi-Fi.", "Turn Off")),
        Ask::Airplane(true) => {
            Some(("Turn on Airplane Mode?", "This disconnects Wi-Fi and Bluetooth devices.", "Turn On"))
        }
        Ask::Bluetooth(false) => Some(("Turn off Bluetooth?", "This disconnects all Bluetooth devices.", "Turn Off")),
        Ask::Device(_, false) => {
            Some(("Disconnect this device?", "You won’t be able to use it until it reconnects.", "Disconnect"))
        }
        Ask::Leave(_) | Ask::Wired(_, false) => {
            Some(("Disconnect from this network?", "Remote sessions using this connection will end.", "Disconnect"))
        }
        Ask::Join(_, _) if changing_wifi(model.read(cx)) => {
            Some(("Switch Wi-Fi networks?", "This disconnects the current Wi-Fi network.", "Switch"))
        }
        Ask::Tunnel(_, false) => {
            Some(("Disconnect the VPN?", "You’ll lose access to resources that require this VPN.", "Disconnect"))
        }
        _ => None,
    };
    if let Some((title, body, label)) = warning {
        let model = model.clone();
        window.confirm(cx, title, Some(body.into()), label, move |yes, cx| {
            if yes {
                model.update(cx, |model, cx| model.ask(ask, cx));
            }
        });
    } else {
        model.update(cx, |model, cx| model.ask(ask, cx));
    }
}

/// A row with a switch that asks something of the machine.
pub fn toggled(
    row: prefs::Row,
    id: &str,
    name: &str,
    is_on: bool,
    disabled: bool,
    model: &Entity<Model>,
    ask: impl Fn(bool) -> Ask + 'static,
) -> prefs::Row {
    let model = model.clone();
    let turn =
        Rc::new(move |on: bool, window: &mut Window, cx: &mut App| ask_before_disconnect(ask(on), &model, window, cx));
    let press = turn.clone();
    let control = switch(id.to_owned())
        .label(name.to_owned())
        .checked(is_on)
        .tab_stop(!disabled)
        .disabled(disabled)
        .on_toggle(move |to: &Toggled, w, cx| turn(to.checked, w, cx));
    let row = row.control(control);
    if disabled { row } else { row.on_press(move |w, cx| press(!is_on, w, cx)) }
}

fn on_its_way(state: ConnectionState) -> Option<&'static str> {
    match state {
        ConnectionState::Connecting => Some("Connecting…"),
        ConnectionState::Disconnecting => Some("Disconnecting…"),
        _ => None,
    }
}

fn changing(on: bool) -> &'static str {
    if on { "Connecting…" } else { "Disconnecting…" }
}

/// What is said of a connection that is still as it was.
fn not_changed(state: ConnectionState) -> &'static str {
    match state {
        ConnectionState::Connected => "It couldn’t be disconnected. Try again.",
        _ => "It couldn’t be connected. Try again.",
    }
}

/// The button that forgets a network, once the user has said that they mean it.
fn forget(network: &WifiNetwork, model: &Entity<Model>, cx: &App) -> AnyElement {
    let (name, model, network) = (network.ssid.clone(), model.clone(), network.clone());
    let is_asked = model.read(cx).machine().is_asked(|ask| matches!(ask, Ask::Forget(of) if of.ssid == name));
    icon_button(format!("forget-{name}"), Icon::Trash)
        .tooltip(format!("Forget {name}"))
        .tab_stop(!is_asked)
        .disabled(is_asked)
        .on_click(move |_: &ClickEvent, window, cx| {
            let (model, network) = (model.clone(), network.clone());
            let body = if is_on(network.state) {
                "This disconnects Wi-Fi and removes the saved network and password."
            } else {
                "This removes the saved network and password."
            };
            window.confirm(cx, format!("Forget “{name}”?"), Some(body.into()), "Forget", move |yes, cx| {
                if yes {
                    model.update(cx, |model, cx| model.ask(Ask::Forget(network), cx));
                }
            });
        })
        .into_any_element()
}

fn not_forgotten(network: &WifiNetwork, machine: &Machine) -> Option<String> {
    let is_refused = machine.refused(|ask| matches!(ask, Ask::Forget(of) if of.ssid == network.ssid)).is_some();
    is_refused.then(|| "It couldn’t be forgotten. Try again.".to_owned())
}

fn wireless(network: &WifiNetwork, joining: &Joining, does: &Does, model: &Entity<Model>, cx: &App) -> AnyElement {
    let machine = model.read(cx).machine();
    let name = network.ssid.clone();
    let id = format!("network-{name}");
    let is_changing = machine.is_changing(network);
    let is_joined = network.state == ConnectionState::Connected;
    let asks = !network.security.is_enterprise() && !is_changing && !is_joined && joining.asks(network, machine);
    let mut help = Vec::new();
    let portal = joining
        .visit
        .as_ref()
        .map(|v| v.read(cx))
        .filter(|v| is_joined && v.sign_in.as_ref().is_some_and(|p| p.network == name));
    if let Some(visit) = portal {
        help.push(
            if visit.failed { "Couldn’t open the sign-in page." } else { "Sign in to use the internet." }.to_owned(),
        );
    } else if is_joined {
        help.push("Connected".to_owned());
    } else if !network.security.is_secured() {
        help.push("Not Secure".to_owned());
    }
    help.extend(machine.not_joined(&name).map(|why| {
        let why = match why {
            Failure::Password => "Enter the password to connect.",
            Failure::WrongPassword => "That password didn’t work. Try again.",
            Failure::Enterprise => "Check your identity and certificate in Network Details.",
            Failure::Other if is_joined => not_changed(network.state),
            // A network has no code, and nobody ends its joining.
            Failure::Other | Failure::WrongCode | Failure::Ended => "The network didn’t respond. Try again.",
        };
        why.to_owned()
    }));
    help.extend(not_forgotten(network, machine));
    let row = prefs::row(format!("{id}-row"), name.clone())
        .icon(wifi_join::signal(network))
        .beside(wifi_join::marks(network, cx))
        .help(help);
    let row =
        if network.known || is_joined { open_row(row, Target::Wifi(Box::new(network.clone())), does) } else { row };
    if is_changing {
        let on_its_way = on_its_way(network.state).unwrap_or(changing(!is_joined));
        if cx.reduce_motion() || model.read(cx).now("motion.reduced").and_then(toml::Value::as_bool) == Some(true) {
            return row.note(Some(on_its_way)).control(h_flex().children(details(network, does))).build(cx);
        }
        let wheel = spinner().id(format!("{id}-busy")).circular().label(on_its_way);
        return row
            .note(Some(on_its_way))
            .control(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().size(px(16.)).child(wheel))
                    .children(details(network, does)),
            )
            .build(cx);
    }
    if asks {
        return row.icon_on_first_line().below(password(network, &id, joining, does, cx)).build(cx);
    }
    let retry = machine.not_joined(&name).is_some();
    let (label, wish) = if is_joined {
        ("Disconnect", Wish::Leave(name.clone()))
    } else if network.security.is_enterprise() && (!network.known || retry) {
        (if retry { "Try Again" } else { "Connect" }, Wish::Open(Edit::Enterprise(Box::new(network.clone()))))
    } else {
        (if retry { "Try Again" } else { "Connect" }, Wish::Join(name.clone(), network.security))
    };
    let join = does.clone();
    let act = button(id, label)
        .tooltip(format!("{label}: {name}"))
        .focusable()
        .on_click(move |_: &ClickEvent, w, cx| join(wish.clone(), w, cx));
    let sign_in = portal.map(|_| {
        let (open, ssid) = (does.clone(), name.clone());
        button(format!("portal-{name}"), "Sign In")
            .variant(ButtonVariant::Accent)
            .focusable()
            .on_click(move |_: &ClickEvent, w, cx| open(Wish::SignIn(ssid.clone()), w, cx))
    });
    let forget = network.known.then(|| forget(network, model, cx));
    let actions = h_flex()
        .flex_wrap()
        .gap(px(8.))
        .items_center()
        .children(sign_in)
        .child(act)
        .children(details(network, does))
        .children(forget);
    if portal.is_some() { row.below(actions.into_any_element()).build(cx) } else { row.control(actions).build(cx) }
}

fn password(network: &WifiNetwork, id: &str, joining: &Joining, does: &Does, cx: &App) -> AnyElement {
    let valid = can_be_password(network.security, joining.password.read(cx).text());
    let name = network.ssid.clone();
    let reveal = does.clone();
    let entry =
        password_entry(PASSWORD, "Password", &joining.password, joining.visible, false, None, move |_, w, cx| {
            reveal(Wish::Reveal, w, cx)
        });
    let send = does.clone();
    let act: wifi_join::Act =
        Rc::new(move |yes, w, cx| send(if yes { Wish::Send(name.clone()) } else { Wish::Stop }, w, cx));
    let label = if joining.to.is_none() { "Try Again" } else { "Connect" };
    v_flex()
        .w_full()
        .gap(px(12.))
        .py(px(8.))
        .child(entry)
        .child(wifi_join::actions(id, label, valid, None, act, cx))
        .into_any_element()
}

fn wired(machine: &Machine, model: &Entity<Model>, does: &Does, cx: &App) -> Vec<AnyElement> {
    let count = machine.wired().count();
    let row = |device: &dwerg_services::machine::network::Device| {
        // Without a cable there is nothing to join.
        let is_plugged = device.state != ConnectionState::Unknown;
        let name = if count > 1 { format!("Ethernet ({})", device.interface) } else { "Ethernet".to_owned() };
        let port = device.interface.clone();
        let is_refused = machine.refused(|ask| matches!(ask, Ask::Wired(of, _) if *of == port)).is_some();
        let wanted = machine.wanted(|ask| match ask {
            Ask::Wired(of, on) if *of == port => Some(*on),
            _ => None,
        });
        let help = match device.state {
            ConnectionState::Unknown => "No cable is plugged in.",
            state if is_refused => not_changed(state),
            state if wanted.is_some_and(|on| on != is_on(state)) => changing(!is_on(state)),
            ConnectionState::Connected => "Connected",
            ConnectionState::Disconnected => "Not Connected",
            state => on_its_way(state).unwrap_or_default(),
        };
        let id = format!("wired-{port}");
        let row = prefs::row(format!("{id}-row"), name.clone()).help([help.to_owned()]);
        let target = Target::Wired(device.clone());
        let details = detail_button(&port, target.clone(), does);
        let model = model.clone();
        let control = switch(id)
            .label(name)
            .checked(wanted.unwrap_or(is_on(device.state)))
            .tab_stop(is_plugged)
            .disabled(!is_plugged)
            .on_toggle(move |to: &Toggled, window, cx| {
                ask_before_disconnect(Ask::Wired(port.clone(), to.checked), &model, window, cx)
            });
        open_row(row, target, does)
            .control(h_flex().items_center().gap(px(12.)).child(control).child(details))
            .build(cx)
    };
    machine.wired().map(row).collect()
}
