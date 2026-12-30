//! Fetching. Nobody is told who asks: no name, no address, nothing about the machine.

use std::{io::Read, time::Duration};

use crate::Error;

const PATIENCE: Duration = Duration::from_secs(20);

/// What is at an address, up to `most` bytes.
pub fn get(address: &str, most: u64) -> Result<Vec<u8>, Error> {
    let config = ureq::Agent::config_builder()
        .user_agent("dwerg-store")
        .timeout_connect(Some(PATIENCE))
        .timeout_per_read(Some(PATIENCE))
        .build();
    let answer = config.new_agent().get(address).call();
    let answer = answer.map_err(|error| match error {
        ureq::Error::StatusCode(404) => Error::NotFound(address.into()),
        error => Error::Offline(format!("{}: {error}", host(address))),
    })?;
    let mut bytes = Vec::new();
    let read = answer.into_body().into_reader().take(most + 1).read_to_end(&mut bytes);
    read.map_err(|error| Error::Offline(format!("{}: {error}", host(address))))?;
    if bytes.len() as u64 > most {
        return Err(Error::failed(host(address), "the file is larger than it can be"));
    }
    Ok(bytes)
}

fn host(address: &str) -> String {
    url::Url::parse(address).ok().and_then(|url| url.host_str().map(str::to_owned)).unwrap_or_else(|| address.into())
}
