//! The printers that say on the network, or over USB through `ipp-usb`, that they are there. Avahi hears them.

use std::collections::{BTreeMap, BTreeSet};

use zbus::{Connection, MatchRule, Message, message::Type};

use super::{Error, ipp_socket::escape};
use crate::bus::{self, Inbox};

const AVAHI: &str = "org.freedesktop.Avahi";
const SERVER: &str = "org.freedesktop.Avahi.Server";

/// Any network card, or any version of the addresses.
const ANY: i32 = -1;
/// This machine says it itself.
const LOCAL: u32 = 8;

/// The kinds of services. The first one is encrypted, and wins.
const KINDS: [&str; 2] = ["_ipps._tcp", "_ipp._tcp"];

/// What a printer takes that needs no driver.
const DRIVERLESS: [&str; 3] = ["image/urf", "image/pwg-raster", "application/pclm"];

/// A printer that can be added.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Found {
    /// What it calls itself.
    pub name: String,
    /// Its make and model, when it says them.
    pub model: String,
    /// Where it is, when somebody has told it.
    pub place: String,
    /// Where CUPS reaches it.
    pub uri: String,
    /// What it is known by when its name changes.
    pub(super) uuid: Option<String>,
}

impl Found {
    /// One that is not heard of, by the address that the user has written: a name, a number or a whole address. Nothing when
    /// it can be none.
    pub fn at(address: &str) -> Option<Self> {
        let address = address.trim();
        let (scheme, rest) = address.split_once("://").unwrap_or(("ipp", address));
        let scheme = match scheme {
            "ipp" | "http" => "ipp",
            "ipps" | "https" => "ipps",
            _ => return None,
        };
        let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
        let has_sign = |sign: char| sign.is_whitespace() || sign.is_control() || "@?#\"<>\\%".contains(sign);
        if host.is_empty() || address.contains(has_sign) {
            return None;
        }
        let path = if path.is_empty() { "ipp/print" } else { path };
        let name = host.strip_prefix('[').and_then(|host| host.split(']').next());
        let name = name.unwrap_or_else(|| host.split(':').next().unwrap_or(host)).to_owned();
        let uri = format!("{scheme}://{host}/{path}");
        Some(Self { name, model: String::new(), place: String::new(), uri, uuid: None })
    }

    /// Whether CUPS has it already, by the address of one of its printers.
    pub(super) fn is_at(&self, uri: &str) -> bool {
        fn service(uri: &str) -> Option<(&str, &str)> {
            let host = uri.split_once("://")?.1.split('/').next()?;
            host.rsplit_once("._ipp._tcp.").or_else(|| host.rsplit_once("._ipps._tcp."))
        }
        let same_service = service(uri)
            .zip(service(&self.uri))
            .is_some_and(|((a, domain), (b, other))| a.eq_ignore_ascii_case(b) && domain.eq_ignore_ascii_case(other));
        let uuid = uri.split_once('?').and_then(|(_, query)| {
            url::form_urlencoded::parse(query.as_bytes()).find(|(key, _)| key.eq_ignore_ascii_case("uuid"))
        });
        self.uri.eq_ignore_ascii_case(uri)
            || same_service
            || self.uuid.as_ref().zip(uuid).is_some_and(|(a, (_, b))| a.eq_ignore_ascii_case(&b))
    }

    fn read(name: &str, kind: &str, domain: &str, text: &[Vec<u8>], flags: u32) -> Option<Self> {
        let value = |key: &str| {
            text.iter().find_map(|entry| {
                let entry = String::from_utf8_lossy(entry);
                let (name, value) = entry.split_once('=')?;
                name.eq_ignore_ascii_case(key).then(|| value.trim().to_owned()).filter(|value| !value.is_empty())
            })
        };
        // A printer of this machine's own CUPS, which it shares. One on USB is local too, and does not have this.
        if flags & LOCAL != 0 && value("printer-type").is_some() {
            return None;
        }
        let takes = value("pdl").unwrap_or_default().to_ascii_lowercase();
        if !takes.split(',').any(|kind| DRIVERLESS.contains(&kind.trim())) {
            return None;
        }
        let uuid = value("UUID");
        let uri = format!("dnssd://{}.{kind}.{domain}/", escape(name));
        Some(Self {
            name: name.to_owned(),
            model: value("ty").unwrap_or_default(),
            place: value("note").unwrap_or_default(),
            uri: uuid.iter().fold(uri, |uri, uuid| format!("{uri}?uuid={}", escape(uuid))),
            uuid,
        })
    }
}

