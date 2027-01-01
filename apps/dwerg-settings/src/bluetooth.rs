//! The page of Bluetooth: its switch, the devices that are paired, and those near that are not.

mod details;
use crate::network::ask_before_disconnect;
pub(crate) use details::{Panel, auto_connect};

use std::{
    rc::Rc,
    time::{Duration, Instant},
};

use dwerg_services::machine::{
    Ask,
    bluetooth::{Device, DeviceState, Pairing, Wants},
    network::Failure,
};
use nd::{components::spinner, prelude::*};

use crate::{Model, machine::Machine, network::toggled, prefs};

/// What the user says while a device is paired.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wish {
    Open(String),
    /// It is the right number, or the device may.
    Yes,
    /// The code is the one that is typed.
    Send,
    /// End it.
    No,
}

/// Does that.
pub type Does = Rc<dyn Fn(Wish, &mut Window, &mut App)>;

/// The field for a device's code.
pub const CODE: &str = "bluetooth-code";

/// Whether the user is to type a code here.
pub fn asks_code(wants: &Wants) -> bool {
    matches!(wants, Wants::Pin | Wants::Number)
}

/// How long a request that takes the place of another one gets no yes, which can be meant for that one.
const NEW: Duration = Duration::from_millis(500);

/// What the user is asked while a device is paired.
#[derive(Default)]
pub struct Pairs {
    wants: Option<Wants>,
    /// Whether this pairing has asked for anything.
    has_asked: bool,
    /// When a request came after another one.
    since: Option<Instant>,
}

impl Pairs {
    /// Hears what the pairing wants now, if there is one. Whether that is something else than before.
    pub fn hear(&mut self, wants: Option<Wants>, now: Instant) -> bool {
        if self.wants == wants {
            return false;
        }
        if matches!(wants, None | Some(Wants::Nothing)) {
            self.has_asked &= wants.is_some();
        } else {
            self.since = self.has_asked.then_some(now);
            self.has_asked = true;
        }
        self.wants = wants;
        true
    }

    /// Whether an answer is for what is wanted now: it is what was drawn, and has not just taken the place of another one.
    pub fn is_for(&self, wants: Option<&Wants>, now: Instant) -> bool {
        self.wants.as_ref() == wants && self.since.is_none_or(|since| now.duration_since(since) >= NEW)
    }
}

/// The groups of the page. `code` is what is typed for the device that is being paired.
pub fn groups(code: &Entity<TextFieldState>, does: &Does, model: &Entity<Model>, cx: &App) -> Vec<prefs::Group> {
    let machine = model.read(cx).machine();
    let bluetooth = &machine.known().bluetooth;
    if !bluetooth.exists {
        let row = prefs::row("no-bluetooth-row".into(), "No Bluetooth Adapter").build(cx);
        return vec![prefs::group(None).rows([row])];
    }
    let is_refused = machine.refused(|ask| matches!(ask, Ask::Bluetooth(_))).is_some();
    let help = is_refused.then(|| "Bluetooth couldn’t be changed. Try again.".to_owned());
    let row = prefs::row("bluetooth-row".into(), "Bluetooth").help(help);
    let row = toggled(row, "bluetooth", "Bluetooth", bluetooth.is_on, false, model, Ask::Bluetooth).build(cx);
    let first = prefs::group(None).rows([row]);
    if !bluetooth.is_on {
        return vec![first];
    }
    let mut rows: Vec<_> = bluetooth.devices.iter().map(|one| device(one, machine, model, does, cx)).collect();
    if rows.is_empty() {
        rows.push(prefs::row("no-devices-row".into(), "No Paired Devices").build(cx));
    }
    let pairing = bluetooth.pairing.as_ref();
    // The one that is being paired can be in neither list for a moment.
    let alone = pairing.map(|pairing| &pairing.device);
    let alone =
        alone.filter(|one| !bluetooth.near.iter().chain(&bluetooth.devices).any(|other| other.path == one.path));
    let near = alone.into_iter().chain(&bluetooth.near);
    let mut others: Vec<_> = near.map(|one| near_by(one, pairing, code, does, model, cx)).collect();
    if others.is_empty() && bluetooth.looks {
        let wheel = spinner().id("looks-busy").circular().label("Looking for devices");
        let row = prefs::row("looks-row".into(), "Looking for Devices…");
        others.push(row.control(div().size(px(16.)).child(wheel)).build(cx));
    }
    if others.is_empty() && machine.refused(|ask| matches!(ask, Ask::Discover(true))).is_some() {
        let row = prefs::row("looks-row".into(), "Devices couldn’t be looked for.");
        let model = model.clone();
        let again = button("looks-again", "Try Again").focusable().on_click(move |_: &ClickEvent, _, cx| {
            model.update(cx, |model, cx| model.ask(Ask::Discover(true), cx));
        });
        others.push(row.control(again).build(cx));
    }
    vec![
        first,
        prefs::group(Some("My Devices".into())).rows(rows),
        prefs::group(Some("Nearby Devices".into())).rows(others),
    ]
}

