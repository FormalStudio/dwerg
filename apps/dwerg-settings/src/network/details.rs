//! A network editor lives until the user returns to the list. Only a join started here can be cancelled here.

mod connection;
use super::Target;

#[path = "../proxy.rs"]
mod proxy;

use std::rc::Rc;

use crate::prefs;
use dwerg_services::{
    network::{self, Authority, Enterprise, EnterpriseError, Inner, Keeps, Method},
    proxy::ProxyStore,
};
use dwerg_setup::wifi::{JoinError, Security, Step, Wifi, WifiNetwork};
use dwerg_setup_ui::wifi_join::{self as join, Form, Profile, Trust};
use futures_lite::future::or;
use nd::prelude::*;
use zbus::{Connection, zvariant::OwnedObjectPath};
use zeroize::Zeroizing;

pub(super) use proxy::label;
type Back = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    Proxy,
    Connection(Target),
    Hidden,
    Enterprise(Box<WifiNetwork>),
}

impl Edit {
    pub fn title(&self) -> &'static str {
        match self {
            Self::Connection(_) => "Network Details",
            Self::Proxy => "Network Proxy",
            Self::Hidden => "Join a Hidden Network",
            Self::Enterprise(n) if n.known => "Network Details",
            Self::Enterprise(_) => "Join Enterprise Network",
        }
    }
}

struct Saved {
    path: OwnedObjectPath,
    value: Enterprise,
}

fn profile(what: &Enterprise) -> Profile {
    let mut profile = Profile { identity: what.identity.clone(), server: what.server.clone(), ..Profile::default() };
    profile.method = match &what.method {
        Method::Peap => join::Method::Peap,
        Method::Ttls(inner) => {
            profile.inner = *inner as usize;
            join::Method::Ttls
        }
        Method::Tls { certificate, key } => {
            profile.certificate.clone_from(certificate);
            profile.key.clone_from(key);
            join::Method::Tls
        }
    };
    profile.trust = match &what.authority {
        Authority::System => Trust::System,
        Authority::File(file) => {
            profile.ca.clone_from(file);
            Trust::File
        }
        Authority::Unchecked => Trust::Unchecked,
    };
    profile
}

fn problem(why: EnterpriseError) -> &'static str {
    match why {
        EnterpriseError::Network => "Enter a network name of up to 32 bytes.",
        EnterpriseError::Identity => "Enter your identity.",
        EnterpriseError::Server => "Enter the server’s domain, such as example.org.",
        EnterpriseError::File(_) => "Choose a readable certificate or key file.",
        EnterpriseError::Unknown => "These authentication settings can’t be edited here.",
        EnterpriseError::Refused => "You don’t have permission to change this network.",
        EnterpriseError::Bus(_) => "Couldn’t save the network settings.",
    }
}

/// What is saved with an identity. A network is known by its name, so what is saved of it can be for an open one.
async fn read(bus: &Connection, name: &str) -> Result<Option<Saved>, &'static str> {
    let profiles = network::profiles(bus).await.map_err(|_| "Couldn’t read saved networks.")?;
    let Some(profile) = profiles.into_iter().find(|p| p.network == name) else { return Ok(None) };
    let value = network::read(bus, &profile.path).await.map_err(problem)?;
    Ok(Some(Saved { path: profile.path, value }))
}

struct Request {
    name: String,
    security: Security,
    enterprise: Option<Enterprise>,
    password: Option<Zeroizing<String>>,
    path: Option<OwnedObjectPath>,
    edit: bool,
}

