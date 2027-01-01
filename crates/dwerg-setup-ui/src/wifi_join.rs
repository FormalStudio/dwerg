//! Wireless network selection and credentials for setup and Settings. The host owns the connection and the visit.

use std::{cmp::Reverse, path::PathBuf, rc::Rc};

use dwerg_setup::wifi::{JoinError, Security, Step, WifiNetwork, can_be_password, outdated};
use nd::{components::spinner, prelude::*};

use crate::user_form::password_row;

pub const PASSWORD: &str = "network-password";
pub const HIDDEN: &str = "network-hidden-join";
pub const IDENTITY: &str = "network-identity";

pub fn networks(all: &[WifiNetwork]) -> Vec<&WifiNetwork> {
    let mut heard: Vec<_> = all.iter().filter(|n| n.visible && !n.ssid.is_empty()).collect();
    heard.sort_by_key(|n| (!n.connected(), Reverse(n.signal), n.ssid.to_lowercase()));
    heard
}

pub fn signal(network: &WifiNetwork) -> Icon {
    let strength = network.signal.to_percent().as_percent();
    let level = [20., 40., 50., 80.].into_iter().filter(|n| strength >= *n).count();
    let names = [
        "network-wireless-signal-none-symbolic",
        "network-wireless-signal-weak-symbolic",
        "network-wireless-signal-ok-symbolic",
        "network-wireless-signal-good-symbolic",
        "network-wireless-signal-excellent-symbolic",
    ];
    Icon::symbolic(names[level], Icon::Globe)
}

pub fn marks(network: &WifiNetwork, cx: &App) -> Option<AnyElement> {
    let band = network.frequency.and_then(|mhz| mhz.band());
    let lock = network.security.is_secured().then(|| icon(Icon::symbolic("changes-prevent-symbolic", Icon::Lock), 14.));
    (lock.is_some() || band.is_some()).then(|| {
        h_flex()
            .ml(px(8.))
            .items_center()
            .gap(px(6.))
            .text_color(cx.theme().text.secondary)
            .children(lock)
            .children(outdated(network.security).map(|label| text(label).text_size(px(13.))))
            .children(band.map(|label| text(label).text_size(px(13.))))
            .into_any_element()
    })
}