/// A device that is not paired.
fn near_by(
    device: &Device,
    pairing: Option<&Pairing>,
    code: &Entity<TextFieldState>,
    does: &Does,
    model: &Entity<Model>,
    cx: &App,
) -> AnyElement {
    let machine = model.read(cx).machine();
    let id = format!("pair-{}", device.path);
    let is_it = |ask: &Ask| matches!(ask, Ask::Pair(of) if of.path == device.path);
    let row = prefs::row(format!("{id}-row"), device.label().to_owned())
        .icon(Icon::symbolic(symbol(&device.icon), Icon::Circle));
    let wants = pairing.filter(|pairing| pairing.device.path == device.path).map(|pairing| &pairing.wants);
    if wants.is_none() && !machine.is_asked(is_it) {
        let help = machine.refused(is_it).and_then(|why| match why {
            Failure::Ended => None,
            Failure::WrongCode => Some("The code wasn’t right. Try again.".to_owned()),
            _ => Some("It couldn’t be paired. Check that it is on and in reach.".to_owned()),
        });
        let (model, to) = (model.clone(), device.clone());
        // There is one pairing at a time.
        let busy = pairing.is_some() || machine.is_asked(|ask| matches!(ask, Ask::Pair(_)));
        let act =
            button(id, "Pair").tooltip(format!("Pair: {}", device.label())).tab_stop(!busy).disabled(busy).on_click(
                move |_: &ClickEvent, _, cx| model.update(cx, |model, cx| model.ask(Ask::Pair(to.clone()), cx)),
            );
        return row.help(help).control(act).build(cx);
    }
    let says = |wish: Wish, name: &'static str| {
        let does = does.clone();
        let button = button(format!("{id}-{wish:?}").to_lowercase(), name);
        button.focusable().on_click(move |_: &ClickEvent, window, cx| does(wish.clone(), window, cx))
    };
    let cancel = says(Wish::No, "Cancel");
    let (said, control) = match wants.unwrap_or(&Wants::Nothing) {
        Wants::Nothing => {
            let wheel = spinner().id(format!("{id}-busy")).circular().label("Pairing…");
            let control = h_flex().gap(px(12.)).items_center().child(div().size(px(16.)).child(wheel)).child(cancel);
            return row.note(Some("Pairing…")).control(control).build(cx);
        }
        Wants::Confirm(number) => {
            let yes = says(Wish::Yes, "Yes").variant(ButtonVariant::Accent);
            (format!("Does the device show {number}?"), h_flex().child(says(Wish::No, "No")).child(yes))
        }
        Wants::Allow => {
            let yes = says(Wish::Yes, "Allow").variant(ButtonVariant::Accent);
            ("The device wants to pair with this computer.".to_owned(), h_flex().child(cancel).child(yes))
        }
        Wants::Type { code, typed } => {
            let typed = if *typed > 0 { format!(" {typed} of {} typed.", code.chars().count()) } else { String::new() };
            (format!("Type {code} on the device, then press Enter.{typed}"), h_flex().child(cancel))
        }
        wants @ (Wants::Pin | Wants::Number) => {
            let is_right = wants.takes(code.read(cx).text());
            let (said, name) = match wants {
                Wants::Pin => ("Enter the PIN of the device. It is often 0000 or in its manual.", "PIN"),
                _ => ("Enter the number that the device shows.", "Number"),
            };
            let submit = does.clone();
            let field = text_field(CODE).bind(code).placeholder(name).label(name);
            let field = field.on_submit(move |_: &TextSubmitted, window, cx| {
                if is_right {
                    submit(Wish::Send, window, cx);
                }
            });
            let send = says(Wish::Send, "Pair").variant(ButtonVariant::Accent).tab_stop(is_right).disabled(!is_right);
            // The native editor keeps undo history by node, even when its text is empty.
            let field = div().id(format!("pair-code-{:?}", code.entity_id())).flex_1().min_w(px(140.)).child(field);
            (said.to_owned(), h_flex().child(field).child(cancel).child(send))
        }
    };
    let control = control.w_full().flex_wrap().gap(px(8.)).items_center().mt(px(4.));
    row.help([said]).below(control.into_any_element()).build(cx)
}

fn confirm(device: &Device, model: &Entity<Model>, window: &mut Window, cx: &mut App) {
    let (model, device) = (model.clone(), device.clone());
    window.confirm(
        cx,
        format!("Forget “{}”?", device.label()),
        Some(
            if device.connected {
                "This disconnects the device. You’ll need to pair it again to use it."
            } else {
                "You’ll need to pair this device again to use it."
            }
            .into(),
        ),
        "Forget",
        move |yes, cx| {
            if yes {
                model.update(cx, |model, cx| model.ask(Ask::Remove(device), cx));
            }
        },
    );
}

