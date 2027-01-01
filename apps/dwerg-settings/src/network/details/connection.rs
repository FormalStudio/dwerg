use super::{Details, Edit, Target};
use crate::{network::sharing, prefs};
use dwerg_services::{
    hotspot::Hotspot,
    network::connection::{self, Assignment, Change, Invalid, Ip, Profile},
};
use nd::prelude::*;
use zbus::Connection;

const READ_ERROR: &str = "Couldn’t read this connection.";

pub(super) struct Link {
    bus: Connection,
    pub(super) data: connection::Details,
    pending: bool,
    queue: std::collections::VecDeque<Change>,
    refreshing: bool,
    dirty: bool,
    _watch: async_channel::Sender<()>,
    shared: Option<Hotspot>,
    draft: Option<Draft>,
}

fn method_name(method: Assignment) -> &'static str {
    match method {
        Assignment::Auto => "Automatic",
        Assignment::Manual => "Manual",
        Assignment::Off => "Off",
        Assignment::LinkLocal => "Link-Local Only",
        Assignment::Ignore => "Ignore",
        Assignment::Dhcp => "DHCP Only",
        Assignment::Shared => "Shared",
    }
}

struct Draft {
    method: Assignment,
    original: Ip,
    invalid: Option<Invalid>,
    v6: bool,
    addresses: Entity<TextFieldState>,
    router: Entity<TextFieldState>,
    dns: Entity<TextFieldState>,
}
impl Draft {
    fn new(ip: &Ip, v6: bool, cx: &mut App) -> Self {
        let mut field = |text: String| cx.new(|_| TextFieldState::default().with_text(text));
        Self {
            v6,
            method: ip.method,
            original: ip.clone(),
            invalid: None,
            addresses: field(ip.addresses.join(", ")),
            router: field(ip.router.clone()),
            dns: field(ip.dns.join(", ")),
        }
    }

    fn value(&self, cx: &App) -> Ip {
        let list = |field: &Entity<TextFieldState>| {
            field.read(cx).text().split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect()
        };
        let mut ip = Ip { method: self.method, ..Default::default() };
        if self.method == Assignment::Manual {
            ip.addresses = list(&self.addresses);
            ip.router = self.router.read(cx).text().trim().into();
        } else if self.method == self.original.method {
            ip.addresses.clone_from(&self.original.addresses);
            ip.router.clone_from(&self.original.router);
        }
        if self.method.allows_dns() {
            ip.dns = list(&self.dns);
        }
        ip
    }