/// A choice of None opens the form for a hidden network.
pub fn list(
    all: &[WifiNetwork],
    choose: impl Fn(Option<&WifiNetwork>, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let choose = Rc::new(choose);
    let mut list = v_flex().w_full().rounded(px(12.)).bg(cx.theme().surface.raised);
    for one in networks(all) {
        let (select, network) = (choose.clone(), one.clone());
        let label = if one.connected() { "Connected" } else { "Connect" };
        let disabled = one.connected() || one.state.is_changing();
        let act = button(format!("network-{}", one.ssid), label)
            .tab_stop(!disabled)
            .disabled(disabled)
            .tooltip(format!("{label}: {}", one.ssid))
            .on_click(move |_: &ClickEvent, window, cx| select(Some(&network), window, cx));
        let row = h_flex()
            .w_full()
            .min_h(px(54.))
            .px(px(16.))
            .items_center()
            .gap(px(12.))
            .child(icon(signal(one), 16.))
            .child(
                h_flex()
                    .items_center()
                    .flex_1()
                    .min_w_0()
                    .child(text(one.ssid.clone()).truncate())
                    .children(marks(one, cx)),
            )
            .child(act);
        list = list.child(row).child(div().mx(px(16.)).h(px(1.)).bg(cx.theme().separator.opacity(0.5)));
    }
    let hidden = button(HIDDEN, "Join a Hidden Network…")
        .bezel(Bezel::Borderless)
        .focusable()
        .on_click(move |_: &ClickEvent, window, cx| choose(None, window, cx));
    list.child(
        h_flex()
            .min_h(px(54.))
            .px(px(16.))
            .items_center()
            .child(icon(Icon::Plus, 16.).text_color(cx.theme().text.secondary))
            .child(hidden.ml(px(-5.))),
    )
    .into_any_element()
}

pub fn progress(step: Step, reduced: bool, cancel: impl Fn(&mut Window, &mut App) + 'static) -> AnyElement {
    let label = match step {
        Step::Preparing => "Connecting…",
        Step::Authenticating => "Checking credentials…",
        Step::Addressing => "Getting a network address…",
        Step::Checking => "Checking the connection…",
    };
    let wheel = (!reduced).then(|| div().size(px(16.)).child(spinner().id("wifi-progress").circular().label(label)));
    let cancel = Rc::new(cancel);
    let escape = cancel.clone();
    let stop = button("wifi-cancel", "Cancel").focusable().on_click(move |_, w, cx| cancel(w, cx));
    h_flex()
        .w_full()
        .items_center()
        .gap(px(12.))
        .on_action(move |_: &nd::actions::Cancel, w, cx| escape(w, cx))
        .children(wheel)
        .child(text(label).flex_1())
        .child(stop)
        .into_any_element()
}

pub fn failure(error: JoinError) -> &'static str {
    match error {
        JoinError::NeedsPassword => "Enter the password to connect.",
        JoinError::WrongPassword => "That password didn’t work. Enter it again.",
        JoinError::NeedsIdentity => "Enter your identity and credentials.",
        JoinError::OutOfReach => "The network is out of range.",
        JoinError::NoDevice => "No Wi-Fi adapter is available.",
        JoinError::NoAddress => "The network didn’t give this computer an address.",
        JoinError::Timeout => "The network took too long to respond.",
        JoinError::Changed => "The saved settings for this network were changed. Try again.",
        JoinError::Refused => "You don’t have permission to join this network.",
        JoinError::Other => "Couldn’t connect to the network.",
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Method {
    #[default]
    Peap,
    Ttls,
    Tls,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Trust {
    #[default]
    System,
    File,
    Unchecked,
}

/// Paths are kept as paths. A file name shown on a button can be lossy.
#[derive(Clone, Default)]
pub struct Profile {
    pub method: Method,
    pub inner: usize,
    pub trust: Trust,
    pub ca: PathBuf,
    pub certificate: PathBuf,
    pub key: PathBuf,
    pub identity: String,
    pub server: String,
}

pub type Act = Rc<dyn Fn(bool, &mut Window, &mut App)>;

pub struct Form {
    dialog: Option<Rc<crate::chooser::Dialog>>,
    chooser_error: Option<&'static str>,
    pub password: Entity<TextFieldState>,
    name: Entity<TextFieldState>,
    identity: Entity<TextFieldState>,
    server: Entity<TextFieldState>,
    security: Security,
    hidden: bool,
    editing: bool,
    visible: bool,
    profile: Profile,
}

const SECURITY: [Security; 4] = [Security::Wpa2Psk, Security::Sae, Security::Wpa2Eap, Security::Open];

impl Form {
    /// For a saved profile, a blank password keeps the saved one.
    pub fn new(
        network: Option<&WifiNetwork>,
        saved: Option<Profile>,
        password: Entity<TextFieldState>,
        cx: &mut App,
    ) -> Entity<Self> {
        cx.new(|cx| {
            let editing = saved.is_some();
            let profile = saved.unwrap_or_default();
            let mut field = |value: &str| {
                let field = cx.new(|_| TextFieldState::default().with_text(value.to_owned()));
                cx.observe(&field, |_, _, cx| cx.notify()).detach();
                field
            };
            let name = field(network.map_or("", |n| &n.ssid));
            let identity = field(&profile.identity);
            let server = field(&profile.server);
            cx.observe(&password, |_, _, cx| cx.notify()).detach();
            Self {
                dialog: None,
                chooser_error: None,
                name,
                identity,
                server,
                password,
                hidden: network.is_none(),
                editing,
                visible: false,
                security: network.map_or(SECURITY[0], |n| n.security),
                profile,
            }
        })
    }

    pub fn name<'a>(&'a self, cx: &'a App) -> &'a str {
        self.name.read(cx).text()
    }

    pub fn security(&self) -> Security {
        self.security
    }

    pub fn profile(&self, cx: &App) -> Option<Profile> {
        self.security.is_enterprise().then(|| Profile {
            identity: self.identity.read(cx).text().trim().to_owned(),
            server: if self.profile.trust == Trust::Unchecked {
                String::new()
            } else {
                self.server.read(cx).text().trim().to_owned()
            },
            ..self.profile.clone()
        })
    }

    pub fn valid(&self, cx: &App) -> bool {
        if !(1..=32).contains(&self.name(cx).len()) {
            return false;
        }
        let password = self.password.read(cx).text();
        let Some(profile) = self.profile(cx) else {
            return !self.security.is_secured() || can_be_password(self.security, password);
        };
        !profile.identity.is_empty()
            && (profile.trust != Trust::System || !profile.server.is_empty())
            && (profile.trust != Trust::File || profile.ca.is_absolute())
            && if profile.method == Method::Tls {
                profile.certificate.is_absolute() && profile.key.is_absolute()
            } else {
                self.editing || !password.is_empty()
            }
    }

    fn file(
        &mut self,
        id: &'static str,
        title: &'static str,
        path: fn(&mut Profile) -> &mut PathBuf,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = path(&mut self.profile)
            .file_name()
            .map_or_else(|| "Choose File…".into(), |name| name.to_string_lossy().into_owned());
        let pick = button(id, name).focusable().on_click(cx.listener(move |form, _, window, cx| {
            let weak = cx.weak_entity();
            let dialog = OpenDialog::file().title(title).prompt("Choose");
            form.chooser_error = None;
            cx.notify();
            let owner = form.dialog.insert(Rc::default());
            crate::chooser::choose(window, cx, dialog, owner, move |result, cx| {
                let _ = weak.update(cx, |form, cx| {
                    form.dialog = None;
                    form.chooser_error = result.is_err().then_some(id);
                    if let Ok(Some(chosen)) = result {
                        *path(&mut form.profile) = chosen;
                    }
                    cx.notify();
                });
            });
        }));
        let error = (self.chooser_error == Some(id)).then_some(crate::chooser::FAILED);
        form_field(title).w_full().control(pick).error(error).into_any_element()
    }

    pub fn view(&mut self, error: Option<&'static str>, act: Act, cx: &mut Context<Self>) -> AnyElement {
        let valid = self.valid(cx);
        let join = act.clone();
        let submit = move |_: &TextSubmitted, window: &mut Window, cx: &mut App| {
            if valid {
                join(true, window, cx);
            }
        };
        let mut fields = v_flex().w_full().gap(px(12.));
        let input = |id: &'static str, title: &'static str, state: &Entity<TextFieldState>| {
            form_field(title)
                .w_full()
                .control(text_field(id).w_full().label(title).bind(state).on_submit(submit.clone()))
        };
        if self.hidden {
            let security = select("wifi-security", SECURITY.map(Security::label))
                .label("Security")
                .selected(SECURITY.iter().position(|s| *s == self.security).unwrap_or_default())
                .focusable()
                .on_change(cx.listener(|form, event: &SelectChanged, window, cx| {
                    if let Some(&next) = SECURITY.get(event.index)
                        && next != form.security
                    {
                        form.security = next;
                        form.clear_password(window, cx);
                    }
                }));
            fields = fields
                .child(input("wifi-name", "Network Name", &self.name))
                .child(form_field("Security").w_full().control(security));
        }
        let mut password = "Password";
        if self.security.is_enterprise() {
            let method = select("wifi-method", ["PEAP", "TTLS", "TLS"])
                .label("Authentication")
                .selected(self.profile.method as usize)
                .focusable()
                .on_change(cx.listener(|form, event: &SelectChanged, window, cx| {
                    form.profile.method = match event.index {
                        1 => Method::Ttls,
                        2 => Method::Tls,
                        _ => Method::Peap,
                    };
                    form.clear_password(window, cx);
                }));
            fields = fields.child(form_field("Authentication").w_full().control(method));
            if self.profile.method == Method::Ttls {
                let inner = select("wifi-inner", ["PAP", "CHAP", "MSCHAP", "MSCHAPv2"])
                    .label("Inner Authentication")
                    .selected(self.profile.inner)
                    .focusable()
                    .on_change(cx.listener(|form, event: &SelectChanged, _, cx| {
                        form.profile.inner = event.index;
                        cx.notify();
                    }));
                fields = fields.child(form_field("Inner Authentication").w_full().control(inner));
            }
            fields = fields.child(input(IDENTITY, "Identity", &self.identity));
            if self.profile.method == Method::Tls {
                fields = fields
                    .child(self.file("wifi-certificate", "User Certificate", |p| &mut p.certificate, cx))
                    .child(self.file("wifi-key", "Private Key", |p| &mut p.key, cx));
                password = "Private Key Password (Optional)";
            } else if self.editing {
                password = "New Password (Optional)";
            }
            let ca = select("wifi-trust", ["System Certificates", "From File", "No CA certificate"])
                .label("CA Certificate")
                .selected(self.profile.trust as usize)
                .focusable()
                .on_change(cx.listener(|form, event: &SelectChanged, _, cx| {
                    form.profile.trust = match event.index {
                        1 => Trust::File,
                        2 => Trust::Unchecked,
                        _ => Trust::System,
                    };
                    cx.notify();
                }));
            fields = fields.child(form_field("CA Certificate").w_full().control(ca));
            if self.profile.trust == Trust::File {
                fields = fields.child(self.file("wifi-ca", "CA Certificate File", |p| &mut p.ca, cx));
            }
            if self.profile.trust != Trust::Unchecked {
                let title =
                    if self.profile.trust == Trust::System { "Server Domain" } else { "Server Domain (Optional)" };
                fields = fields.child(input("wifi-server", title, &self.server));
                if self.profile.trust == Trust::System && self.server.read(cx).text().trim().is_empty() {
                    fields = fields.child(
                        text("Enter the server domain to verify the network.")
                            .id("wifi-domain-hint")
                            .text_size(px(13.))
                            .text_color(cx.theme().text.secondary),
                    );
                }
            }
        }
        if self.security.is_secured() {
            let entry = if self.visible { text_field(PASSWORD) } else { secure_field(PASSWORD) };
            let entry = entry.bind(&self.password).label(password).w_full().on_submit(submit);
            fields = fields.child(password_row(
                PASSWORD,
                password,
                entry,
                self.visible,
                false,
                None,
                cx.listener(|form, _, _, cx| {
                    form.visible = !form.visible;
                    cx.notify();
                }),
            ));
        }
        let label = if self.editing { "Save" } else { "Connect" };
        let cancel = act.clone();
        fields
            .on_action(move |_: &nd::actions::Cancel, w, cx| cancel(false, w, cx))
            .child(actions("wifi-join", label, valid, error, act, cx))
            .into_any_element()
    }

    pub fn clear_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.password.update(cx, |field, cx| field.set_text("", window, cx));
        self.visible = false;
        cx.notify();
    }
}

pub fn actions(
    id: &str,
    label: &'static str,
    valid: bool,
    error: Option<&'static str>,
    act: Act,
    cx: &App,
) -> AnyElement {
    let cancel = act.clone();
    let stop =
        button(format!("{id}-stop"), "Cancel").focusable().on_click(move |_: &ClickEvent, w, cx| cancel(false, w, cx));
    let send = button(id.to_owned(), if error.is_some() { "Try Again" } else { label })
        .variant(ButtonVariant::Accent)
        .tab_stop(valid)
        .disabled(!valid)
        .on_click(move |_: &ClickEvent, w, cx| act(true, w, cx));
    v_flex()
        .w_full()
        .gap(px(8.))
        .children(error.map(|why| text(why).text_color(cx.theme().text.secondary)))
        .child(h_flex().w_full().justify_end().items_center().gap(px(8.)).child(stop).child(send))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a missing test control ends the test")]
    use super::*;
    use nd::test::{TestApp, click};

    struct Joining(Rc<std::cell::Cell<bool>>);

    impl Render for Joining {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let cancelled = self.0.clone();
            progress(Step::Preparing, true, move |_, _| cancelled.set(true))
        }
    }

    #[nd::test]
    fn progress_always_offers_cancel(cx: &mut TestApp) {
        let window = cx.open_window_with(WindowOptions::main("joining"), |_, cx| cx.new(|_| Joining(Rc::default())));
        cx.run_until_idle();
        let id = window.id();
        assert_eq!(cx.focus_order(id), [cx.node_with_id(id, "wifi-cancel").unwrap().0]);
        click(cx, id, "wifi-cancel");
        assert!(window.root().read(cx).0.replace(false));
        assert!(cx.focus_id(id, "wifi-cancel"));
        cx.dispatch_keystroke(id, &gpui::Keystroke::parse("escape").unwrap());
        assert!(window.root().read(cx).0.get());
    }

    struct Installer(Entity<Form>, Rc<std::cell::Cell<usize>>);

    impl Render for Installer {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let calls = self.1.clone();
            self.0.update(cx, |form, cx| {
                form.view(
                    None,
                    Rc::new(move |join, _, _| {
                        if join {
                            calls.set(calls.get() + 1);
                        }
                    }),
                    cx,
                )
            })
        }
    }

    #[nd::test]
    fn hidden_network_needs_its_name_and_explicit_trust(cx: &mut TestApp) {
        let password = cx.new(|_| TextFieldState::default());
        let form = Form::new(None, None, password, cx);
        let view = form.clone();
        let window = cx.open_window_with(WindowOptions::main("installer"), move |_, cx| {
            cx.new(|cx| {
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                Installer(view, Rc::default())
            })
        });
        cx.run_until_idle();
        let id = window.id();
        let write = |cx: &mut TestApp, field: &str, text: &str| {
            let node = cx.node_with_id(id, field).unwrap().0;
            cx.emit(node, TextChanged { text: text.to_owned().into() });
            cx.run_until_idle();
        };
        let choose = |cx: &mut TestApp, field: &str, index| {
            let node = cx.node_with_id(id, field).unwrap().0;
            cx.emit(node, SelectChanged { index });
            cx.run_until_idle();
        };
        write(cx, PASSWORD, "first secret");
        assert!(!form.read(cx).valid(cx));
        write(cx, "wifi-name", "Office");
        assert!(form.read(cx).valid(cx));
        let order = cx.focus_order(id);
        let stops = ["wifi-name", "wifi-security", PASSWORD, "network-password-reveal", "wifi-join-stop", "wifi-join"];
        assert_eq!(order, stops.map(|key| cx.node_with_id(id, key).unwrap().0));
        for &expected in &order {
            cx.dispatch_keystroke(id, &gpui::Keystroke::parse("tab").unwrap());
            assert_eq!(cx.focused(id), Some(expected));
        }
        cx.blur(id);
        for &expected in order.iter().rev() {
            cx.dispatch_keystroke(id, &gpui::Keystroke::parse("shift-tab").unwrap());
            assert_eq!(cx.focused(id), Some(expected));
        }
        let password = cx.node_with_id(id, PASSWORD).unwrap().0;
        let text = form.read(cx).password.read(cx).text().clone();
        cx.emit(password, TextSubmitted { text });
        cx.run_until_idle();
        assert_eq!(window.root().read(cx).1.get(), 1);
        click(cx, id, "network-password-reveal");
        cx.run_until_idle();
        assert!(form.read(cx).visible);
        choose(cx, "wifi-security", 2);
        assert!(form.read(cx).password.read(cx).text().is_empty() && !form.read(cx).visible);
        write(cx, IDENTITY, "mira");
        write(cx, PASSWORD, "office secret");
        assert!(!form.read(cx).valid(cx));
        assert!(cx.node_with_id(id, "wifi-domain-hint").is_some());
        write(cx, "wifi-server", "example.org");
        assert!(cx.node_with_id(id, "wifi-domain-hint").is_none());
        assert!(form.read(cx).valid(cx));
        choose(cx, "wifi-trust", 1);
        assert!(!form.read(cx).valid(cx));
        choose(cx, "wifi-trust", 2);
        assert!(form.read(cx).valid(cx) && form.read(cx).profile(cx).unwrap().server.is_empty());
        choose(cx, "wifi-method", 2);
        assert!(!form.read(cx).valid(cx));
        assert!(cx.node_with_id(id, "wifi-certificate").is_some());
        assert!(cx.node_with_id(id, "wifi-key").is_some());
    }
}
