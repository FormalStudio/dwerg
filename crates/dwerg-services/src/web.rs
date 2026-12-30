//! Requests of the desktop itself to servers that the user or a plugin has named. Each hop is the caller's to allow.

use std::{io::Read, time::Duration};

use base64::{Engine, engine::general_purpose::STANDARD};
use url::{Host, Url};
use zeroize::Zeroizing;

const PATIENCE: Duration = Duration::from_secs(30);

/// Why there is no answer. It never holds a whole address, which can be a secret of its own.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum WebError {
    /// It is not encrypted, or goes to a host that it must not go to.
    #[error("the address is not one to ask")]
    Address,
    /// The account is on another server than the one that the user has given. It has what to give instead, which is no
    /// more than the host, unless the port or the scheme is an unusual one.
    #[error("the server sends the account to another one, and the password is not for that")]
    Elsewhere(String),
    /// Nobody answers there.
    #[error("the server cannot be reached")]
    Unreachable,
    /// The name or the password is wrong.
    #[error("the server does not accept the name or the password")]
    Refused,
    /// The server says that something is wrong.
    #[error("the server answers {0}")]
    Status(u16),
    /// The answer is too long, or not what was asked for.
    #[error("the server's answer cannot be read")]
    Answer,
    /// The way there is not free any more, so it was not asked.
    #[error("the server is asked once that costs nothing")]
    Waits,
}

pub(crate) struct Answer {
    pub status: u16,
    pub etag: Option<String>,
    pub location: Option<String>,
    pub body: String,
}

/// What a request has beside its address.
#[derive(Clone, Copy, Default)]
pub(crate) struct Ask<'a> {
    pub method: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    pub body: &'a str,
    /// A name and a password.
    pub login: Option<(&'a str, &'a str)>,
}

/// Whether it is on this machine.
fn is_here(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(address)) => address.is_loopback(),
        Some(Host::Ipv6(address)) => address.is_loopback(),
        Some(Host::Domain(name)) => name == "localhost",
        None => false,
    }
}

/// Encrypted, or on this machine. Nothing else carries what a calendar has in it.
pub(crate) fn is_safe(url: &Url) -> bool {
    let is_kept = url.scheme() == "https" && url.has_host() || url.scheme() == "http" && is_here(url);
    is_kept && url.username().is_empty() && url.password().is_none()
}

/// Where a redirect goes. What was asked for encrypted is not asked for in any other way after it.
pub(crate) fn follow(from: &Url, to: &str) -> Result<Url, WebError> {
    let to = from.join(to).map_err(|_| WebError::Answer)?;
    if from.scheme() == "https" && to.scheme() != "https" { Err(WebError::Address) } else { Ok(to) }
}

/// Asks once, with no redirect followed. It blocks.
pub(crate) fn ask(url: &Url, ask: Ask<'_>, most: u64) -> Result<Answer, WebError> {
    if !is_safe(url) {
        return Err(WebError::Address);
    }
    // A proxy is another machine: it does not reach a server of this one, and could read what is not encrypted.
    let proxy = if is_here(url) { None } else { ureq::Proxy::try_from_env() };
    let config = ureq::Agent::config_builder()
        .proxy(proxy)
        .max_redirects(0)
        .http_status_as_error(false)
        .allow_non_standard_methods(true)
        .timeout_global(Some(PATIENCE))
        .user_agent("Dwerg")
        .build();
    let agent = ureq::Agent::new_with_config(config);
    let method = if ask.method.is_empty() { "GET" } else { ask.method };
    let mut request = ureq::http::Request::builder().method(method).uri(url.as_str());
    for (name, value) in ask.headers {
        request = request.header(*name, *value);
    }
    if let Some((user, password)) = ask.login {
        let pair = Zeroizing::new(format!("{user}:{password}"));
        let value = Zeroizing::new(format!("Basic {}", STANDARD.encode(pair.as_bytes())));
        request = request.header("Authorization", value.as_str());
    }
    let sent = if ask.body.is_empty() {
        request.body(()).map_err(|_| WebError::Address).map(|request| agent.run(request))?
    } else {
        request.body(ask.body).map_err(|_| WebError::Address).map(|request| agent.run(request))?
    };
    let answer = sent.map_err(|_| WebError::Unreachable)?;
    let header = |name: &str| answer.headers().get(name).and_then(|value| value.to_str().ok()).map(str::to_owned);
    let (status, etag, location) = (answer.status().as_u16(), header("etag"), header("location"));
    let mut body = Vec::new();
    answer.into_body().into_reader().take(most + 1).read_to_end(&mut body).map_err(|_| WebError::Unreachable)?;
    if body.len() as u64 > most {
        return Err(WebError::Answer);
    }
    let body = String::from_utf8(body).map_err(|_| WebError::Answer)?;
    match status {
        401 | 403 => Err(WebError::Refused),
        200..=399 => Ok(Answer { status, etag, location, body }),
        _ => Err(WebError::Status(status)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_redirect_leaves_the_encryption() {
        let from = Url::parse("https://example.org/a/b.ics").unwrap();
        for to in [
            "http://example.org/a/b.ics",
            "http://127.0.0.1/b.ics",
            "http://localhost:8080/b.ics",
            "ftp://example.org/",
        ] {
            assert_eq!(follow(&from, to), Err(WebError::Address), "{to}");
        }
        assert_eq!(follow(&from, "c.ics").unwrap().as_str(), "https://example.org/a/c.ics");
        assert_eq!(follow(&from, "//example.com/c.ics").unwrap().as_str(), "https://example.com/c.ics");
        let own = Url::parse("http://127.0.0.1:8080/").unwrap();
        assert_eq!(follow(&own, "https://example.org/").unwrap().as_str(), "https://example.org/");
    }
}
