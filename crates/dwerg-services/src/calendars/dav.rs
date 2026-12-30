//! The calendars of a CalDAV account (RFC 4791), of which only what has changed is fetched again.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

use roxmltree::{Document, Node};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::web::{Answer, Ask, WebError, ask};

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

/// A server with who asks it.
struct Server<'a> {
    start: Url,
    login: (&'a str, &'a str),
}

/// The part of a host's name that has one owner, as far as that can be told by its last two parts.
fn owner(url: &Url) -> Option<String> {
    let host = url.host_str()?;
    if !matches!(url.host()?, url::Host::Domain(_)) {
        return Some(host.to_owned());
    }
    let mut parts: Vec<_> = host.rsplit('.').take(2).collect();
    parts.reverse();
    Some(parts.join("."))
}

impl Server<'_> {
    /// Asks and follows, where the password may go: to servers of the same owner, and never from encrypted to not.
    fn ask(&self, url: &Url, method: &str, depth: &str, body: &str) -> Result<(Url, Answer), WebError> {
        let mut url = url.clone();
        for _ in 0..MOST_HOPS {
            let is_own = owner(&url).is_some() && owner(&url) == owner(&self.start);
            if !is_own || self.start.scheme() == "https" && url.scheme() != "https" {
                return Err(WebError::Address);
            }
            let headers = [("Depth", depth), ("Content-Type", "application/xml; charset=utf-8")];
            let answer = ask(&url, Ask { method, headers: &headers, body, login: Some(self.login) }, MOST_BYTES)?;
            match (answer.status, &answer.location) {
                (207, _) => return Ok((url, answer)),
                (300..=399, Some(to)) => url = url.join(to).map_err(|_| WebError::Answer)?,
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
        const WANTED: &str = "<d:resourcetype/><d:current-user-principal/><c:calendar-home-set/>";
        let known = self.start.join("/.well-known/caldav").map_err(|_| WebError::Address)?;
        let places = if self.start.path() == "/" { [known, self.start.clone()] } else { [self.start.clone(), known] };
        let mut failed = WebError::Answer;
        for place in places {
            let (at, found) = match self.find(&place, "0", WANTED) {
                Ok(found) => found,
                // The other address would say the same of a wrong password, and could lock the account.
                Err(WebError::Refused) => return Err(WebError::Refused),
                Err(error) => {
                    failed = error;
                    continue;
                }
            };
            let Some(first) = found.into_iter().next() else { continue };
            if first.is_calendar {
                return Ok((at, true));
            }
            if let Some(home) = first.home {
                return Ok((home, false));
            }
            let Some(principal) = first.principal else { continue };
            let (_, found) = self.find(&principal, "0", "<c:calendar-home-set/>")?;
            if let Some(home) = found.into_iter().find_map(|response| response.home) {
                return Ok((home, false));
            }
        }
        Err(failed)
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
        kept.items.retain(|address, _| tags.contains_key(address));
        let is_changed =
            |(address, etag): &(&String, &String)| kept.items.get(*address).is_none_or(|item| item.etag != **etag);
        let changed: Vec<_> = tags.iter().filter(is_changed).map(|(address, _)| address).collect();
        for some in changed.chunks(BATCH) {
            kept.items.extend(self.items(at, some)?);
        }
        // Only now, so that a sync that fails halfway is done again.
        kept.ctag = ctag;
        Ok(())
    }
}

/// Brings the calendars of an account up to date. What was read before a failure stays. It blocks.
pub fn sync(address: &str, login: (&str, &str), kept: &mut Calendars) -> Result<(), WebError> {
    let start = Url::parse(address).map_err(|_| WebError::Address)?;
    let server = Server { start, login };
    let (home, is_calendar) = server.home()?;
    let depth = if is_calendar { "0" } else { "1" };
    let wanted = "<d:resourcetype/><s:getctag/><c:supported-calendar-component-set/>";
    let (_, found) = server.find(&home, depth, wanted)?;
    let calendars: Vec<_> = found.into_iter().filter(|one| one.is_calendar && one.has_events).collect();
    let there: BTreeSet<_> = calendars.iter().map(|one| one.at.to_string()).collect();
    kept.retain(|address, _| there.contains(address));
    let mut result = Ok(());
    for one in calendars {
        let done = server.update(&one.at, one.ctag, kept.entry(one.at.to_string()).or_default());
        result = result.and(done);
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
