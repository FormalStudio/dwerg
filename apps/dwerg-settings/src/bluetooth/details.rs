use super::*;
use dwerg_services::machine::bluetooth::details::{Change, Details};
use zbus::Connection;

const AUTO: &str = "bluetooth.auto-connect";
const BUDS: &str = "headphones.auto-connect";

pub(crate) fn auto_connect(model: &mut Model, address: String, on: bool, cx: &mut Context<Model>) {
    let mut devices = model.entries(AUTO);
    let registered = |v: &toml::Value| v.as_str() == Some(address.as_str());
    if devices.iter().any(registered) == on {
        return;
    }
    devices.retain(|v| !registered(v));
    if on {
        devices.push(address.into());
    }
    model.set_entries(AUTO, devices, cx);
}

pub(crate) struct Panel {
    pub device: Device,
    bus: Option<Connection>,
    state: Option<Details>,
    rename: Option<Entity<TextFieldState>>,
    pending: bool,
    queue: std::collections::VecDeque<Change>,
    watch: Option<async_channel::Sender<()>>,
    dirty: bool,
    failed: bool,
}

impl Panel {
    pub fn new(device: Device, bus: Option<Connection>, cx: &mut App) -> Entity<Self> {
        let panel = cx.new(|_| Self {
            device,
            bus,
            state: None,
            rename: None,
            pending: false,
            queue: Default::default(),
            watch: None,
            dirty: false,
            failed: false,
        });
        panel.update(cx, |this, cx| this.request(None, cx));
        panel
    }