impl Request {
    fn new(form: &Form, target: &Edit, saved: Option<&Saved>, path: Option<OwnedObjectPath>, cx: &App) -> Self {
        let name = form.name(cx).to_owned();
        let security = form.security();
        let password = form.password.read(cx).text();
        let enterprise = form.profile(cx).map(|p| {
            let method = match p.method {
                join::Method::Peap => Method::Peap,
                join::Method::Ttls => Method::Ttls(match p.inner {
                    1 => Inner::Chap,
                    2 => Inner::Mschap,
                    3 => Inner::Mschapv2,
                    _ => Inner::Pap,
                }),
                join::Method::Tls => Method::Tls { certificate: p.certificate, key: p.key },
            };
            let authority = match p.trust {
                Trust::System => Authority::System,
                Trust::File => Authority::File(p.ca),
                Trust::Unchecked => Authority::Unchecked,
            };
            Enterprise {
                network: name.clone(),
                identity: p.identity,
                server: p.server,
                method,
                authority,
                secret: (saved.is_none() || !password.is_empty()).then(|| Zeroizing::new(password.to_string())),
                anonymous: saved.map_or_else(String::new, |s| s.value.anonymous.clone()),
                keeps: saved.map_or(Keeps::Keyring, |s| s.value.keeps),
                hidden: saved.map_or(matches!(target, Edit::Hidden), |s| s.value.hidden),
            }
        });
        let password = (enterprise.is_none() && security.is_secured()).then(|| Zeroizing::new(password.to_string()));
        let path = saved.map(|s| s.path.clone()).or(path);
        Self { name, security, enterprise, password, path, edit: saved.is_some() }
    }

    async fn run(
        self,
        bus: &Connection,
        send: &async_channel::Sender<Event>,
        cancel: async_channel::Receiver<()>,
    ) -> Result<(), &'static str> {
        let profile = if let Some(what) = self.enterprise {
            let saves = match &self.path {
                // Only who edits a profile changes one that is not theirs alone.
                Some(made) if !self.edit => network::save_again(bus, &what, self.security, made).await,
                path => network::save(bus, &what, self.security, path.as_ref()).await,
            };
            let path = saves.map_err(problem)?;
            if self.edit {
                return Ok(());
            }
            let _ = send.try_send(Event::Saved(self.name.clone(), path.clone()));
            Some(path)
        } else {
            None
        };
        let wifi = Wifi::new(bus, std::env::var("USER").ok()).await.map_err(|_| "Wi-Fi is unavailable.")?;
        let tell = |step| {
            let _ = send.try_send(Event::Step(step));
        };
        let attempt = async {
            if let Some(path) = profile {
                wifi.join_saved(&path, &self.name, self.security, tell).await
            } else {
                wifi.join_hidden(&self.name, self.security, self.password.as_ref().map(|p| p.as_str()), tell).await
            }
        };
        match or(
            async {
                let _ = cancel.recv().await;
                None
            },
            async { Some(attempt.await) },
        )
        .await
        {
            Some(result) => result.map_err(join::failure),
            None => {
                let _ = wifi.stop().await;
                Err(join::failure(JoinError::Other))
            }
        }
    }
}

enum Event {
    Step(Step),
    Saved(String, OwnedObjectPath),
    Done(Result<(), &'static str>),
}

pub struct Details {
    target: Edit,
    link: Option<connection::Link>,
    model: Option<Entity<crate::Model>>,
    password: Entity<TextFieldState>,
    saved: Option<Saved>,
    made: Option<(String, OwnedObjectPath)>,
    form: Option<Entity<Form>>,
    proxy: Option<Entity<proxy::Draft>>,
    focus_form: bool,
    step: Option<Step>,
    error: Option<&'static str>,
    cancel: Option<async_channel::Sender<()>>,
    done: bool,
}

impl Details {
    pub fn new(target: Edit, password: Entity<TextFieldState>, cx: &mut App) -> Entity<Self> {
        let entity = cx.new(|_| Self {
            target,
            link: None,
            model: None,
            password,
            saved: None,
            made: None,
            form: None,
            proxy: None,
            focus_form: false,
            step: None,
            error: None,
            cancel: None,
            done: false,
        });
        entity.update(cx, Self::load);
        entity
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        let weak = cx.weak_entity();
        match &self.target {
            Edit::Connection(target) => self.load_link(target.clone(), None, cx),
            Edit::Proxy => {
                let store = ProxyStore::default();
                nd::system::spawn(
                    async move { (dwerg_services::proxy::read(&store).await, store) },
                    move |(value, store), cx| {
                        let _ = weak.update(cx, |this, cx| {
                            match value {
                                Ok(value) => {
                                    let draft = proxy::Draft::new(value, store, cx);
                                    cx.observe(&draft, |this, draft, cx| {
                                        this.done = draft.read(cx).done;
                                        cx.notify();
                                    })
                                    .detach();
                                    this.proxy = Some(draft);
                                    this.focus_form = true;
                                }
                                Err(_) => this.error = Some("Couldn’t read the proxy settings."),
                            }
                            cx.notify();
                        });
                    },
                );
            }
            Edit::Enterprise(n) if n.known => {
                let name = n.ssid.clone();
                let reads = async move {
                    let bus = Connection::system().await.map_err(|_| "NetworkManager is unavailable.")?;
                    read(&bus, &name).await
                };
                nd::system::spawn(reads, move |result, cx| {
                    let _ = weak.update(cx, |this, cx| this.has_read(result, cx));
                });
            }
            _ => self.make_form(cx),
        }
        cx.notify();
    }