fn device(device: &Device, machine: &Machine, model: &Entity<Model>, does: &Does, cx: &App) -> AnyElement {
    let id = format!("device-{}", device.path);
    let is_it = |ask: &Ask| matches!(ask, Ask::Device(of, _) if of.path == device.path);
    let battery = device.battery.filter(|_| device.connected);
    let battery = battery.map(|battery| format!("Battery {}%", battery.as_percent().round()));
    let mut help = Vec::new();
    if device.connected {
        help.push(["Connected".to_owned()].into_iter().chain(battery).collect::<Vec<_>>().join(", "));
    }
    let is_removed = |ask: &Ask| matches!(ask, Ask::Remove(of) if of.path == device.path);
    if machine.refused(is_removed).is_some() {
        help.push("It couldn’t be removed. Try again.".to_owned());
    }
    if machine.refused(is_it).is_some() {
        let what = if device.connected { "It couldn’t be disconnected." } else { "It couldn’t be connected." };
        help.push(format!("{what} Check that it is on and in reach."));
    }
    let row = prefs::row(format!("{id}-row"), device.label().to_owned())
        .icon(Icon::symbolic(symbol(&device.icon), Icon::Circle))
        .help(help);
    let (open, path) = (does.clone(), device.path.clone());
    let row = row.on_press(move |w, cx| open(Wish::Open(path.clone()), w, cx));
    let (open, path) = (does.clone(), device.path.clone());
    let details =
        icon_button(format!("device-details-{path}"), Icon::symbolic("emblem-system-symbolic", Icon::Settings))
            .tooltip(format!("Details for {}", device.label()))
            .focusable()
            .on_click(move |_: &ClickEvent, w, cx| open(Wish::Open(path.clone()), w, cx));
    let on_its_way = match device.state {
        DeviceState::Disconnecting => Some("Disconnecting…"),
        DeviceState::Connecting => Some("Connecting…"),
        _ if machine.is_asked(is_it) => Some(if device.connected { "Disconnecting…" } else { "Connecting…" }),
        _ => None,
    };
    if let Some(said) = on_its_way {
        let wheel = spinner().id(format!("{id}-busy")).circular().label(said);
        return row
            .note(Some(said))
            .control(h_flex().gap(px(8.)).items_center().child(div().size(px(16.)).child(wheel)).child(details))
            .build(cx);
    }
    let (of, gone) = (model.clone(), device.clone());
    let disabled = machine.is_asked(is_removed);
    let remove = icon_button(format!("remove-{}", device.path), Icon::Trash)
        .tooltip(format!("Remove {}", device.label()))
        .tab_stop(!disabled)
        .disabled(disabled)
        .on_click(move |_: &ClickEvent, window, cx| {
            confirm(&gone, &of, window, cx);
        });
    let act = connection_button(id, device, model, disabled);
    row.control(h_flex().gap(px(8.)).items_center().child(act).child(details).child(remove)).build(cx)
}

fn connection_button(id: String, device: &Device, model: &Entity<Model>, disabled: bool) -> AnyElement {
    let (model, to, on) = (model.clone(), device.clone(), !device.connected);
    let label = if on { "Connect" } else { "Disconnect" };
    button(id, label)
        .tooltip(format!("{label}: {}", device.label()))
        .focusable()
        .disabled(disabled)
        .on_click(move |_: &ClickEvent, window, cx| {
            ask_before_disconnect(Ask::Device(to.clone(), on), &model, window, cx);
        })
        .into_any_element()
}

/// The icon theme's name for what BlueZ says a device is. A name of its own is nothing that every theme has.
fn symbol(name: &str) -> &'static str {
    match name {
        "audio-headphones" => "audio-headphones-symbolic",
        "audio-headset" => "audio-headset-symbolic",
        "audio-card" => "audio-speakers-symbolic",
        "camera-photo" => "camera-photo-symbolic",
        "camera-video" => "camera-video-symbolic",
        "computer" => "computer-symbolic",
        "input-gaming" => "input-gaming-symbolic",
        "input-keyboard" => "input-keyboard-symbolic",
        "input-mouse" => "input-mouse-symbolic",
        "input-tablet" => "input-tablet-symbolic",
        "phone" => "phone-symbolic",
        "printer" => "printer-symbolic",
        _ => "bluetooth-active-symbolic",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_yes_is_not_for_the_request_that_has_just_come() {
        let (mut pairs, now) = (Pairs::default(), Instant::now());
        let confirm = |number: &str| Some(Wants::Confirm(number.into()));
        assert!(pairs.hear(Some(Wants::Nothing), now) && pairs.hear(confirm("1"), now));
        assert!(pairs.is_for(confirm("1").as_ref(), now), "there was none before it");
        assert!(!pairs.is_for(confirm("2").as_ref(), now), "it is not drawn yet");
        assert!(pairs.hear(confirm("2"), now) && !pairs.hear(confirm("2"), now));
        assert!(!pairs.is_for(confirm("2").as_ref(), now) && pairs.is_for(confirm("2").as_ref(), now + NEW));
        // Also where nothing was asked in between.
        pairs.hear(Some(Wants::Nothing), now + NEW);
        pairs.hear(Some(Wants::Allow), now + NEW);
        assert!(!pairs.is_for(Some(&Wants::Allow), now + NEW));
        pairs.hear(None, now + NEW);
        pairs.hear(Some(Wants::Allow), now + NEW);
        assert!(pairs.is_for(Some(&Wants::Allow), now + NEW), "it is another pairing");
    }
}
