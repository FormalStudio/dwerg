//! NetworkManager keeps the password. Fetch it only when the user opens the hotspot details.

use dwerg_services::hotspot::{self, Hotspot, HotspotError, Protection, Running};
use dwerg_setup_ui::user_form::password_entry;
use nd::prelude::*;
use qrcodegen::{QrCode, QrCodeEcc};
use zbus::Connection;
use zeroize::Zeroizing;

use crate::prefs;

fn payload(hotspot: &Hotspot) -> Zeroizing<String> {
    let kind = match hotspot.protection {
        Protection::Wpa2 => "WPA",
        Protection::Wpa3 => "SAE",
    };
    let mut text = Zeroizing::new(format!("WIFI:T:{kind}"));
    for (field, value) in [(";S:", &hotspot.name), (";P:", &*hotspot.password)] {
        text.push_str(field);
        for c in value.chars() {
            if "\\;,:\"".contains(c) {
                text.push('\\');
            }
            text.push(c);
        }
    }
    text.push_str(";;");
    text
}

/// Keep the password out of the image cache. A scanner needs four clear modules on every side.
pub(super) fn qr(hotspot: &Hotspot) -> Option<AnyElement> {
    let code = QrCode::encode_text(&payload(hotspot), QrCodeEcc::Medium).ok()?;
    let size = code.size();
    let unit = (192 / (size + 8)).max(1);
    let at = |n: i32| px((n * unit) as f32);
    let mut square = div().relative().flex_none().size(at(size + 8)).bg(rgb(0xffffff));
    for y in 0..size {
        let mut x = 0;
        while x < size {
            if !code.get_module(x, y) {
                x += 1;
                continue;
            }
            let start = x;
            while x < size && code.get_module(x, y) {
                x += 1;
            }
            square =
                square.child(div().absolute().left(at(start + 4)).top(at(y + 4)).h(at(1)).w(at(x - start)).bg(rgb(0)));
        }
    }
    Some(h_flex().w_full().justify_center().child(square).into_any_element())
}

pub(super) fn why(error: HotspotError) -> &'static str {
    match error {
        HotspotError::NoWifi => "No Wi-Fi adapter is available.",
        HotspotError::Off => "Turn on Wi-Fi to share your connection.",
        HotspotError::NoAccessPoint => "This Wi-Fi adapter can’t create a hotspot.",
        HotspotError::Name => "Enter a network name of up to 32 bytes.",
        HotspotError::Password => "Use 8 to 63 letters, numbers, spaces or symbols.",
        HotspotError::Refused => "You don’t have permission to share this connection.",
        HotspotError::Timeout => "The hotspot took too long to start.",
        _ => "Couldn’t share this connection. Try again.",
    }
}

pub(super) async fn change(bus: &Connection, start: Option<Hotspot>) -> Result<(), HotspotError> {
    match start {
        Some(what) => hotspot::start(bus, &what, hotspot::PATIENCE).await,
        None => hotspot::stop(bus).await,
    }
}

pub(super) struct Fields {
    name: Entity<TextFieldState>,
    password: Entity<TextFieldState>,
    protection: Protection,
    reveal: bool,
}

fn suggestion() -> Zeroizing<String> {
    use rustix::rand::{GetRandomFlags, getrandom};
    const LETTERS: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let mut bytes = Zeroizing::new([0u8; 16]);
    if getrandom(&mut bytes[..], GetRandomFlags::empty()) != Ok(bytes.len()) {
        return Zeroizing::default();
    }
    Zeroizing::new(bytes.iter().map(|b| char::from(LETTERS[usize::from(b & 31)])).collect())
}

impl Fields {
    pub fn new(last: Option<Hotspot>, cx: &mut Context<Sharing>) -> Self {
        let last = last.unwrap_or_else(|| Hotspot {
            name: "Dwerg".into(),
            password: suggestion(),
            protection: Protection::Wpa2,
        });
        let mut field = |value: &str| {
            let field = cx.new(|_| TextFieldState::default().with_text(value.to_owned()));
            cx.observe(&field, |_, _, cx| cx.notify()).detach();
            field
        };
        Self { name: field(&last.name), password: field(&last.password), protection: last.protection, reveal: false }
    }

