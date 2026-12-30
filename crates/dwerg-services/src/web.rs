//! Requests of the desktop itself to servers that the user or a plugin has named. Each hop is the caller's to allow.

use std::{io::Read, time::Duration};

use base64::{Engine, engine::general_purpose::STANDARD};
use url::{Host, Url};
use zeroize::Zeroizing;

const PATIENCE: Duration = Duration::from_secs(30);

/// Why there is no answer. It never holds an address, which can be a secret of its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum WebError {
    /// It is not encrypted, or goes to a host that it must not go to.
    #[error("the address is not one to ask")]
    Address,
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

/// Encrypted, or on this machine. Nothing else carries what a calendar has in it.
pub(crate) fn is_safe(url: &Url) -> bool {
    let own = match url.host() {
        Some(Host::Ipv4(address)) => address.is_loopback(),
        Some(Host::Ipv6(address)) => address.is_loopback(),
        Some(Host::Domain(name)) => name == "localhost",
        None => return false,
    };
    url.username().is_empty() && url.password().is_none() && (url.scheme() == "https" || own && url.scheme() == "http")
}

/// Asks once, with no redirect followed. It blocks.
pub(crate) fn ask(url: &Url, ask: Ask<'_>, most: u64) -> Result<Answer, WebError> {
    if !is_safe(url) {
        return Err(WebError::Address);
    }
    let config = ureq::Agent::config_builder()
        .proxy(ureq::Proxy::try_from_env())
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
