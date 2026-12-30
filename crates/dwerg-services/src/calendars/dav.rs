//! The calendars of a CalDAV account (RFC 4791), of which only what has changed is fetched again.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

use roxmltree::{Document, Node};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::{
    online::Way,
    web::{Answer, Ask, WebError, ask, follow, is_safe},
};

const MOST_BYTES: u64 = 32 * 1024 * 1024;
const MOST_HOPS: usize = 6;
/// How many events are asked for at once.
const BATCH: usize = 50;

const DAV: &str = "DAV:";
const CALDAV: &str = "urn:ietf:params:xml:ns:caldav";
const SERVER: &str = "http://calendarserver.org/ns/";

/// An event as the server has it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Item {
    etag: String,
    pub(super) text: String,
}

/// A calendar as it was the last time.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Calendar {
    /// Changes with anything in it.
    ctag: Option<String>,
    pub(super) items: BTreeMap<String, Item>,
}

/// The calendars of an account, by their addresses.
pub type Calendars = BTreeMap<String, Calendar>;

/// Says where the server sends the account, when that is somewhere that the user can have it.
fn elsewhere(url: &Url) -> WebError {
    if url.scheme() != "https" && !is_safe(url) {
        return WebError::Address;
    }
    let at = url.origin().ascii_serialization();
    WebError::Elsewhere(at.strip_prefix("https://").unwrap_or(&at).to_owned())
}

/// The same address without the dot that can end the name of a host. It is the same host with it.
fn dotless(mut url: Url) -> Url {
    let name = url.domain().and_then(|name| name.strip_suffix('.')).map(str::to_owned);
    if let Some(name) = name {
        url.set_host(Some(&name)).ok();
    }
    url
}

/// A server with who asks it.
struct Server<'a> {
    start: Url,
    login: (&'a str, &'a str),
    way: &'a Way,
}