    fn value(&self, cx: &App) -> Hotspot {
        Hotspot {
            name: self.name.read(cx).text().to_string(),
            password: Zeroizing::new(self.password.read(cx).text().to_string()),
            protection: self.protection,
        }
    }
}

#[derive(Default)]
pub(super) struct Sharing {
    pub running: Option<Running>,
    pub blocked: Option<&'static str>,
    pub fields: Option<Fields>,
    pub focus_form: bool,
    pub pending: bool,
    pub error: Option<&'static str>,
    pub bus: Option<Connection>,
    pub only_wifi: bool,
    pub wifi_active: bool,
    pub checked: bool,
}

impl Sharing {
    pub fn running(&mut self, now: Option<Running>, cx: &App) {
        if self.running.as_ref().map(|r| &r.name) != now.as_ref().map(|r| &r.name) {
            if let Some(fields) = &mut self.fields
                && now.as_ref().is_some_and(|r| r.name.as_str() == &**fields.name.read(cx).text())
            {
                fields.reveal = false;
            } else {
                self.fields = None;
            }
            self.error = None;
        }
        self.running = now;
    }

    fn details(&mut self, start: bool, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.error = None;
        if self.fields.take().is_some() {
            cx.notify();
            return;
        }
        let Some(bus) = self.bus.clone() else { return };
        self.pending = true;
        let weak = cx.weak_entity();
        cx.set_global(dwerg_setup_ui::user_form::PasswordEntered);
        nd::system::spawn(async move { hotspot::last(&bus).await }, move |result, cx| {
            let _ = weak.update(cx, |this, cx| {
                this.pending = false;
                match result {
                    Ok(last)
                        if this.running.as_ref().is_none_or(|r| last.as_ref().is_some_and(|h| h.name == r.name)) =>
                    {
                        this.fields = Some(Fields::new(last, cx));
                        this.focus_form = !start && this.running.is_none();
                        if start {
                            this.turn(true, cx);
                        }
                    }
                    _ => this.error = Some("Couldn’t read the hotspot settings. Try again."),
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn reason(&self) -> Option<&'static str> {
        if self.running.is_some() {
            return None;
        }
        self.blocked.or(self.only_wifi.then_some("Connect to Ethernet first. Wi-Fi is your only connection."))
    }

    fn turn(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.pending || !self.checked || self.reason().is_some() || on == self.running.is_some() {
            return;
        }
        let Some(bus) = self.bus.clone() else { return };
        let start = if on {
            let Some(fields) = &self.fields else { return self.details(true, cx) };
            let value = fields.value(cx);
            if let Err(error) = value.check() {
                self.error = Some(why(error));
                cx.notify();
                return;
            }
            Some(value)
        } else {
            None
        };
        let weak = cx.weak_entity();
        self.pending = true;
        self.error = None;
        nd::system::spawn(async move { change(&bus, start).await }, move |result, cx| {
            let _ = weak.update(cx, |this, cx| {
                this.pending = false;
                this.error = result.err().map(why);
                cx.notify();
            });
        });
        cx.notify();
    }

    fn confirm(weak: WeakEntity<Self>, on: bool, wifi_active: bool, window: &mut Window, cx: &mut App) {
        let turn = move |yes: bool, cx: &mut App| {
            if yes {
                let _ = weak.update(cx, |this, cx| this.turn(on, cx));
            }
        };
        if !on {
            window.confirm(
                cx,
                "Turn off the hotspot?",
                Some("Devices using this hotspot will disconnect.".into()),
                "Turn Off",
                turn,
            );
        } else if wifi_active {
            window.confirm(
                cx,
                "Turn on the hotspot?",
                Some("This can disconnect the current Wi-Fi network.".into()),
                "Turn On",
                turn,
            );
        } else {
            turn(true, cx);
        }
    }

    pub fn row(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if std::mem::take(&mut self.focus_form) {
            prefs::focus_form(&["hotspot-name"], cx);
        }
        let active = self.running.is_some();
        let reason = self.reason();
        let disabled = self.pending || !self.checked || reason.is_some();
        let status = self.running.as_ref().map(|r| match r.clients {
            Some(1) => format!("{} · 1 device connected", r.name),
            Some(count) => format!("{} · {count} devices connected", r.name),
            None => r.name.clone(),
        });
        let weak = cx.weak_entity();
        let wifi_active = self.wifi_active;
        let state =
            switch("hotspot").label("Wi-Fi Hotspot").checked(active).tab_stop(!disabled).disabled(disabled).on_toggle(
                move |event: &Toggled, w, cx| Self::confirm(weak.clone(), event.checked, wifi_active, w, cx),
            );
        let settings = icon_button("hotspot-details", Icon::symbolic("emblem-system-symbolic", Icon::Settings))
            .tooltip(if self.fields.is_some() { "Hide Details" } else { "Hotspot Details" })
            .tab_stop(!disabled)
            .disabled(disabled)
            .on_click(cx.listener(|this, _, _, cx| this.details(false, cx)));
        let actions = h_flex().items_center().gap(px(12.)).child(settings).child(state);
        let help = reason.or(self.error).or(self.pending.then_some("Updating…")).map(str::to_owned).or(status);
        let row = prefs::row("hotspot-row".into(), "Wi-Fi Hotspot").help(help).dimmed(disabled);
        let Some(fields) = self.fields.as_ref().filter(|_| reason.is_none()) else {
            return row.control(actions).build(cx);
        };
        let mut form = v_flex().w_full().gap(px(12.)).py(px(10.));
        if !active {
            let name = text_field("hotspot-name")
                .label("Network Name")
                .w_full()
                .bind(&fields.name)
                .tab_stop(!disabled)
                .disabled(disabled);
            form = form.child(form_field("Network Name").w_full().control(name));
        }
        let value = fields.value(cx);
        if active {
            if value.check().is_ok() {
                let show = fields.reveal;
                let title = if show { "Hide Password" } else { "Show Password" };
                let reveal =
                    button("hotspot-reveal", title).focusable().on_click(cx.listener(|this, _, _, cx| this.reveal(cx)));
                let secret = if show { value.password.to_string() } else { "••••••••".to_owned() };
                let line = h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap(px(12.))
                    .items_center()
                    .child(text(secret).flex_1())
                    .child(reveal);
                form = form.child(line).children(qr(&value));
            } else {
                form = form.child(text("The hotspot password is unavailable."));
            }
        } else {
            let password = password_entry(
                "hotspot-password",
                "Password",
                &fields.password,
                fields.reveal,
                disabled,
                None,
                cx.listener(|this, _, _, cx| this.reveal(cx)),
            );
            let cannot_start = disabled || value.check().is_err();
            let weak = cx.weak_entity();
            let start = button("hotspot-start", "Turn On")
                .variant(ButtonVariant::Accent)
                .tab_stop(!cannot_start)
                .disabled(cannot_start)
                .on_click(move |_: &ClickEvent, w, cx| Self::confirm(weak.clone(), true, wifi_active, w, cx));
            form = form.child(password).child(h_flex().w_full().justify_end().child(start));
        }
        v_flex().w_full().child(row.control(actions).build(cx)).child(form.px(px(16.))).into_any_element()
    }

    pub(super) fn reveal(&mut self, cx: &mut Context<Self>) {
        if let Some(fields) = &mut self.fields {
            fields.reveal = !fields.reveal;
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_new_hotspot_has_a_fresh_usable_suggestion() {
        let first = suggestion();
        assert_ne!(first, suggestion());
        assert!(Hotspot { name: "Dwerg".into(), password: first, protection: Protection::Wpa2 }.check().is_ok());
    }

    #[test]
    fn hotspot_join_code_escapes_each_field() {
        let hotspot =
            Hotspot { name: "Cafe;2".into(), password: "a,b:c\\d\"e".to_owned().into(), protection: Protection::Wpa2 };
        assert_eq!(&**payload(&hotspot), r#"WIFI:T:WPA;S:Cafe\;2;P:a\,b\:c\\d\"e;;"#);
    }
}