    fn has_read(&mut self, result: Result<Option<Saved>, &'static str>, cx: &mut Context<Self>) {
        match result {
            Ok(saved) => {
                self.saved = saved;
                self.make_form(cx);
            }
            Err(why) => self.error = Some(why),
        }
        cx.notify();
    }

    fn make_form(&mut self, cx: &mut Context<Self>) {
        let network = if let Edit::Enterprise(n) = &self.target { Some(n.as_ref()) } else { None };
        let form = Form::new(network, self.saved.as_ref().map(|s| profile(&s.value)), self.password.clone(), cx);
        cx.observe(&form, |_, _, cx| cx.notify()).detach();
        self.form = Some(form);
        self.focus_form = true;
    }

    pub fn done(&self) -> bool {
        self.done
    }

    pub fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.form else { return };
        if self.step.is_some() || !form.read(cx).valid(cx) {
            return;
        }
        let path = self.made.as_ref().filter(|(name, _)| name == form.read(cx).name(cx)).map(|(_, path)| path.clone());
        let request = Request::new(form.read(cx), &self.target, self.saved.as_ref(), path, cx);
        form.update(cx, |form, cx| form.clear_password(window, cx));
        if !request.edit && self.model.as_ref().is_some_and(|m| super::changing_wifi(m.read(cx))) {
            let weak = cx.weak_entity();
            window.confirm(
                cx,
                "Switch Wi-Fi networks?",
                Some("This disconnects the current Wi-Fi network.".into()),
                "Switch",
                move |yes, cx| {
                    if yes {
                        cx.defer(move |cx| {
                            let _ = weak.update(cx, |page, cx| page.start(request, cx));
                        });
                    }
                },
            );
        } else {
            self.start(request, cx);
        }
    }

    fn start(&mut self, request: Request, cx: &mut Context<Self>) {
        self.error = None;
        self.step = Some(Step::Preparing);
        let (send, events) = async_channel::unbounded();
        let (stop, cancel) = async_channel::bounded(1);
        self.cancel = Some(stop);
        nd::system::spawn(
            async move {
                let result = match Connection::system().await {
                    Ok(bus) => request.run(&bus, &send, cancel).await,
                    Err(_) => Err("NetworkManager is unavailable."),
                };
                let _ = send.try_send(Event::Done(result));
            },
            |_, _| {},
        );
        receive(cx.weak_entity(), events);
        cx.notify();
    }