    fn page(&self, pending: bool, error: Option<&'static str>, narrow: bool, cx: &Context<Details>) -> AnyElement {
        let mut choices = vec![Assignment::Auto, Assignment::Manual, Assignment::LinkLocal, Assignment::Off];
        if !choices.contains(&self.original.method) {
            choices.push(self.original.method);
        }
        let selected = choices.iter().position(|m| *m == self.method).unwrap_or_default();
        let labels: Vec<_> = choices.iter().copied().map(method_name).collect();
        let menu = select("ip-method", labels)
            .label("Method")
            .selected(selected)
            .tab_stop(!pending)
            .disabled(pending)
            .on_change(cx.listener(move |page, to: &SelectChanged, _, cx| {
                if let Some(draft) = page.link.as_mut().and_then(|l| l.draft.as_mut())
                    && let Some(method) = choices.get(to.index)
                {
                    draft.method = *method;
                    draft.invalid = None;
                    page.error = None;
                    cx.notify();
                }
            }));
        let mut rows = vec![prefs::row("ip-method-row".into(), "Method").control(menu).build(cx)];
        let field = |id: &'static str,
                     title: &'static str,
                     hint: &'static str,
                     value: &Entity<TextFieldState>,
                     which: Invalid,
                     why: String| {
            let control = text_field(id)
                .label(title)
                .placeholder(hint)
                .bind(value)
                .disabled(pending)
                .tab_stop(!pending)
                .w_full()
                .on_submit(cx.listener(|page, _: &TextSubmitted, _, cx| page.save_ip(cx)));
            prefs::row(format!("{id}-row"), title)
                .help((self.invalid == Some(which)).then_some(why))
                .below(div().mt(px(6.)).mb(px(8.)).child(control).into_any_element())
                .build(cx)
        };
        let (family, address, router, dns) = if self.v6 {
            ("IPv6", "2001:db8::2/64", "2001:db8::1", "2001:db8::53")
        } else {
            ("IPv4", "192.0.2.2/24", "192.0.2.1", "192.0.2.53")
        };
        if self.method == Assignment::Manual {
            rows.push(field(
                "ip-address",
                "Addresses and Prefixes",
                address,
                &self.addresses,
                Invalid::Address,
                format!("Enter an {family} address and include a prefix, as in {address}."),
            ));
            rows.push(field(
                "ip-router",
                "Router",
                router,
                &self.router,
                Invalid::Router,
                format!("Enter the router’s {family} address, such as {router}."),
            ));
        }
        if self.method.allows_dns() {
            rows.push(field(
                "ip-dns",
                "DNS Servers",
                dns,
                &self.dns,
                Invalid::Dns,
                format!("Enter an {family} address for each DNS server, such as {dns}."),
            ));
        }
        let note = match self.method {
            Assignment::Auto | Assignment::Dhcp => {
                Some("Leave DNS servers blank to use the network’s servers. Separate entries with commas.")
            }
            Assignment::Manual => Some("Separate addresses or DNS servers with commas."),
            _ => None,
        };
        let group = prefs::group(Some(family.into())).rows(rows).below(note).build(cx);
        let cancel =
            button("ip-cancel", "Cancel").focusable().disabled(pending).on_click(cx.listener(|page, _, _, cx| {
                if let Some(link) = &mut page.link {
                    link.draft = None;
                }
                page.error = None;
                cx.notify();
            }));
        let save = button("ip-save", "Save")
            .variant(ButtonVariant::Accent)
            .focusable()
            .disabled(pending)
            .on_click(cx.listener(|page, _, _, cx| page.save_ip(cx)));
        let actions = h_flex().w_full().justify_end().gap(px(8.)).child(cancel).child(save);
        let mut parts = vec![group];
        if let Some(why) = error {
            parts.push(text(why).into_any_element());
        }
        parts.push(actions.into_any_element());
        prefs::page("ip-details".into(), narrow, parts)
    }
}

impl Details {
    fn save_ip(&mut self, cx: &mut Context<Self>) {
        let Some(link) = self.link.as_mut().filter(|l| !l.pending) else { return };
        let Some(draft) = &mut link.draft else { return };
        let v6 = draft.v6;
        draft.invalid = None;
        self.error = None;
        match draft.value(cx).normalized(v6) {
            Ok(ip) => self.change(if v6 { Change::V6(ip) } else { Change::V4(ip) }, cx),
            Err(field) => {
                draft.invalid = Some(field);
                cx.notify();
            }
        }
    }

    pub(super) fn load_link(&mut self, target: Target, bus: Option<Connection>, cx: &mut Context<Self>) {
        let weak = cx.weak_entity();
        nd::system::spawn(
            async move {
                let bus = match bus {
                    Some(bus) => bus,
                    None => Connection::system().await.ok()?,
                };
                let signals =
                    crate::machine::changes(&bus, "org.freedesktop.NetworkManager", "/org/freedesktop/NetworkManager")
                        .await
                        .ok()?;
                let data = connection::read(&bus, &target).await.ok()?;
                Some((bus, data, signals))
            },
            move |result, cx| {
                let _ = weak.update(cx, |page, cx| {
                    page.link = result.map(|(bus, data, signals)| {
                        let (watch, closed) = async_channel::bounded(1);
                        crate::machine::listen(cx.weak_entity(), signals, closed, Self::refresh);
                        Link {
                            bus,
                            data,
                            pending: false,
                            shared: None,
                            draft: None,
                            queue: Default::default(),
                            refreshing: false,
                            dirty: false,
                            _watch: watch,
                        }
                    });
                    page.error = page.link.is_none().then_some(READ_ERROR);
                    cx.notify();
                });
            },
        );
    }

