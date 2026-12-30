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
        ureq::Error::StatusCode(404) => Error::NotFound(format!("a file of {}", host(address))),
        // It would say all of it.
        ureq::Error::BadUri(_) => Error::Offline(format!("{}: its address is wrong", host(address))),
        error => Error::Offline(format!("{}: {}", host(address), hosts_only(&error.to_string()))),
    })?;
    let mut bytes = Vec::new();
    let read = answer.into_body().into_reader().take(most + 1).read_to_end(&mut bytes);
    read.map_err(|error| Error::Offline(format!("{}: {}", host(address), hosts_only(&error.to_string()))))?;
    if bytes.len() as u64 > most {
        return Err(Error::failed(host(address), "the file is larger than it can be"));
    }
    Ok(bytes)
}

/// The host of an address, for an error. The rest of it can have a password or a token.
pub fn host(address: &str) -> String {
    let host = url::Url::parse(address).ok().and_then(|url| url.host_str().map(str::to_owned));
    host.unwrap_or_else(|| "a server".into())
}

/// What a program said, with the host in the place of each address in it.
pub fn hosts_only(text: &str) -> String {
    let (mut said, mut rest) = (String::with_capacity(text.len()), text);
    while let Some(at) = rest.find("://") {
        let is_scheme = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.');
        let begin = rest[..at].trim_end_matches(is_scheme).len();
        let end = rest[at..].find(char::is_whitespace).map_or(rest.len(), |end| at + end);
        // What stands behind an address in a sentence.
        let address = rest[begin..end].trim_end_matches([':', ',', '.', ';', '\'', '"', ')', '>']);
        said.push_str(&rest[..begin]);
        said.push_str(&host(address));
        said.push_str(&rest[begin + address.len()..end]);
        rest = &rest[end..];
    }
    said + rest
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
    };

    use super::*;

    #[test]
    fn an_error_has_the_host_and_nothing_else_of_an_address() {
        let answers =
            ["404 Not Found\r\nContent-Length: 0", "500 No\r\nContent-Length: 0", "200 OK\r\nContent-Length: 9"];
        for answer in answers {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let serves = std::thread::spawn(move || {
                let mut stream = listener.accept().unwrap().0;
                let lines = BufReader::new(stream.try_clone().unwrap()).lines();
                lines.map_while(Result::ok).take_while(|line| !line.is_empty()).for_each(drop);
                write!(stream, "HTTP/1.1 {answer}\r\nConnection: close\r\n\r\nabcdefghi").unwrap();
            });
            let error = get(&format!("http://user:secret@127.0.0.1:{port}/hidden/repo?token=x9y"), 4).unwrap_err();
            serves.join().unwrap();
            for said in [error.to_string(), format!("{error:?}")] {
                assert!(said.contains("127.0.0.1"), "{said}");
                assert!(!["user", "secret", "hidden", "token", "x9y"].iter().any(|it| said.contains(it)), "{said}");
            }
        }
        for wrong in ["https://user:secret@/x", "https://user:secret@a b/x?token=x9y", "user:secret@host"] {
            let error = get(wrong, 4).unwrap_err();
            assert!(!format!("{error} {error:?}").contains("secret"), "{error:?}");
        }
    }

    #[test]
    fn what_a_program_says_keeps_the_host_of_an_address() {
        let said = "While fetching https://user:secret@host.example/repo?token=x: [6] no, see 'http://b.example/c'.";
        assert_eq!(hosts_only(said), "While fetching host.example: [6] no, see 'b.example'.");
        assert_eq!(hosts_only("at https://user:se cret@/ and\nfile:///x"), "at a server cret@/ and\na server");
        assert_eq!(hosts_only("nothing: //of it"), "nothing: //of it");
    }
}