    pub fn page(&mut self, narrow: bool, reduced: bool, back: Back, cx: &mut Context<Self>) -> AnyElement {
        let focus = std::mem::take(&mut self.focus_form);
        if focus {
            let fields: &[_] = match self.target {
                Edit::Hidden => &["wifi-name"],
                Edit::Enterprise(_) => &[join::IDENTITY],
                Edit::Connection(_) => &["ip-address", "ip-dns"],
                Edit::Proxy => &["proxy-url", "proxy-http-host"],
            };
            prefs::focus_form(fields, cx);
        }
        if let (Edit::Connection(target), Some(link)) = (&self.target, &self.link) {
            return link.page(target, narrow, self.error, self.model.as_ref(), cx);
        }
        if let Some(proxy) = &self.proxy {
            let proxy = proxy.clone();
            return deferred(move |window, cx| {
                if focus {
                    window.focus_if_lost("proxy-mode");
                }
                proxy.update(cx, |draft, cx| draft.page(narrow, cx))
            })
            .into_any_element();
        }
        let mut parts = Vec::new();
        if let Edit::Enterprise(n) = &self.target {
            parts.push(
                prefs::group(None)
                    .rows([prefs::row("wifi-target".into(), n.ssid.clone()).subtitle(n.security.label()).build(cx)])
                    .build(cx),
            );
        }
        if let Some(step) = self.step {
            parts.push(join::progress(step, reduced, move |window, cx| back(window, cx)));
        } else if let Some(form) = &self.form {
            let weak = cx.weak_entity();
            let act: join::Act = Rc::new(move |submit, window, cx| {
                if submit {
                    let _ = weak.update(cx, |this, cx| this.submit(window, cx));
                } else {
                    back(window, cx);
                }
            });
            parts.push(form.update(cx, |form, cx| form.view(self.error, act, cx)));
        } else if let Some(why) = self.error {
            parts.push(text(why).into_any_element());
            parts.push(
                button("network-reload", "Try Again")
                    .focusable()
                    .on_click(cx.listener(|this, _, _, cx| this.load(cx)))
                    .into_any_element(),
            );
        } else {
            parts.push(text("Loading…").into_any_element());
        }
        prefs::page("network-details".into(), narrow, parts)
    }
}

fn receive(weak: WeakEntity<Details>, events: async_channel::Receiver<Event>) {
    nd::system::spawn(async move { (events.recv().await, events) }, move |(event, events), cx| {
        let _ = weak.update(cx, |this, cx| {
            match event {
                Ok(Event::Step(step)) => this.step = Some(step),
                Ok(Event::Saved(name, path)) => this.made = Some((name, path)),
                Ok(Event::Done(result)) => {
                    this.step = None;
                    this.cancel = None;
                    this.done = result.is_ok();
                    this.error = result.err();
                }
                Err(_) => return,
            }
            if this.step.is_some() {
                receive(cx.weak_entity(), events);
            }
            cx.notify();
        });
    });
}

