//! IPP over the socket of CUPS. The kernel tells CUPS there who asks, so whoever may change printers gives no password.

use std::{
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    path::Path,
    time::Duration,
};

use ipp::{
    attribute::{IppAttribute, IppAttributeGroup},
    model::{DelimiterTag, IppVersion, Operation, StatusCode},
    parser::{IppParseError, IppParser},
    reader::IppReader,
    request::IppRequestResponse,
    value::IppValue,
};

use super::Error;

/// How long CUPS may take. It asks a printer that is added what it can do, and some of them have to wake up first.
const PATIENCE: Duration = Duration::from_secs(120);

/// The operations that the crate has no name for.
pub(super) const CREATE_SUBSCRIPTIONS: i16 = 0x16;
pub(super) const GET_SUBSCRIPTIONS: i16 = 0x19;
pub(super) const RENEW_SUBSCRIPTION: i16 = 0x1a;
pub(super) const CANCEL_SUBSCRIPTION: i16 = 0x1b;

/// Something to ask CUPS.
pub(super) struct Request {
    /// CUPS has rules for who may do something by where it is asked for.
    path: String,
    message: Result<IppRequestResponse, IppParseError>,
    document: Vec<u8>,
}

impl Request {
    pub(super) fn new(what: Operation, path: impl Into<String>) -> Self {
        Self::of(what as i16, path)
    }

    pub(super) fn of(what: i16, path: impl Into<String>) -> Self {
        let message = IppRequestResponse::new(IppVersion::v2_0(), Operation::GetPrinterAttributes, None);
        let message = message.map(|mut message| {
            message.header_mut().operation_or_status = what;
            message
        });
        Self { path: path.into(), message, document: Vec::new() }
    }

    /// Adds an attribute to a group.
    pub(super) fn to(mut self, group: DelimiterTag, name: &str, value: Result<IppValue, IppParseError>) -> Self {
        self.message = self.message.and_then(|mut message| {
            message.attributes_mut().add(group, IppAttribute::with_name(name, value?)?);
            Ok(message)
        });
        self
    }

    /// Adds one that says what is asked.
    pub(super) fn with(self, name: &str, value: Result<IppValue, IppParseError>) -> Self {
        self.to(DelimiterTag::OperationAttributes, name, value)
    }

    /// Says which printer it is about.
    pub(super) fn printer(self, name: &str) -> Self {
        self.with("printer-uri", IppValue::new_uri(printer_uri(name)))
    }

    /// Asks for these and nothing else of each thing.
    pub(super) fn wanting(self, names: &[&str]) -> Self {
        self.with("requested-attributes", keywords(names))
    }

    pub(super) fn document(mut self, document: Vec<u8>) -> Self {
        self.document = document;
        self
    }

    /// Asks, and waits for the answer.
    pub(super) fn send(self, socket: &Path, user: &str) -> Result<IppRequestResponse, Error> {
        let path = self.path.clone();
        let named = self.with("requesting-user-name", IppValue::new_name_without_language(user));
        let mut body = named.message.map_err(said)?.to_bytes().to_vec();
        let printing = !named.document.is_empty();
        body.extend(named.document);
        let answer = post(socket, user, &path, &body).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => Error::Missing,
            _ => Error::Failed(error.to_string()),
        })?;
        let lost = || if printing { Error::NoReply } else { said("no answer") };
        let begin = answer.windows(4).position(|end| end == b"\r\n\r\n").ok_or_else(lost)?;
        let head = String::from_utf8_lossy(&answer[..begin]);
        match head.split_whitespace().nth(1) {
            Some("200") => {}
            Some("401" | "403") => return Err(Error::Refused),
            _ => return Err(said(head.lines().next().unwrap_or_default())),
        }
        let reader = IppReader::new(io::Cursor::new(answer[begin + 4..].to_vec()));
        let answer =
            IppParser::new(reader).parse().map_err(|error| if printing { Error::NoReply } else { said(error) })?;
        let status = answer.header().status_code();
        match status {
            _ if status.is_success() => Ok(answer),
            StatusCode::ClientErrorForbidden
            | StatusCode::ClientErrorNotAuthenticated
            | StatusCode::ClientErrorNotAuthorized => Err(Error::Refused),
            StatusCode::ClientErrorNotFound => Err(Error::Gone),
            _ => {
                let words = answer.attributes().first_of(DelimiterTag::OperationAttributes);
                let words = words.and_then(|group| text(group, "status-message"));
                Err(Error::Failed(words.unwrap_or_else(|| format!("{status:?}"))))
            }
        }
    }
}

fn said(what: impl ToString) -> Error {
    Error::Failed(what.to_string())
}

/// Version 1.0 has the answer end with the connection, and not in parts.
fn post(socket: &Path, user: &str, path: &str, body: &[u8]) -> io::Result<Vec<u8>> {
    let mut stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    let length = body.len();
    let head = format!(
        "POST {path} HTTP/1.0\r\nHost: localhost\r\nAuthorization: PeerCred {user}\r\nContent-Type: application/ipp\r\n\
         Content-Length: {length}\r\nConnection: close\r\n\r\n"
    );
    // One that is refused is answered before all of it was read.
    let written = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(body));
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer);
    if answer.is_empty() {
        written?;
    }
    Ok(answer)
}

pub(super) fn keywords(words: &[&str]) -> Result<IppValue, IppParseError> {
    words.iter().map(|word| IppValue::new_keyword(*word)).collect::<Result<_, _>>().map(IppValue::Array)
}

/// The printer's name in an address, which it is not checked for here: CUPS has names with letters of any language.
pub(super) fn printer_uri(name: &str) -> String {
    format!("ipp://localhost{}", path_of(name))
}

pub(super) fn path_of(name: &str) -> String {
    format!("/printers/{}", escape(name))
}

/// What can not be in an address, in hexadecimal digits.
pub(super) fn escape(text: &str) -> String {
    let mut escaped = String::new();
    for byte in text.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => escaped.push(byte.into()),
            _ => escaped.push_str(&format!("%{byte:02X}")),
        }
    }
    escaped
}

/// The words of a value, without the language that some of them have.
fn words(value: &IppValue) -> Option<String> {
    match value {
        IppValue::TextWithLanguage { text, .. } => Some(text.to_string()),
        IppValue::NameWithLanguage { name, .. } => Some(name.to_string()),
        IppValue::NoValue | IppValue::Other { .. } | IppValue::NonUtf8 { .. } => None,
        IppValue::OctetString(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
        value => Some(value.to_string()),
    }
}

/// All values of an attribute, as text.
pub(super) fn texts(group: &IppAttributeGroup, name: &str) -> Vec<String> {
    let values = group.get(name).map(|attribute| attribute.value().into_iter());
    values.into_iter().flatten().filter_map(words).collect()
}

/// The first one, unless it is empty.
pub(super) fn text(group: &IppAttributeGroup, name: &str) -> Option<String> {
    texts(group, name).into_iter().next().filter(|text| !text.is_empty())
}

/// All values, as numbers.
pub(super) fn numbers(group: &IppAttributeGroup, name: &str) -> Vec<i32> {
    let values = group.get(name).map(|attribute| attribute.value().into_iter());
    let number = |value: &IppValue| match value {
        IppValue::Integer(number) | IppValue::Enum(number) => Some(*number),
        _ => None,
    };
    values.into_iter().flatten().filter_map(number).collect()
}

/// The first one.
pub(super) fn number(group: &IppAttributeGroup, name: &str) -> Option<i32> {
    numbers(group, name).first().copied()
}