    pub(crate) fn sync(&mut self, model: &Entity<crate::Model>, cx: &mut Context<Self>) -> bool {
        if self.done() {
            return true;
        }
        self.model.get_or_insert_with(|| model.clone());
        let machine = model.read(cx).machine();
        if let Edit::Enterprise(n) = &self.target
            && n.known
            && machine.network(&n.ssid).is_none_or(|now| !now.known)
        {
            self.done = true;
            return true;
        }
        let Edit::Connection(target) = &mut self.target else { return false };
        let current = match target {
            Target::Wifi(n) => machine
                .network(&n.ssid)
                .filter(|now| now.device == n.device && (now.known || crate::machine::is_on(now.state)))
                .map(|n| Target::Wifi(Box::new(n.clone()))),
            Target::Wired(d) => machine.wired().find(|now| now.path == d.path).cloned().map(Target::Wired),
        };
        let Some(current) = current else {
            self.done = true;
            return true;
        };
        if *target != current {
            *target = current;
            self.refresh(cx);
        }
        false
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(link) = &mut self.link else { return };
        let Edit::Connection(target) = &self.target else { return };
        if link.pending || link.refreshing {
            link.dirty = true;
            return;
        }
        link.refreshing = true;
        link.dirty = false;
        let (weak, bus, target) = (cx.weak_entity(), link.bus.clone(), target.clone());
        let pinned = link.data.profile.clone();
        let read = async move { connection::read_profile(&bus, &target, pinned.as_ref()).await };
        nd::system::spawn(read, move |result, cx| {
            let _ = weak.update(cx, |page, cx| {
                let Some(link) = &mut page.link else { return };
                link.refreshing = false;
                if !link.pending && !link.dirty {
                    match result {
                        Ok(data) => {
                            if let Some(old) = &link.data.profile
                                && data.profile.as_ref().is_none_or(|p| !old.same_profile(p))
                            {
                                page.done = true;
                                page.link = None;
                            } else {
                                link.data = data;
                                if page.error == Some(READ_ERROR) {
                                    page.error = None;
                                }
                            }
                        }
                        Err(_) => {
                            if link.draft.is_none() {
                                page.link = None;
                            }
                            page.error = Some(READ_ERROR);
                        }
                    }
                    cx.notify();
                } else if !link.pending {
                    page.refresh(cx);
                }
            });
        });
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        if let Some(link) = &mut self.link {
            link.pending = false;
            if !link.queue.is_empty() {
                self.send(cx);
            } else if link.dirty && !self.done {
                self.refresh(cx);
            }
        }
        cx.notify();
    }

    fn begin(&mut self, cx: &mut Context<Self>) -> Option<(Connection, Profile)> {
        let link = self.link.as_mut().filter(|l| !l.pending)?;
        let profile = link.data.profile.clone()?;
        link.pending = true;
        link.dirty |= link.refreshing;
        if link.queue.is_empty() {
            self.error = None;
        }
        cx.notify();
        Some((link.bus.clone(), profile))
    }

