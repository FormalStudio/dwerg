//! Who has joined an access point, from the kernel's nl80211 over a netlink socket. Everybody may ask for that.

use std::{io, time::Duration};

use rustix::net::{
    AddressFamily, RecvFlags, SendFlags, SocketFlags, SocketType, netlink, recv, sendto, socket_with,
    sockopt::{Timeout, set_socket_timeout},
};

/// `nlmsghdr` and `genlmsghdr`.
const HEAD: usize = 16;
const GENERIC_HEAD: usize = 4;
const REQUEST: u16 = 0x1;
/// `NLM_F_ROOT | NLM_F_MATCH`.
const DUMP: u16 = 0x300;
const ERROR: u16 = 0x2;
const DONE: u16 = 0x3;
/// The family that knows the numbers of the others, how it is asked, and the attributes for a number and a name.
const CONTROL: u16 = 0x10;
const GET_FAMILY: u8 = 3;
const FAMILY_ID: u16 = 1;
const FAMILY_NAME: u16 = 2;
const NL80211: &[u8] = b"nl80211\0";
const GET_STATION: u8 = 17;
const INTERFACE: u16 = 3;

/// A length is of the machine's own byte order and does not have what fills it up to four.
fn attribute(kind: u16, value: &[u8]) -> Vec<u8> {
    let length = (4 + value.len()) as u16;
    let mut all = [&length.to_ne_bytes()[..], &kind.to_ne_bytes(), value].concat();
    all.resize(all.len().next_multiple_of(4), 0);
    all
}

fn request(family: u16, flags: u16, command: u8, attribute: &[u8]) -> Vec<u8> {
    let length = (HEAD + GENERIC_HEAD + attribute.len()) as u32;
    let mut all = Vec::new();
    all.extend(length.to_ne_bytes());
    all.extend(family.to_ne_bytes());
    all.extend((REQUEST | flags).to_ne_bytes());
    // The number of the request, and who sends it: the kernel knows.
    all.extend([1_u32.to_ne_bytes(), 0_u32.to_ne_bytes()].concat());
    all.extend([command, 1, 0, 0]);
    all.extend(attribute);
    all
}

fn short(of: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_ne_bytes(of.get(at..at + 2)?.try_into().ok()?))
}

fn long(of: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_ne_bytes(of.get(at..at + 4)?.try_into().ok()?))
}

/// The messages of an answer: the kind of each, and what is in it.
fn messages(mut all: &[u8]) -> impl Iterator<Item = (u16, &[u8])> {
    std::iter::from_fn(move || {
        let length = usize::try_from(long(all, 0)?).ok()?;
        let (kind, body) = (short(all, 4)?, all.get(HEAD..length)?);
        all = all.get(length.next_multiple_of(4)..).unwrap_or_default();
        Some((kind, body))
    })
}

/// The kernel's error in a message, which is 0 for none.
fn error(body: &[u8]) -> io::Result<()> {
    match long(body, 0).map(u32::cast_signed) {
        Some(0) => Ok(()),
        Some(number) => Err(io::Error::from_raw_os_error(number.saturating_neg())),
        None => Err(io::ErrorKind::InvalidData.into()),
    }
}

/// The number of a family, in the answer to that question.
fn family(answer: &[u8]) -> io::Result<u16> {
    for (kind, body) in messages(answer) {
        if kind == ERROR {
            error(body)?;
        }
        let mut rest = body.get(GENERIC_HEAD..).unwrap_or_default();
        while let (Some(length), Some(name)) = (short(rest, 0), short(rest, 2)) {
            if kind == CONTROL && name == FAMILY_ID {
                return short(rest, 4).ok_or_else(|| io::ErrorKind::InvalidData.into());
            }
            rest = rest.get(usize::from(length).max(4).next_multiple_of(4)..).unwrap_or_default();
        }
    }
    Err(io::ErrorKind::NotFound.into())
}

/// How many stations are in a part of the answer, and whether it is the last one.
fn stations(answer: &[u8], family: u16) -> io::Result<(usize, bool)> {
    let mut count = 0;
    for (kind, body) in messages(answer) {
        match kind {
            DONE => return Ok((count, true)),
            ERROR => error(body)?,
            kind if kind == family => count += 1,
            _ => {}
        }
    }
    Ok((count, false))
}

pub(super) fn count(interface: &str) -> io::Result<usize> {
    if interface.is_empty() || interface.contains(['/', '.']) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let index = std::fs::read_to_string(format!("/sys/class/net/{interface}/ifindex"))?;
    let index: u32 = index.trim().parse().map_err(io::Error::other)?;
    let flags = SocketFlags::CLOEXEC;
    let socket = socket_with(AddressFamily::NETLINK, SocketType::RAW, flags, Some(netlink::GENERIC))?;
    set_socket_timeout(&socket, Timeout::Recv, Some(Duration::from_secs(2)))?;
    let mut answer = vec![0; 32 * 1024];
    let kernel = netlink::SocketAddrNetlink::new(0, 0);
    let hears = |answer: &mut Vec<u8>| -> io::Result<usize> {
        let (_, length) = recv(&socket, answer.as_mut_slice(), RecvFlags::empty())?;
        Ok(length)
    };
    sendto(&socket, &request(CONTROL, 0, GET_FAMILY, &attribute(FAMILY_NAME, NL80211)), SendFlags::empty(), &kernel)?;
    let length = hears(&mut answer)?;
    let family = family(&answer[..length])?;
    let asks = request(family, DUMP, GET_STATION, &attribute(INTERFACE, &index.to_ne_bytes()));
    sendto(&socket, &asks, SendFlags::empty(), &kernel)?;
    let mut all = 0;
    loop {
        let length = hears(&mut answer)?;
        let (count, is_last) = stations(&answer[..length], family)?;
        all += count;
        if is_last {
            return Ok(all);
        }
        if length == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(kind: u16, body: &[u8]) -> Vec<u8> {
        let mut all = ((HEAD + body.len()) as u32).to_ne_bytes().to_vec();
        all.extend(kind.to_ne_bytes());
        all.extend([0; 10]);
        all.extend(body);
        all.resize(all.len().next_multiple_of(4), 0);
        all
    }

    #[test]
    fn the_answers_of_the_kernel_are_read() {
        let named = [&[1, 2, 0, 0][..], &attribute(FAMILY_NAME, NL80211), &attribute(FAMILY_ID, &28_u16.to_ne_bytes())];
        assert_eq!(family(&message(CONTROL, &named.concat())).unwrap(), 28);
        let none = message(ERROR, &(-2_i32).to_ne_bytes());
        assert_eq!(family(&none).unwrap_err().kind(), io::ErrorKind::NotFound);

        let two = [message(28, &[19, 1, 0, 0, 7]), message(28, &[19, 1, 0, 0])].concat();
        assert_eq!(stations(&two, 28).unwrap(), (2, false));
        assert_eq!(stations(&[two, message(DONE, &[0; 4])].concat(), 28).unwrap(), (2, true));
        assert_eq!(stations(&[1, 2, 3], 28).unwrap(), (0, false));
        assert!(stations(&message(ERROR, &(-1_i32).to_ne_bytes()), 28).is_err());
    }

    #[test]
    fn a_request_is_as_long_as_it_says() {
        let all = request(CONTROL, 0, GET_FAMILY, &attribute(FAMILY_NAME, NL80211));
        assert_eq!(long(&all, 0).unwrap() as usize, all.len());
        assert_eq!(messages(&all).map(|(kind, body)| (kind, body.len())).collect::<Vec<_>>(), [(CONTROL, 16)]);
    }
}