impl Server<'_> {
    /// Whether the password may go there. The user has given it for one scheme, host and port: whose another one is, no
    /// name can tell.
    fn is_own(&self, url: &Url) -> bool {
        url.origin() == self.start.origin()
    }

    /// Asks and follows for as long as it is the server of the account. Each request with the password goes through here.
    fn ask(&self, url: &Url, method: &str, depth: &str, body: &str) -> Result<(Url, Answer), WebError> {
        let mut url = dotless(url.clone());
        for _ in 0..MOST_HOPS {
            if !self.is_own(&url) {
                return Err(elsewhere(&url));
            }
            if !self.way.is_free() {
                return Err(WebError::Waits);
            }
            let headers = [("Depth", depth), ("Content-Type", "application/xml; charset=utf-8")];
            let answer = ask(&url, Ask { method, headers: &headers, body, login: Some(self.login) }, MOST_BYTES)?;
            match (answer.status, &answer.location) {
                (207, _) => return Ok((url, answer)),
                (300..=399, Some(to)) => url = dotless(follow(&url, to)?),
                (status, _) => return Err(WebError::Status(status)),
            }
        }
        Err(WebError::Answer)
    }

    fn find(&self, url: &Url, depth: &str, wanted: &str) -> Result<(Url, Vec<Response>), WebError> {
        let body = format!(
            r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:" xmlns:c="{CALDAV}" xmlns:s="{SERVER}"><d:prop>{wanted}</d:prop></d:propfind>"#
        );
        let (url, answer) = self.ask(url, "PROPFIND", depth, &body)?;
        let responses = responses(&answer.body, &url)?;
        Ok((url, responses))
    }

    /// Where the user's calendars are listed, or the one calendar that the address is of.
    fn home(&self) -> Result<(Url, bool), WebError> {
        let known = self.start.join("/.well-known/caldav").map_err(|_| WebError::Address)?;
        let places = if self.start.path() == "/" { [known, self.start.clone()] } else { [self.start.clone(), known] };
        let mut failed = WebError::Answer;
        for place in places {
            let error = match self.home_by(&place) {
                Ok(Some(home)) => return Ok(home),
                Ok(None) => continue,
                Err(WebError::Waits) => return Err(WebError::Waits),
                Err(error) => error,
            };
            // The other address would say the same of a wrong password, and could lock the account.
            let is_last = error == WebError::Refused;
            // That the calendars are elsewhere is something that the user can do something about.
            if !matches!(failed, WebError::Elsewhere(_)) {
                failed = error;
            }
            if is_last {
                break;
            }
        }
        Err(failed)
    }

    /// What one address says of it.
    fn home_by(&self, place: &Url) -> Result<Option<(Url, bool)>, WebError> {
        const WANTED: &str = "<d:resourcetype/><d:current-user-principal/><c:calendar-home-set/>";
        let (at, found) = self.find(place, "0", WANTED)?;
        let Some(first) = found.into_iter().next() else { return Ok(None) };
        if first.is_calendar {
            return Ok(Some((at, true)));
        }
        if let Some(home) = first.home {
            return Ok(Some((home, false)));
        }
        let Some(principal) = first.principal else { return Ok(None) };
        let (_, found) = self.find(&principal, "0", "<c:calendar-home-set/>")?;
        Ok(found.into_iter().find_map(|response| response.home).map(|home| (home, false)))
    }

    /// The tag of each event in a calendar.
    fn tags(&self, calendar: &Url) -> Result<BTreeMap<String, String>, WebError> {
        let body = format!(
            r#"<?xml version="1.0" encoding="utf-8"?><c:calendar-query xmlns:d="DAV:" xmlns:c="{CALDAV}"><d:prop><d:getetag/></d:prop><c:filter><c:comp-filter name="VCALENDAR"><c:comp-filter name="VEVENT"/></c:comp-filter></c:filter></c:calendar-query>"#
        );
        let (url, answer) = self.ask(calendar, "REPORT", "1", &body)?;
        let all = responses(&answer.body, &url)?;
        Ok(all.into_iter().filter_map(|one| Some((one.at.to_string(), one.etag?))).collect())
    }

    fn items(&self, calendar: &Url, which: &[&String]) -> Result<Vec<(String, Item)>, WebError> {
        let mut body = format!(
            r#"<?xml version="1.0" encoding="utf-8"?><c:calendar-multiget xmlns:d="DAV:" xmlns:c="{CALDAV}"><d:prop><d:getetag/><c:calendar-data/></d:prop>"#
        );
        for address in which {
            let path = Url::parse(address).map_err(|_| WebError::Answer)?;
            write!(body, "<d:href>{}</d:href>", escaped(path.path())).map_err(|_| WebError::Answer)?;
        }
        body.push_str("</c:calendar-multiget>");
        let (url, answer) = self.ask(calendar, "REPORT", "1", &body)?;
        let item = |one: Response| Some((one.at.to_string(), Item { etag: one.etag?, text: one.data? }));
        Ok(responses(&answer.body, &url)?.into_iter().filter_map(item).collect())
    }

    fn update(&self, at: &Url, ctag: Option<String>, kept: &mut Calendar) -> Result<(), WebError> {
        if ctag.is_some() && ctag == kept.ctag {
            return Ok(());
        }
        let tags = self.tags(at)?;
        let is_changed =
            |(address, etag): &(&String, &String)| kept.items.get(*address).is_none_or(|item| item.etag != **etag);
        let changed: Vec<_> = tags.iter().filter(is_changed).map(|(address, _)| address).collect();
        for some in changed.chunks(BATCH) {
            kept.items.extend(self.items(at, some)?);
        }
        // Only now, so that a sync that fails halfway loses nothing and is done again.
        kept.items.retain(|address, _| tags.contains_key(address));
        kept.ctag = ctag;
        Ok(())
    }
}