    fn change(&mut self, change: Change, cx: &mut Context<Self>) {
        let Some(link) = &mut self.link else { return };
        crate::machine::enqueue(&mut link.queue, change);
        if !link.pending {
            self.error = None;
            self.send(cx);
        }
        cx.notify();
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let Some(change) = self.link.as_ref().and_then(|l| l.queue.front()).cloned() else { return };
        let Some((bus, profile)) = self.begin(cx) else { return };
        let weak = cx.weak_entity();
        nd::system::spawn(
            async move {
                let result = profile.change(&bus, &change).await;
                let accepted = result.as_ref().is_ok_and(|p| match &change {
                    Change::Auto(on) => p.auto == *on,
                    Change::Private(on) => p.private == *on,
                    Change::Metered(on) => p.metered == *on,
                    Change::V4(ip) => p.v4 == *ip,
                    Change::V6(ip) => p.v6 == *ip,
                });
                let now = match result {
                    Ok(now) => now,
                    Err(_) => profile.refresh(&bus).await.unwrap_or(profile),
                };
                (now, accepted)
            },
            move |(now, accepted), cx| {
                let _ = weak.update(cx, |page, cx| {
                    if let Some(link) = &mut page.link {
                        link.queue.pop_front();
                        link.data.profile = Some(now);
                        if accepted {
                            link.draft = None;
                        } else {
                            page.error = Some("Couldn’t save the change. Check your permissions and try again.");
                        }
                    }
                    page.finish(cx);
                });
            },
        );
    }

    fn share(&mut self, cx: &mut Context<Self>) {
        if let Some(link) = &mut self.link
            && link.shared.take().is_some()
        {
            cx.notify();
            return;
        }
        let Some((bus, profile)) = self.begin(cx) else { return };
        let weak = cx.weak_entity();
        nd::system::spawn(async move { profile.share(&bus).await.ok().flatten() }, move |shared, cx| {
            let _ = weak.update(cx, |page, cx| {
                if let Some(link) = &mut page.link {
                    page.error = shared.is_none().then_some("The saved password is unavailable.");
                    link.shared = shared;
                }
                page.finish(cx);
            });
        });
    }

    fn forget(&mut self, cx: &mut Context<Self>) {
        let Some((bus, profile)) = self.begin(cx) else { return };
        let weak = cx.weak_entity();
        nd::system::spawn(async move { profile.forget(&bus).await.is_ok() }, move |done, cx| {
            let _ = weak.update(cx, |page, cx| {
                page.error = (!done).then_some("Couldn’t forget the network. Check your permissions and try again.");
                page.done = done;
                page.finish(cx);
            });
        });
    }
}

impl Link {
    fn option(
        &self,
        id: &'static str,
        title: &'static str,
        on: bool,
        change: fn(bool) -> Change,
        cx: &Context<Details>,
    ) -> AnyElement {
        let waiting = self.pending && self.queue.is_empty();
        let on = self
            .queue
            .iter()
            .rev()
            .find_map(|request| match request {
                Change::Auto(value) | Change::Metered(value) | Change::Private(value)
                    if std::mem::discriminant(request) == std::mem::discriminant(&change(on)) =>
                {
                    Some(*value)
                }
                _ => None,
            })
            .unwrap_or(on);
        let control = switch(id)
            .label(title)
            .checked(on)
            .tab_stop(!waiting)
            .disabled(waiting)
            .on_toggle(cx.listener(move |page, event: &Toggled, _, cx| page.change(change(event.checked), cx)));
        let row = prefs::row(format!("{id}-row"), title);
        let row = if matches!(change(on), Change::Private(_)) {
            row.help(["Changes take effect the next time you connect.".to_owned()])
        } else {
            row
        };
        row.control(control).build(cx)
    }

    fn address(&self, v6: bool, profile: &Profile, cx: &Context<Details>) -> AnyElement {
        let (label, id, ip) = if v6 { ("IPv6", "ip6", &profile.v6) } else { ("IPv4", "ip4", &profile.v4) };
        let edit =
            button(id, "Edit").tooltip(format!("Edit {label} and DNS")).focusable().disabled(self.pending).on_click(
                cx.listener(move |page, _, _, cx| {
                    if let Some(link) = &mut page.link
                        && let Some(profile) = &link.data.profile
                    {
                        link.shared = None;
                        link.draft = Some(Draft::new(if v6 { &profile.v6 } else { &profile.v4 }, v6, cx));
                        page.focus_form = true;
                        page.error = None;
                        cx.notify();
                    }
                }),
            );
        let method = method_name(ip.method);
        let note = if ip.dns.is_empty() { method.to_owned() } else { format!("{method}, manual DNS") };
        prefs::row(format!("{id}-row"), label).note(Some(note)).control(edit).build(cx)
    }

