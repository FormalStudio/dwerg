//! The printers that say on the network, or over USB through `ipp-usb`, that they are there. Avahi hears them.

use std::collections::{BTreeMap, BTreeSet};

use futures_lite::StreamExt;
use zbus::{Connection, MatchRule, MessageStream, message::Type};

use super::{Error, ipp_socket::escape};
use crate::bus;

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
        let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
        let name =
            |uri: &str| uri.split_once("://").and_then(|(_, rest)| rest.split_once("._ipp")).map(|it| it.0.to_owned());
        same(uri, &self.uri)
            || self.uuid.as_ref().is_some_and(|uuid| uri.to_ascii_lowercase().contains(&uuid.to_ascii_lowercase()))
            || name(uri).zip(name(&self.uri)).is_some_and(|(a, b)| same(&a, &b))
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

type Service = (String, String);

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
            let of_kind = self.printers.iter().filter(|((_, of), _)| of == kind).map(|(_, found)| found);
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

/// Tells of the printers in reach now and each time that they are others, until it is dropped.
pub(super) async fn follow(system: &Connection, mut hear: impl FnMut(Vec<Found>)) -> Result<(), Error> {
    bus::start(system, AVAHI).await;
    // Avahi begins to tell before it has answered.
    let rule = MatchRule::builder().msg_type(Type::Signal).sender(AVAHI)?.build();
    let mut signals = MessageStream::for_match_rule(rule, system, None).await?;
    for kind in KINDS {
        let what = &(ANY, ANY, kind, "", 0_u32);
        let made = system.call_method(Some(AVAHI), "/", Some(SERVER), "ServiceBrowserNew", what).await;
        made.map_err(|error| match error {
            zbus::Error::MethodError(..) => Error::Missing,
            error => error.into(),
        })?;
    }
    let (mut heard, mut told) = (Heard::default(), None);
    while let Some(signal) = signals.next().await {
        let signal = signal?;
        let (header, body) = (signal.header(), signal.body());
        let member = header.member().map(|member| member.as_str().to_owned()).unwrap_or_default();
        match (header.interface().map(|interface| interface.as_str()), &*member) {
            (Some("org.freedesktop.Avahi.ServiceBrowser"), "ItemNew") => {
                let (card, version, name, kind, domain, _flags): (i32, i32, String, String, String, u32) =
                    body.deserialize()?;
                let is_first = {
                    let places = heard.where_heard.entry((name.clone(), kind.clone())).or_default();
                    places.insert((card, version)) && places.len() == 1
                };
                if is_first {
                    // It tells again when the printer changes what it says.
                    let what = &(card, version, name, kind, domain, ANY, 0_u32);
                    let resolver = system.call_method(Some(AVAHI), "/", Some(SERVER), "ServiceResolverNew", what);
                    if let Err(error) = resolver.await {
                        tracing::debug!("nobody says what a printer is: {}", bus::name_of(&error));
                    }
                }
                continue;
            }
            (Some("org.freedesktop.Avahi.ServiceBrowser"), "ItemRemove") => {
                let (card, version, name, kind, _, _): (i32, i32, String, String, String, u32) = body.deserialize()?;
                let service = (name, kind);
                let is_gone = heard.where_heard.get_mut(&service).is_none_or(|places| {
                    places.remove(&(card, version));
                    places.is_empty()
                });
                if is_gone {
                    heard.where_heard.remove(&service);
                    heard.printers.remove(&service);
                }
            }
            (Some("org.freedesktop.Avahi.ServiceResolver"), "Found") => {
                #[allow(clippy::type_complexity, reason = "it is what Avahi says")]
                let (_, _, name, kind, domain, _, _, _, _, text, flags): (
                    i32,
                    i32,
                    String,
                    String,
                    String,
                    String,
                    i32,
                    String,
                    u16,
                    Vec<Vec<u8>>,
                    u32,
                ) = body.deserialize()?;
                match Found::read(&name, &kind, &domain, &text, flags) {
                    Some(found) if heard.where_heard.contains_key(&(name.clone(), kind.clone())) => {
                        heard.printers.insert((name, kind), found);
                    }
                    _ => continue,
                }
            }
            // What was there from before has been told.
            (_, "AllForNow") if told.is_none() => {}
            _ => continue,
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