type Service = (String, String, String);

/// What is heard of, which comes once for each card and version of the addresses.
#[derive(Default)]
struct Heard {
    where_heard: BTreeMap<Service, BTreeSet<(i32, i32)>>,
    printers: BTreeMap<Service, Found>,
}

impl Heard {
    /// Each printer once.
    fn all(&self) -> Vec<Found> {
        let mut all: Vec<Found> = Vec::new();
        for kind in KINDS {
            let of_kind = self.printers.iter().filter(|((_, of, _), _)| of == kind).map(|(_, found)| found);
            for found in of_kind {
                if !all.iter().any(|other| other.is_at(&found.uri) || found.is_at(&other.uri)) {
                    all.push(found.clone());
                }
            }
        }
        all.sort_by_key(|found| found.name.to_lowercase());
        all
    }
}

/// Where a service is heard: a card and a version of the addresses.
type Place = (Service, (i32, i32));

/// Places and services that wait. Anybody on the network can say that there are more.
const MAX_WAITING: usize = 1024;
/// A name has 63 bytes on the network, and Avahi writes four for one that is no letter.
const LONGEST: usize = 255;

/// What Avahi says, each place and each service with the last of it.
#[derive(Default)]
struct Waiting {
    places: BTreeMap<Place, bool>,
    found: BTreeMap<Service, Found>,
    /// What was there from before has been told.
    is_all: bool,
    is_missed: bool,
}

enum News {
    Place(Place, bool),
    Found(Service, Found),
    All,
    /// There was no room for something.
    Missed,
}

impl Inbox for Waiting {
    fn put(&mut self, message: &Message) {
        let (header, body) = (message.header(), message.body());
        let names = |name: &str, kind: &str, domain: &str| {
            name.len() <= LONGEST && domain.len() <= LONGEST && KINDS.contains(&kind)
        };
        let member = header.member().map(|member| member.as_str()).unwrap_or_default();
        match (header.interface().map(|interface| interface.as_str()), member) {
            (Some("org.freedesktop.Avahi.ServiceBrowser"), "ItemNew" | "ItemRemove") => {
                let read = body.deserialize::<(i32, i32, String, String, String, u32)>();
                let Ok((card, version, name, kind, domain, _)) = read else { return };
                if !names(&name, &kind, &domain) {
                    return;
                }
                let place = ((name, kind, domain), (card, version));
                if self.places.len() == MAX_WAITING && !self.places.contains_key(&place) {
                    self.is_missed = true;
                    return;
                }
                self.places.insert(place, member == "ItemNew");
            }
            (Some("org.freedesktop.Avahi.ServiceResolver"), "Found") => {
                #[allow(clippy::type_complexity, reason = "it is what Avahi says")]
                let read = body
                    .deserialize::<(i32, i32, String, String, String, String, i32, String, u16, Vec<Vec<u8>>, u32)>();
                let Ok((_, _, name, kind, domain, _, _, _, _, text, flags)) = read else { return };
                // An entry of the text has a byte for its length.
                if !names(&name, &kind, &domain) || text.iter().any(|entry| entry.len() > LONGEST) {
                    return;
                }
                let Some(found) = Found::read(&name, &kind, &domain, &text, flags) else { return };
                let service = (name, kind, domain);
                if self.found.len() == MAX_WAITING && !self.found.contains_key(&service) {
                    self.is_missed = true;
                    return;
                }
                self.found.insert(service, found);
            }
            (Some("org.freedesktop.Avahi.ServiceBrowser"), "AllForNow") => self.is_all = true,
            _ => {}
        }
    }
}