    pub(crate) fn request(&mut self, change: Option<Change>, cx: &mut Context<Self>) {
        if let Some(change) = change {
            if !self.pending {
                self.failed = false;
            }
            crate::machine::enqueue(&mut self.queue, change);
            cx.notify();
        } else {
            self.dirty = true;
        }
        self.send(cx);
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        if self.pending || (self.queue.is_empty() && !self.dirty) {
            return;
        }
        self.pending = true;
        self.dirty = false;
        let change = self.queue.front().cloned();
        let rename = matches!(change, Some(Change::Alias(_)));
        let writing = change.is_some();
        let subscribe = self.watch.is_none();
        let (device, bus, weak) = (self.device.clone(), self.bus.clone(), cx.weak_entity());
        nd::system::spawn(
            async move {
                let bus = match bus {
                    Some(bus) => bus,
                    None => Connection::system().await.ok()?,
                };
                let signals = if subscribe {
                    Some(crate::machine::changes(&bus, "org.bluez", &device.path).await.ok()?)
                } else {
                    None
                };
                let (answer, failed) = match change {
                    None => (Details::read(&bus, &device).await.ok()?, false),
                    Some(change) => match Details::change(&bus, &device, &change).await {
                        Ok(reply) => {
                            let refused = !reply.matches(&change);
                            (reply, refused)
                        }
                        Err(_) => (Details::read(&bus, &device).await.ok()?, true),
                    },
                };
                Some((bus, answer, failed, signals))
            },
            move |result, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.pending = false;
                    if writing {
                        this.queue.pop_front();
                    }
                    if let Some((bus, state, failed, signals)) = result {
                        if let Some(signals) = signals {
                            let (watch, closed) = async_channel::bounded(1);
                            this.watch = Some(watch);
                            crate::machine::listen(cx.weak_entity(), signals, closed, |page, cx| {
                                page.request(None, cx)
                            });
                        }
                        this.bus = Some(bus);
                        this.state = Some(state);
                        this.failed |= failed;
                        if rename && !failed {
                            this.rename = None;
                        }
                    } else {
                        this.failed = true;
                    }
                    this.send(cx);
                    cx.notify();
                });
            },
        );
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if let Some(field) = &self.rename {
            let name = field.read(cx).text().trim();
            if !name.is_empty() {
                self.request(Some(Change::Alias(name.into())), cx);
            }
        }
    }

    fn name(&self, device: &Device, cx: &Context<Self>) -> AnyElement {
        let name = self.state.as_ref().map_or_else(|| device.label().to_owned(), |s| s.alias.clone());
        let row =
            prefs::row("bt-name-row".into(), name.clone()).icon(Icon::symbolic(symbol(&device.icon), Icon::Circle));
        if let Some(field) = &self.rename {
            let saving = self.queue.iter().any(|change| matches!(change, Change::Alias(_)));
            let empty = field.read(cx).text().trim().is_empty();
            let field = text_field("bt-alias")
                .bind(field)
                .label("Device Name")
                .disabled(saving)
                .w_full()
                .on_submit(cx.listener(|this, _: &TextSubmitted, _, cx| this.save(cx)));
            let cancel =
                button("bt-cancel", "Cancel").focusable().disabled(saving).on_click(cx.listener(|this, _, _, cx| {
                    this.rename = None;
                    this.failed = false;
                    cx.notify();
                }));
            let save = button("bt-save", "Save")
                .variant(ButtonVariant::Accent)
                .tab_stop(!saving && !empty)
                .disabled(saving || empty)
                .on_click(cx.listener(|this, _, _, cx| this.save(cx)));
            let form = v_flex()
                .w_full()
                .gap(px(8.))
                .py(px(8.))
                .child(field)
                .child(h_flex().w_full().justify_end().gap(px(8.)).child(cancel).child(save));
            return row.below(form.into_any_element()).build(cx);
        }
        let rename = button("bt-rename", "Rename").focusable().disabled(self.pending || self.state.is_none()).on_click(
            cx.listener(move |this, _, window, cx| {
                let field = cx.new(|_| TextFieldState::default().with_text(name.clone()));
                cx.observe(&field, |_, _, cx| cx.notify()).detach();
                this.rename = Some(field);
                window.focus_if_lost("bt-alias");
                cx.notify();
            }),
        );
        row.control(rename).build(cx)
    }

    pub fn groups(
        &self,
        device: &Device,
        model: &Entity<Model>,
        headphones: impl Fn(&mut Window, &mut App) + 'static,
        cx: &Context<Self>,
    ) -> Vec<prefs::Group> {
        let mut info = vec![self.name(device, cx)];
        let kind = match device.icon.as_str() {
            "audio-headphones" => "Headphones",
            "audio-headset" => "Headset",
            "audio-card" => "Speaker",
            "camera-photo" | "camera-video" => "Camera",
            "computer" => "Computer",
            "input-gaming" => "Game Controller",
            "input-keyboard" => "Keyboard",
            "input-mouse" => "Mouse",
            "input-tablet" => "Tablet",
            "phone" => "Phone",
            "printer" => "Printer",
            _ => "Bluetooth Device",
        };
        let status = if device.connected { "Connected" } else { "Not Connected" };
        info.push(prefs::row("bt-kind".into(), "Kind").note(Some(kind)).build(cx));
        let mut row = prefs::row("bt-status".into(), "Status").note(Some(status));
        let machine = model.read(cx).machine();
        let asked = |ask: &Ask| matches!(ask, Ask::Device(d,_) if d.path==device.path);
        if machine.refused(asked).is_some() {
            row = row.help([if device.connected { "Couldn’t disconnect." } else { "Couldn’t connect." }.to_owned()]);
        }
        let act = super::connection_button(
            "bt-connect".into(),
            device,
            model,
            machine.is_asked(asked) || self.state.as_ref().is_some_and(|s| s.blocked),
        );
        info.push(row.control(act).build(cx));
        if let Some(level) = device.battery {
            info.push(
                prefs::row("bt-battery".into(), "Battery").note(Some(format!("{:.0}%", level.as_percent()))).build(cx),
            );
        }
        info.push(prefs::row("bt-address".into(), "Address").note(Some(device.address.to_string())).build(cx));
        if self.failed {
            let retry = button("bt-reload", "Reload").focusable().on_click(cx.listener(|this, _, _, cx| {
                this.failed = false;
                this.request(None, cx)
            }));
            info.push(prefs::row("bt-error".into(), "Couldn’t update the device.").control(retry).build(cx));
        }
        let state = model.read(cx);
        let machine = state.machine();
        let known = machine.known();
        let supported = self.state.as_ref().is_some_and(|s| s.headphones)
            || known.headphones.iter().any(|h| h.path == device.path)
            || known.nearby.iter().any(|h| h.set.path == device.path);
        let mut groups = vec![prefs::group(None).rows(info)];
        let mut options = Vec::new();
        if let Some(details) = &self.state {
            let key = if supported { BUDS } else { AUTO };
            let address = device.address.to_string();
            let checked = if supported {
                state.now(key).and_then(toml::Value::as_bool).unwrap_or(true)
            } else {
                state.entries(key).iter().any(|v| v.as_str() == Some(&address))
            };
            let unavailable = supported && !known.headphone_monitor;
            let note = if unavailable {
                "Bluetooth can’t detect nearby charging cases."
            } else if supported {
                "Applies to all trusted earbuds when you open the case."
            } else if !details.trusted {
                "Turn on Trusted to let this device connect automatically."
            } else {
                "Connect at sign-in or when Bluetooth turns on."
            };
            let set = model.clone();
            let disabled = unavailable || state.broken().is_some_and(|(_, locked)| locked);
            let auto = switch("bt-auto")
                .label("Connect Automatically")
                .checked(checked)
                .tab_stop(!disabled)
                .disabled(disabled)
                .on_toggle(move |to: &Toggled, _, cx| {
                    set.update(cx, |model, cx| {
                        if supported {
                            model.set(key, Some(to.checked.into()), cx);
                        } else {
                            auto_connect(model, address.clone(), to.checked, cx);
                        }
                    });
                });
            options.push(
                prefs::row("bt-auto-row".into(), "Connect Automatically")
                    .help([state.trouble(key).unwrap_or_else(|| note.into())])
                    .control(auto)
                    .build(cx),
            );
            let mut trusted = details.trusted;
            let mut blocked = details.blocked;
            for change in &self.queue {
                match change {
                    Change::Trusted(on) => trusted = *on,
                    Change::Blocked(on) => blocked = *on,
                    Change::Alias(_) => {}
                }
            }
            let trust = switch("bt-trusted").label("Trusted").checked(trusted).tab_stop(true).on_toggle(
                cx.listener(|page, to: &Toggled, _, cx| page.request(Some(Change::Trusted(to.checked)), cx)),
            );
            options.push(
                prefs::row("bt-trusted-row".into(), "Trusted")
                    .help(["Allow this device to use Bluetooth services without asking.".to_owned()])
                    .control(trust)
                    .build(cx),
            );
            let weak = cx.weak_entity();
            let name = details.alias.clone();
            let block = switch("bt-block").label("Block").checked(blocked).tab_stop(true).on_toggle(
                move |to: &Toggled, window, cx| {
                    let weak = weak.clone();
                    if !to.checked {
                        let _ = weak.update(cx, |page, cx| page.request(Some(Change::Blocked(false)), cx));
                        return;
                    }
                    window.confirm(
                        cx,
                        format!("Block “{name}”?"),
                        Some("This disconnects the device. It can’t connect again until you unblock it.".into()),
                        "Block",
                        move |yes, cx| {
                            let _ = weak.update(cx, |page, cx| {
                                if yes { page.request(Some(Change::Blocked(true)), cx) } else { cx.notify() }
                            });
                        },
                    );
                },
            );
            options.push(
                prefs::row("bt-block-row".into(), "Block")
                    .help(["Disconnect this device and prevent it from connecting again.".to_owned()])
                    .control(block)
                    .build(cx),
            );
        }
        if supported {
            let open = Rc::new(headphones);
            let press = open.clone();
            let button = icon_button("bt-headphones", Icon::ChevronRight)
                .tooltip("Headphones")
                .focusable()
                .on_click(move |_: &ClickEvent, w, cx| open(w, cx));
            options.push(
                prefs::row("bt-headphones-row".into(), "Headphones")
                    .on_press(move |w, cx| press(w, cx))
                    .control(button)
                    .build(cx),
            );
        }
        groups.push(prefs::group(None).rows(options));
        let removing = |ask: &Ask| matches!(ask,Ask::Remove(d) if d.path==device.path);
        let (model, device) = (model.clone(), device.clone());
        let forget = button("bt-forget", "Forget This Device")
            .variant(ButtonVariant::Destructive)
            .focusable()
            .disabled(self.pending || machine.is_asked(removing))
            .on_click(move |_: &ClickEvent, w, cx| confirm(&device, &model, w, cx));
        let failure = machine.refused(removing).map(|_| "Couldn’t forget the device. Try again.");
        groups.push(
            prefs::group(None)
                .above(h_flex().w_full().justify_center().child(forget).into_any_element())
                .below(failure),
        );
        groups
    }
}