#[cfg(test)]
#[path = "../../../../crates/dwerg-services/tests/fake/mod.rs"]
mod fake;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "missing controls and fake service calls fail the test")]

    use super::super::sharing::{Fields, Sharing};
    use super::*;
    use async_io::block_on;
    use dwerg_services::hotspot::{self, Hotspot, Protection, Running};
    use fake::{Fake, Joins, NO_SECRETS};
    use nd::test::{TestApp, click};
    use std::time::{Duration, Instant};
    use zbus::connection::Builder;

    struct Screen(Entity<Details>);

    impl Render for Screen {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0.update(cx, |details, cx| details.page(false, true, Rc::new(|_, _| {}), cx))
        }
    }

    fn bus(machine: &Fake) -> Connection {
        block_on(Builder::address(&*machine.address).unwrap().build()).unwrap()
    }

    /// What the form asks for once more, by the profile that the last try has made.
    fn hidden(security: Security, path: Option<OwnedObjectPath>) -> Request {
        let secret = Zeroizing::new("office secret".to_owned());
        let enterprise = security.is_enterprise().then(|| Enterprise {
            network: "Campus".into(),
            identity: "mira".into(),
            anonymous: String::new(),
            method: Method::Peap,
            authority: Authority::Unchecked,
            server: String::new(),
            secret: Some(secret.clone()),
            keeps: Keeps::Keyring,
            hidden: true,
        });
        let password = enterprise.is_none().then_some(secret);
        Request { name: "Campus".into(), security, enterprise, password, path, edit: false }
    }

    fn tries(bus: &Connection, request: Request) -> (Result<(), &'static str>, Option<OwnedObjectPath>) {
        let (send, events) = async_channel::unbounded();
        let (_stop, cancel) = async_channel::bounded(1);
        let result = block_on(request.run(bus, &send, cancel));
        let saved = std::iter::from_fn(|| events.try_recv().ok());
        let mut saved = saved.filter_map(|event| if let Event::Saved(_, path) = event { Some(path) } else { None });
        (result, saved.next())
    }

    fn protocols(machine: &Fake, at: &str) -> Vec<String> {
        let all = machine.profile(at).unwrap();
        Vec::<String>::try_from(all["802-11-wireless-security"]["proto"].try_clone().unwrap()).unwrap()
    }

    #[test]
    fn a_retry_with_an_identity_leaves_a_profile_that_was_changed_since() {
        let machine = Fake::start();
        machine.wifi();
        let bus = bus(&machine);
        let point = machine.network("Campus", 80, 0, false);
        machine.ages(&point, 0x200);
        let far = Err(join::failure(JoinError::OutOfReach));
        let (first, made) = tries(&bus, hidden(Security::Wpa2Eap, None));
        let made = made.unwrap();
        assert_eq!((first, protocols(&machine, made.as_str())), (far, vec!["rsn".to_owned()]));
        // Nobody has changed it.
        assert_eq!(tries(&bus, hidden(Security::Wpa2Eap, Some(made.clone()))), (far, Some(made.clone())));
        assert_eq!(machine.saved().len(), 1);

        machine.protects(made.as_str(), &["wpa", "rsn"]);
        let before = machine.profile(made.as_str());
        let (second, next) = tries(&bus, hidden(Security::Wpa2Eap, Some(made.clone())));
        let next = next.unwrap();
        assert_eq!((second, machine.runs()), (far, None));
        assert!(next != made && protocols(&machine, next.as_str()) == ["rsn"]);
        assert!(machine.profile(made.as_str()) == before && machine.saved().len() == 2);

        machine.secure(&point, 0x200);
        assert_eq!(tries(&bus, hidden(Security::Wpa2Eap, Some(next.clone()))), (Ok(()), Some(next.clone())));
        assert_eq!(machine.runs().as_deref(), Some(next.as_str()));
        assert!(machine.profile(made.as_str()) == before && machine.saved().len() == 2);

        // One that somebody has deleted is made again.
        let gone = OwnedObjectPath::try_from("/org/freedesktop/NetworkManager/Settings/999").unwrap();
        let (third, again) = tries(&bus, hidden(Security::Wpa2Eap, Some(gone.clone())));
        assert!(third.is_ok() && again.is_some_and(|again| again != gone));
    }

    #[test]
    fn a_retry_with_a_password_leaves_a_profile_that_was_changed_since() {
        let machine = Fake::start();
        machine.wifi();
        let bus = bus(&machine);
        let point = machine.network("Campus", 80, 0, false);
        machine.ages(&point, 0x100);
        let saved = machine.saves_with("Campus", "its password");
        machine.protects(&saved, &["rsn"]);
        let far = (Err(join::failure(JoinError::OutOfReach)), None);
        assert_eq!(tries(&bus, hidden(Security::Wpa2Psk, None)), far);
        machine.protects(&saved, &["wpa", "rsn"]);
        let before = machine.profile(&saved);
        assert_eq!(tries(&bus, hidden(Security::Wpa2Psk, None)), far);
        assert!(machine.runs().is_none() && machine.profile(&saved) == before && machine.saved().len() == 1);

        machine.secure(&point, 0x100);
        assert_eq!(tries(&bus, hidden(Security::Wpa2Psk, None)), (Ok(()), None));
        let made = machine.runs().unwrap();
        assert!(made != saved && protocols(&machine, &made) == ["rsn"]);
        assert!(machine.profile(&saved) == before && machine.saved().len() == 2);
    }

    #[nd::test]
    fn hidden_join_failure_retry_and_enterprise_profile_use_the_form(cx: &mut TestApp) {
        let machine = Fake::start();
        machine.wifi();
        let bus = bus(&machine);
        let password = cx.new(|_| TextFieldState::default());
        let details = Details::new(Edit::Hidden, password, cx);
        let view = details.clone();
        let window = cx.open_window_with(WindowOptions::main("wifi"), move |_, cx| {
            cx.new(|cx| {
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                Screen(view)
            })
        });
        cx.run_until_idle();
        let id = window.id();
        let write = |cx: &mut TestApp, field: &str, value: &str| {
            let node = cx.node_with_id(id, field).unwrap().0;
            cx.emit(node, TextChanged { text: value.to_owned().into() });
            cx.run_until_idle();
        };
        let request = |cx: &TestApp| {
            let form = details.read(cx).form.as_ref().unwrap().read(cx);
            assert!(form.valid(cx));
            Request::new(form, &Edit::Hidden, None, None, cx)
        };
        let run = |request: Request| {
            let (send, _events) = async_channel::unbounded();
            let (_stop, cancel) = async_channel::bounded(1);
            block_on(request.run(&bus, &send, cancel))
        };
        write(cx, "wifi-name", "Office");
        write(cx, join::PASSWORD, "wrong password");
        machine.joins(Joins::Fails(NO_SECRETS));
        assert_eq!(run(request(cx)), Err(join::failure(JoinError::WrongPassword)));
        assert!(machine.saved().is_empty());
        write(cx, join::PASSWORD, "right password");
        machine.joins(Joins::Works);
        run(request(cx)).unwrap();
        assert_eq!(machine.saved().len(), 1);
        write(cx, "wifi-name", "Campus");
        let node = cx.node_with_id(id, "wifi-security").unwrap().0;
        cx.emit(node, SelectChanged { index: 2 });
        cx.run_until_idle();
        write(cx, join::IDENTITY, "mira");
        write(cx, "wifi-server", "campus.example.org");
        write(cx, join::PASSWORD, "office secret");
        machine.saves("Campus");
        run(request(cx)).unwrap();
        let profiles = block_on(network::profiles(&bus)).unwrap();
        assert_eq!(profiles.len(), 1);
        assert_eq!(machine.runs().as_deref(), Some(profiles[0].path.as_str()));
        let saved = block_on(network::read(&bus, &profiles[0].path)).unwrap();
        assert!(saved.hidden && saved.method == Method::Peap && saved.authority == Authority::System);
        assert!(saved.identity == "mira" && saved.secret.is_none());
        assert_eq!(profile(&saved).server, "campus.example.org");
        let kept = machine.profile(profiles[0].path.as_str()).unwrap();
        let protocols = kept["802-11-wireless-security"]["proto"].try_clone().unwrap();
        assert_eq!(Vec::<String>::try_from(protocols).unwrap(), ["rsn"], "it was chosen as WPA2");

        machine.network("Campus", 80, 0x200, false);
        let manager = block_on(dwerg_services::machine::network::NetworkManager::connect(&bus, None)).unwrap();
        let now = block_on(manager.snapshot()).unwrap();
        let campus = now.networks.into_iter().find(|n| n.ssid == "Campus").unwrap();
        let path = profiles[0].path.clone();
        write(cx, join::PASSWORD, "");
        let _ = machine.asked();
        details.update(cx, |page, cx| {
            page.target = Edit::Enterprise(Box::new(campus));
            page.saved = Some(Saved { path: path.clone(), value: saved });
            page.make_form(cx);
            cx.notify();
        });
        cx.run_until_idle();
        write(cx, join::IDENTITY, "mira@example.org");
        let page = details.read(cx);
        let form = page.form.as_ref().unwrap().read(cx);
        assert!(form.valid(cx) && form.password.read(cx).text().is_empty());
        let edit = Request::new(form, &page.target, page.saved.as_ref(), None, cx);
        assert!(edit.enterprise.as_ref().unwrap().secret.is_none());
        run(edit).unwrap();
        let changed = block_on(network::read(&bus, &path)).unwrap();
        assert!(changed.hidden && changed.identity == "mira@example.org");
        assert_eq!(block_on(network::profiles(&bus)).unwrap().len(), 1);
        assert!(!machine.asked().iter().any(|call| call.starts_with("join ")));
    }

    #[nd::test]
    fn a_network_that_is_saved_without_an_identity_asks_for_one(cx: &mut TestApp) {
        let machine = Fake::start();
        machine.wifi();
        machine.network("Campus", 80, 0x200, true);
        let bus = bus(&machine);
        let manager = block_on(dwerg_services::machine::network::NetworkManager::connect(&bus, None)).unwrap();
        let campus = block_on(manager.snapshot()).unwrap().networks.remove(0);
        assert!(campus.known && campus.security.is_enterprise());
        let password = cx.new(|_| TextFieldState::default());
        // A page for one that is known would ask the machine's own bus.
        let details = Details::new(Edit::Hidden, password, cx);
        let view = details.clone();
        let window = cx.open_window_with(WindowOptions::main("wifi"), move |_, cx| {
            cx.new(|cx| {
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                Screen(view)
            })
        });
        let id = window.id();
        let read = |cx: &mut TestApp, bus: &Connection| {
            let result = block_on(read(bus, "Campus"));
            details.update(cx, |page, cx| {
                page.target = Edit::Enterprise(Box::new(campus.clone()));
                (page.form, page.saved, page.error) = (None, None, None);
                page.has_read(result, cx);
            });
            cx.run_until_idle();
        };
        read(cx, &bus);
        assert!(cx.node_with_id(id, "network-reload").is_none());
        assert_eq!(cx.focused(id), Some(cx.node_with_id(id, join::IDENTITY).unwrap().0));
        for (field, value) in
            [(join::IDENTITY, "mira"), ("wifi-server", "campus.example.org"), (join::PASSWORD, "office secret")]
        {
            let node = cx.node_with_id(id, field).unwrap().0;
            cx.emit(node, TextChanged { text: value.to_owned().into() });
            cx.run_until_idle();
        }
        let page = details.read(cx);
        let request = Request::new(page.form.as_ref().unwrap().read(cx), &page.target, page.saved.as_ref(), None, cx);
        assert!(!request.edit && request.path.is_none());
        let (send, _events) = async_channel::unbounded();
        let (_stop, cancel) = async_channel::bounded(1);
        block_on(request.run(&bus, &send, cancel)).unwrap();
        let profiles = block_on(network::profiles(&bus)).unwrap();
        assert_eq!(machine.runs().as_deref(), Some(profiles[0].path.as_str()));
        assert_eq!(machine.saved().len(), 2, "the other one stays");

        let closed = self::bus(&machine);
        block_on(closed.clone().close()).unwrap();
        read(cx, &closed);
        assert!(cx.node_with_id(id, "network-reload").is_some());
        assert!(cx.node_with_id(id, join::IDENTITY).is_none());
        assert_eq!(details.read(cx).error, Some("Couldn’t read saved networks."));
    }

    struct HotspotPage(Entity<Sharing>);
    impl Render for HotspotPage {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0.update(cx, |state, cx| state.row(cx))
        }
    }

    #[nd::test]
    fn hotspot_details_focus_the_name_past_an_open_wifi_password(cx: &mut TestApp) {
        struct Networks(Entity<Sharing>);
        impl Render for Networks {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                v_flex()
                    .child(secure_field(join::PASSWORD).label("Wi-Fi Password"))
                    .child(self.0.update(cx, |state, cx| state.row(cx)))
            }
        }
        let machine = Fake::start();
        machine.wifi();
        let connection = bus(&machine);
        let window = cx.open_window_with(WindowOptions::main("network"), move |_, cx| {
            cx.new(|cx| {
                let state = cx.new(|_| Sharing { bus: Some(connection), checked: true, ..Sharing::default() });
                cx.observe(&state, |_, _, cx| cx.notify()).detach();
                Networks(state)
            })
        });
        cx.run_until_idle();
        let id = window.id();
        assert!(cx.focus_id(id, join::PASSWORD));
        click(cx, id, "hotspot-details");
        let deadline = Instant::now() + Duration::from_secs(5);
        while cx.node_with_id(id, "hotspot-name").is_none() {
            assert!(Instant::now() < deadline, "hotspot details did not open");
            nd::system::run_pending(cx);
            cx.run_until_idle();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(cx.focused(id), Some(cx.node_with_id(id, "hotspot-name").unwrap().0));
    }

    #[nd::test]
    fn first_switch_starts_a_hotspot_without_a_second_press(cx: &mut TestApp) {
        let machine = Fake::start();
        machine.wifi();
        machine.wifi_can(0x40);
        let connection = bus(&machine);
        let state = cx.new(|_| Sharing { bus: Some(connection.clone()), checked: true, ..Sharing::default() });
        let window = cx.open_window_with(WindowOptions::main("sharing"), move |_, cx| {
            cx.new(|cx| {
                cx.observe(&state, |_, _, cx| cx.notify()).detach();
                HotspotPage(state)
            })
        });
        cx.run_until_idle();
        click(cx, window.id(), "hotspot");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !machine.asked().iter().any(|call| call == "join Dwerg Hotspot") {
            assert!(Instant::now() < deadline, "the switch did not start sharing");
            nd::system::run_pending(cx);
            cx.run_until_idle();
            std::thread::sleep(Duration::from_millis(10));
        }
        let saved = block_on(hotspot::last(&connection)).unwrap().unwrap();
        assert_eq!(saved.name, "Dwerg");
        assert!(saved.check().is_ok());
    }

    #[nd::test]
    fn hotspot_controls_start_and_stop_networkmanager(cx: &mut TestApp) {
        cx.set_global(nd::components::services::Chrome(Rc::new(super::yes::Yes)));
        let machine = Fake::start();
        machine.wifi();
        machine.wifi_can(0x40);
        let connection = bus(&machine);
        let state = cx.new(|cx| Sharing {
            bus: Some(connection.clone()),
            checked: true,
            fields: Some(Fields::new(
                Some(Hotspot {
                    name: "Studio".into(),
                    password: "blue door".to_owned().into(),
                    protection: Protection::Wpa2,
                }),
                cx,
            )),
            ..Sharing::default()
        });
        let view = state.clone();
        let window = cx.open_window_with(WindowOptions::main("sharing"), move |_, cx| {
            cx.new(|cx| {
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                HotspotPage(view)
            })
        });
        cx.run_until_idle();
        click(cx, window.id(), "hotspot-start");
        cx.run_until_idle();
        let wait = |expected: &str| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if machine.asked().iter().any(|call| call == expected) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("missing {expected}");
        };
        wait("join Dwerg Hotspot");
        assert_eq!(block_on(hotspot::last(&connection)).unwrap().unwrap().name, "Studio");
        state.update(cx, |state, cx| {
            state.pending = false;
            state.running(Some(Running { name: "Studio".into(), interface: "wlan0".into(), clients: Some(2) }), cx);
            cx.notify();
        });
        cx.run_until_idle();
        assert!(nd::test::text(cx, window.id()).contains("2 devices connected"));
        assert!(!nd::test::text(cx, window.id()).contains("blue door"));
        click(cx, window.id(), "hotspot-reveal");
        cx.run_until_idle();
        assert!(nd::test::text(cx, window.id()).contains("blue door"));
        click(cx, window.id(), "hotspot");
        cx.run_until_idle();
        wait("leave Dwerg Hotspot");
    }
}

#[cfg(test)]
mod device_tests;
#[cfg(test)]
#[path = "../../tests/yes/mod.rs"]
mod yes;