impl Waiting {
    /// Places come first: a service is only found once somebody has asked for it, and one that is gone is not.
    fn take(&mut self) -> Option<News> {
        if self.is_missed {
            return Some(News::Missed);
        }
        let place = self.places.pop_first().map(|(place, present)| News::Place(place, present));
        let found = || self.found.pop_first().map(|(service, found)| News::Found(service, found));
        place.or_else(found).or_else(|| std::mem::take(&mut self.is_all).then_some(News::All))
    }
}

/// Tells of the printers in reach now and each time that they are others, until it is dropped.
pub(super) async fn follow(system: &Connection, mut hear: impl FnMut(Vec<Found>)) -> Result<(), Error> {
    bus::start(system, AVAHI).await;
    // Avahi begins to tell before it has answered.
    let rule = MatchRule::builder().msg_type(Type::Signal).sender(AVAHI)?.build();
    let mut signals = bus::hear_from(system, AVAHI, [rule], Waiting::default()).await?;
    for kind in KINDS {
        let what = &(ANY, ANY, kind, "", 0_u32);
        let made = system.call_method(Some(AVAHI), "/", Some(SERVER), "ServiceBrowserNew", what).await;
        made.map_err(|error| match error {
            zbus::Error::MethodError(..) => Error::Missing,
            error => error.into(),
        })?;
    }
    let (mut heard, mut told) = (Heard::default(), None);
    while let Some(news) = signals.next_of(Waiting::take).await {
        match news {
            News::Place((service, place), true) => {
                let is_first = {
                    let places = heard.where_heard.entry(service.clone()).or_default();
                    places.insert(place) && places.len() == 1
                };
                if is_first {
                    // It tells again when the printer changes what it says.
                    let what = &(place.0, place.1, service.0, service.1, service.2, ANY, 0_u32);
                    let resolver = system.call_method(Some(AVAHI), "/", Some(SERVER), "ServiceResolverNew", what);
                    if let Err(error) = resolver.await {
                        tracing::debug!("nobody says what a printer is: {}", bus::name_of(&error));
                    }
                }
                continue;
            }
            News::Place((service, place), false) => {
                let is_gone = heard.where_heard.get_mut(&service).is_none_or(|places| {
                    places.remove(&place);
                    places.is_empty()
                });
                if is_gone {
                    heard.where_heard.remove(&service);
                    heard.printers.remove(&service);
                }
            }
            News::Found(service, found) => {
                if !heard.where_heard.contains_key(&service) {
                    continue;
                }
                heard.printers.insert(service, found);
            }
            News::All if told.is_none() => {}
            News::All => continue,
            News::Missed => {
                tracing::warn!("printers are not looked for any more: the network says that there are too many");
                return Err(Error::Failed("the network says that there are too many printers".into()));
            }
        }
        let all = heard.all();
        if told.as_ref() != Some(&all) {
            told = Some(all.clone());
            hear(all);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(of: &[&str]) -> Vec<Vec<u8>> {
        of.iter().map(|it| it.as_bytes().to_vec()).collect()
    }

    #[test]
    fn a_network_with_many_services_holds_up_no_answer() {
        let body = (2, 0, "Hall", "_ipp._tcp", "local", 0_u32);
        let signal = ["/", "org.freedesktop.Avahi.ServiceBrowser", "ItemRemove"];
        let answers = |call: &Message| {
            crate::bus::tests::answer(call, &zbus::zvariant::ObjectPath::from_static_str_unchecked("/browser"))
        };
        crate::bus::tests::flooded(AVAHI, signal, &body, answers, async |bus| {
            let (tells, told) = async_channel::unbounded();
            let follows = follow(bus, |all| _ = tells.try_send(all.len()));
            let ends = async { follows.await.ok().and(None) };
            assert_eq!(futures_lite::future::or(ends, async { told.recv().await.ok() }).await, Some(0));
        });
    }

    #[test]
    fn a_service_that_comes_and_goes_waits_once_and_too_many_are_an_error() {
        let mut all = Waiting::default();
        let mut put = |member: &str, name: &str, kind: &str| {
            let of = ["/", "org.freedesktop.Avahi.ServiceBrowser", member];
            all.put(&crate::bus::tests::signal(":1.1", of, &(2, 0, name, kind, "local", 0_u32)));
        };
        for _ in 0..5000 {
            put("ItemNew", "Hall", KINDS[0]);
            put("ItemRemove", "Hall", KINDS[0]);
        }
        put("ItemNew", "Music", "_raop._tcp");
        put("ItemNew", &"x".repeat(LONGEST + 1), KINDS[0]);
        assert!(matches!(all.take(), Some(News::Place(((name, _, _), (2, 0)), false)) if name == "Hall"));
        assert!(all.take().is_none());
        let mut put = |name: &str| {
            let of = ["/", "org.freedesktop.Avahi.ServiceBrowser", "ItemNew"];
            all.put(&crate::bus::tests::signal(":1.1", of, &(2, 0, name, KINDS[0], "local", 0_u32)));
        };
        for n in 0..5000 {
            put(&n.to_string());
        }
        assert_eq!(all.places.len(), MAX_WAITING);
        assert!(matches!(all.take(), Some(News::Missed)));
    }

    #[test]
    fn equal_service_names_in_different_domains_are_distinct() {
        let mut waiting = Waiting::default();
        for domain in ["local", "office.example"] {
            let browser = ["/", "org.freedesktop.Avahi.ServiceBrowser", "ItemNew"];
            let body = (2, 0, "Hall", KINDS[0], domain, 0_u32);
            waiting.put(&crate::bus::tests::signal(":1.1", browser, &body));
            let resolver = ["/", "org.freedesktop.Avahi.ServiceResolver", "Found"];
            let txt = text(&["pdl=image/urf"]);
            let body = (2, 0, "Hall", KINDS[0], domain, "host", 0, "address", 631_u16, txt, 0_u32);
            waiting.put(&crate::bus::tests::signal(":1.1", resolver, &body));
        }
        assert_eq!(waiting.places.len(), 2);
        let heard = Heard { printers: waiting.found, ..Default::default() };
        assert_eq!(heard.all().len(), 2);
    }

    #[test]
    fn only_printers_that_need_no_driver_are_found_and_not_ones_own() {
        let read = |of: &[&str], flags| Found::read("Brother HL (2)", "_ipps._tcp", "local", &text(of), flags);
        let all = ["ty=Brother HL-L2350DW", "note=Hall", "pdl=application/octet-stream,image/urf", "UUID=aa-BB"];
        let found = read(&all, 0).unwrap();
        assert_eq!((&*found.model, &*found.place), ("Brother HL-L2350DW", "Hall"));
        assert_eq!(found.uri, "dnssd://Brother%20HL%20%282%29._ipps._tcp.local/?uuid=aa-BB");
        assert!(read(&["pdl=application/postscript"], 0).is_none());
        assert!(read(&["pdl=image/urf", "printer-type=0x80"], LOCAL).is_none(), "its own CUPS has it");
        assert!(read(&["pdl=image/urf"], LOCAL).is_some(), "it is on USB");
        for uri in [
            "ipps://Brother%20HL%20%282%29._ipps._tcp.local/",
            "dnssd://brother%20hl%20%282%29._ipp._tcp.local/?uuid=other",
            "ipp://192.168.1.4/ipp/print?uuid=AA-bb",
        ] {
            assert!(found.is_at(uri), "{uri}");
        }
        assert!(!found.is_at("ipp://192.168.1.4/ipp/print"));
    }

    #[test]
    fn an_address_is_made_whole_or_refused() {
        let uri = |address: &str| Found::at(address).map(|found| (found.name, found.uri));
        let is = |name: &str, uri: &str| Some((name.to_owned(), uri.to_owned()));
        assert_eq!(uri(" 192.168.1.4 "), is("192.168.1.4", "ipp://192.168.1.4/ipp/print"));
        assert_eq!(uri("printer.local:8631"), is("printer.local", "ipp://printer.local:8631/ipp/print"));
        assert_eq!(uri("https://hall/printers/a"), is("hall", "ipps://hall/printers/a"));
        assert_eq!(uri("[fe80::1]:631"), is("fe80::1", "ipp://[fe80::1]:631/ipp/print"));
        for wrong in ["", "ipp://", "socket://a", "a b", "me@host", "file:///etc/passwd", "a\nb"] {
            assert_eq!(uri(wrong), None, "{wrong:?}");
        }
    }
}