    pub(super) fn page(
        &self,
        target: &Target,
        narrow: bool,
        error: Option<&'static str>,
        model: Option<&Entity<crate::Model>>,
        cx: &Context<Details>,
    ) -> AnyElement {
        if let Some(draft) = &self.draft {
            return draft.page(self.pending, error, narrow, cx);
        }
        let data = &self.data;
        let name = match target {
            Target::Wifi(n) => n.ssid.clone(),
            Target::Wired(d) => format!("Ethernet ({})", d.interface),
        };
        let status = if data.connected { "Connected" } else { "Not Connected" };
        let mut row = prefs::row("network-name".into(), name.clone()).note(Some(status));
        if let Some(model) = model {
            use dwerg_services::machine::{Ask, network::ConnectionState};
            let machine = model.read(cx).machine();
            let ask = match target {
                Target::Wifi(n) if data.connected => Ask::Leave(*n.clone()),
                Target::Wifi(n) => Ask::Join(*n.clone(), None),
                Target::Wired(d) => Ask::Wired(d.interface.clone(), !data.connected),
            };
            let changing = match target {
                Target::Wifi(n) => machine.is_changing(n) || (!data.connected && !n.visible),
                Target::Wired(d) => {
                    d.state == ConnectionState::Unknown
                        || d.state.is_changing()
                        || machine.is_asked(|a| matches!(a,Ask::Wired(port,_) if *port==d.interface))
                }
            };
            let label = if data.connected { "Disconnect" } else { "Connect" };
            if machine.refused(|a| *a == ask).is_some() {
                row = row.help([if data.connected {
                    "Couldn’t disconnect."
                } else {
                    "Couldn’t connect. Check the network settings."
                }
                .to_owned()]);
            }
            let model = model.clone();
            let button = button("net-connect", label).focusable().disabled(changing || self.pending).on_click(
                move |_: &ClickEvent, window, cx| {
                    crate::network::ask_before_disconnect(ask.clone(), &model, window, cx);
                },
            );
            row = row.control(button);
        }
        let mut rows = vec![row.build(cx)];
        if let Some(profile) = &data.profile {
            rows.push(self.option("net-auto", "Connect Automatically", profile.auto, Change::Auto, cx));
            rows.push(self.option("net-metered", "Metered Connection", profile.metered, Change::Metered, cx));
            rows.push(self.option("net-private", "Private Hardware Address", profile.private, Change::Private, cx));
        } else {
            rows.push(prefs::row("network-unsaved".into(), "No saved connection").build(cx));
        }
        let mut parts = vec![prefs::group(None).rows(rows).below(error).build(cx)];
        let mut facts = Vec::new();
        let mut fact = |key: &str, title: &'static str, value: String| {
            if value.is_empty() {
                return;
            }
            let row = prefs::row(format!("net-{key}"), title);
            facts.push(if value.len() > 20 { row.help([value]) } else { row.note(Some(value)) }.build(cx));
        };
        match target {
            Target::Wifi(n) => {
                fact("security", "Security", n.security.label().into());
                if n.visible {
                    fact("signal", "Signal", format!("{}%", n.signal.to_percent().rounded()));
                    if let Some(f) = n.frequency {
                        let band = f.band().map(str::to_owned).unwrap_or_else(|| format!("{} MHz", f.as_mhz()));
                        let channel = if (4910..5000).contains(&f.as_mhz()) {
                            Some((f.as_mhz() - 4000) / 5)
                        } else {
                            f.channel()
                        };
                        fact(
                            "band",
                            "Band",
                            channel.map_or_else(|| band.clone(), |ch| format!("{band}, channel {ch}")),
                        );
                    }
                }
            }
            Target::Wired(_) => {
                if let Some(profile) = &data.profile {
                    fact("security", "Security", if profile.enterprise { "802.1X" } else { "None" }.into())
                }
            }
        }
        if let Some(speed) = data.speed.filter(|s| *s > 0.) {
            fact("speed", "Link Speed", format!("{speed} Mb/s"));
        }
        if let Some(permanent) = &data.hardware {
            fact("mac", "Hardware Address", permanent.clone());
        }
        if data.current != data.hardware
            && let Some(current) = &data.current
        {
            fact("using", "Current Address", current.clone());
        }
        for (key, name, ip) in [("v4", "IPv4 Address", &data.v4), ("v6", "IPv6 Address", &data.v6)] {
            fact(key, name, ip.addresses.join(", "));
        }
        let routers = [&data.v4.router, &data.v6.router]
            .into_iter()
            .filter(|s| !s.is_empty())
            .map(String::as_str)
            .collect::<Vec<_>>();
        fact("router", "Router", routers.join(", "));
        fact("dns", "DNS", data.v4.dns.iter().chain(&data.v6.dns).cloned().collect::<Vec<_>>().join(", "));
        if !facts.is_empty() {
            parts.push(prefs::group(Some("Connection".into())).rows(facts).build(cx));
        }
        if let Some(profile) = &data.profile {
            let mut rows = vec![self.address(false, profile, cx), self.address(true, profile, cx)];
            if let Target::Wifi(n) = target
                && n.security.is_enterprise()
            {
                let open = button("net-enterprise", "Edit")
                    .tooltip("Edit Enterprise Settings")
                    .focusable()
                    .disabled(self.pending)
                    .on_click(cx.listener(|page, _, _, cx| {
                        if let Edit::Connection(Target::Wifi(n)) = &page.target {
                            page.target = Edit::Enterprise(n.clone());
                            page.link = None;
                            page.load(cx);
                        }
                    }));
                rows.push(prefs::row("net-enterprise-row".into(), "Enterprise Settings").control(open).build(cx));
            }
            parts.push(
                prefs::group(Some("Configuration".into()))
                    .rows(rows)
                    .below(data.connected.then_some("Address changes take effect the next time you connect."))
                    .build(cx),
            );
            if profile.protection.is_some() {
                let label = if self.shared.is_some() { "Hide Password" } else { "Share Password" };
                let share = button("net-share", label)
                    .focusable()
                    .disabled(self.pending)
                    .on_click(cx.listener(|page, _, _, cx| page.share(cx)));
                let mut area = v_flex().w_full().items_center().gap(px(12.)).child(share);
                if let Some(shared) = &self.shared {
                    area = area.children(sharing::qr(shared)).child(text(shared.password.to_string()));
                }
                parts.push(area.into_any_element());
            }
            let panel = cx.weak_entity();
            let body = if data.connected {
                "This disconnects the network and removes its saved settings."
            } else {
                "This removes the saved connection and its settings."
            };
            let forget = button("net-forget", "Forget This Network")
                .variant(ButtonVariant::Destructive)
                .focusable()
                .disabled(self.pending)
                .on_click(move |_: &ClickEvent, window, cx| {
                    let weak = panel.clone();
                    window.confirm(cx, format!("Forget “{name}”?"), Some(body.into()), "Forget", move |yes, cx| {
                        if yes {
                            let _ = weak.update(cx, Details::forget);
                        }
                    });
                });
            parts.push(h_flex().w_full().justify_center().child(forget).into_any_element());
        }
        prefs::page("connection-details".into(), narrow, parts)
    }
}