/// Brings the calendars of an account up to date, for as long as the way is free. What was read before a failure stays. It
/// blocks.
pub fn sync(address: &str, login: (&str, &str), kept: &mut Calendars, way: &Way) -> Result<(), WebError> {
    let start = dotless(Url::parse(address).map_err(|_| WebError::Address)?);
    let server = Server { start, login, way };
    let (home, is_calendar) = server.home()?;
    let depth = if is_calendar { "0" } else { "1" };
    let wanted = "<d:resourcetype/><s:getctag/><c:supported-calendar-component-set/>";
    let (_, found) = server.find(&home, depth, wanted)?;
    let calendars: Vec<_> = found.into_iter().filter(|one| one.is_calendar && one.has_events).collect();
    let there: BTreeSet<_> = calendars.iter().map(|one| one.at.to_string()).collect();
    // One that is gone can be the same as a new one, at its old address. It stays until each new one can be read.
    let is_moving = kept.keys().any(|address| !there.contains(address));
    let (mut result, mut is_replaced) = (Ok(()), true);
    for one in calendars {
        let address = one.at.to_string();
        let is_new = is_moving && !kept.contains_key(&address);
        let done = server.update(&one.at, one.ctag, kept.entry(address.clone()).or_default());
        if is_new && done.is_err() {
            // A part of it would be there twice.
            kept.remove(&address);
            is_replaced = false;
        }
        result = result.and(done);
    }
    if is_replaced {
        kept.retain(|address, _| there.contains(address));
    }
    result
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

struct Response {
    at: Url,
    is_calendar: bool,
    /// Whether the server says that it can have events in it, or says nothing of that.
    has_events: bool,
    principal: Option<Url>,
    home: Option<Url>,
    ctag: Option<String>,
    etag: Option<String>,
    data: Option<String>,
}

fn responses(xml: &str, base: &Url) -> Result<Vec<Response>, WebError> {
    let document = Document::parse(xml).map_err(|_| WebError::Answer)?;
    let is = |name| move |node: &Node<'_, '_>| node.has_tag_name(name);
    let mut all = Vec::new();
    for response in document.root_element().children().filter(is((DAV, "response"))) {
        let text = |node: Node<'_, '_>| {
            let text: String = node.children().filter_map(|part| part.text()).collect();
            Some(text.trim().to_owned()).filter(|text| !text.is_empty())
        };
        let Some(at) = response.children().find(is((DAV, "href"))).and_then(text) else { continue };
        let at = base.join(&at).map_err(|_| WebError::Answer)?;
        // Those that the server does not have come with another status.
        let good = response.children().filter(is((DAV, "propstat"))).filter(|part| {
            let status = part.children().find(is((DAV, "status"))).and_then(text);
            status.is_none_or(|status| status.split_whitespace().nth(1) == Some("200"))
        });
        let props: Vec<_> = good.flat_map(|part| part.children().filter(is((DAV, "prop")))).collect();
        let prop = |name: (&'static str, &'static str)| {
            props.iter().flat_map(|prop| prop.children()).find(|node| node.has_tag_name(name))
        };
        let link = |name| {
            let href = prop(name)?.children().find(is((DAV, "href"))).and_then(text)?;
            base.join(&href).ok()
        };
        let kinds = prop((CALDAV, "supported-calendar-component-set"));
        all.push(Response {
            is_calendar: prop((DAV, "resourcetype"))
                .is_some_and(|kind| kind.children().any(|kind| kind.has_tag_name((CALDAV, "calendar")))),
            has_events: kinds.is_none_or(|kinds| kinds.children().any(|kind| kind.attribute("name") == Some("VEVENT"))),
            principal: link((DAV, "current-user-principal")),
            home: link((CALDAV, "calendar-home-set")),
            ctag: prop((SERVER, "getctag")).and_then(text),
            etag: prop((DAV, "getetag")).and_then(text),
            data: prop((CALDAV, "calendar-data")).and_then(text),
            at,
        });
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_an_account_is_sent_has_no_path_and_no_credentials() {
        let said = |address: &str| elsewhere(&dotless(Url::parse(address).unwrap()));
        for (address, host) in [
            ("https://p12.example.org/1234/principal/?key=5#part", "p12.example.org"),
            ("https://somebody:word@p12.example.org:443/", "p12.example.org"),
            ("https://p12.example.org:8443/a", "p12.example.org:8443"),
            ("https://p12.example.org./a", "p12.example.org"),
            ("http://[0:0:0:0:0:0:0:1]:5232/a", "http://[::1]:5232"),
            ("http://127.0.0.1:5232/a", "http://127.0.0.1:5232"),
        ] {
            assert_eq!(said(address), WebError::Elsewhere(host.into()));
        }
        for address in ["http://p12.example.org/", "file:///etc/passwd"] {
            assert_eq!(said(address), WebError::Address, "{address}");
        }
    }

    #[test]
    fn a_password_is_for_one_scheme_host_and_port() {
        let way = Way::default();
        let at = |start: &str| Server { start: dotless(Url::parse(start).unwrap()), login: ("", ""), way: &way };
        let server = at("https://dav.first.co.uk/somebody/");
        let is_own = |address: &str| server.is_own(&dotless(Url::parse(address).unwrap()));
        for address in [
            "https://dav.first.co.uk/",
            "https://dav.first.co.uk:443/other/",
            "https://DAV.first.co.uk/a?b",
            "https://dav.first.co.uk./",
        ] {
            assert!(is_own(address), "{address}");
        }
        assert!(at("https://dav.first.co.uk.").is_own(&server.start));
        let six = at("https://[2001:db8::1]/");
        assert!(six.is_own(&Url::parse("https://[2001:0DB8:0:0:0:0:0:1]:443/a").unwrap()));
        assert!(!six.is_own(&Url::parse("https://[2001:db8::2]/").unwrap()));
        for address in [
            "https://dav.second.co.uk/",
            "https://first.co.uk/",
            "https://a.dav.first.co.uk/",
            "https://www.first.co.uk/",
            "https://dav.first.co.uk:8443/",
            "http://dav.first.co.uk/",
            "http://dav.first.co.uk:443/",
            "https://dav.first.co.uk@example.org/",
            "https://192.0.2.1/",
            "file:///dav.first.co.uk/",
        ] {
            assert!(!is_own(address), "{address}");
        }
    }
}
