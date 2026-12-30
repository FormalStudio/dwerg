//! Apple's accessory control channel, one L2CAP record at a time.
//!
//! Product IDs and modes follow docs/research/earbuds.md. Wire values from the
//! Pro 2 AAP packet captures listed there and the Linux Bluetooth socket ABI.

use std::{
    cell::RefCell,
    collections::VecDeque,
    io,
    os::fd::OwnedFd,
    time::{Duration, Instant},
};

use super::{Advanced, Command};
use async_channel::Receiver;
use async_io::{Async, Timer};
use futures_lite::future::or;
use rustix::net::{self, AddressFamily, RecvFlags, SendFlags, SocketAddrAny, SocketFlags, SocketType};
use serde::{Deserialize, Serialize};

/// Noise controls, with their AACP setting values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum Noise {
    /// Neither cancelling nor passing through ambient sound.
    Off = 1,
    /// Active noise cancellation.
    Cancelling = 2,
    /// Pass through ambient sound.
    Transparency = 3,
    /// Adjust the amount of ambient sound automatically.
    Adaptive = 4,
}

impl Noise {
    pub(super) fn from_code(value: u8) -> Option<Self> {
        [Self::Off, Self::Cancelling, Self::Transparency, Self::Adaptive].into_iter().find(|mode| *mode as u8 == value)
    }
}

/// Identity from the device's vendor/product pair, independent of its editable name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Model {
    /// Product name without the owner's alias.
    pub name: &'static str,
    /// Set name from the headphone artwork catalog.
    pub art: &'static str,
    /// Controls in display order, from most to least ambient sound.
    pub modes: &'static [Noise],
    /// One headset battery rather than two buds and a case.
    pub single: bool,
}

/// Recognize a BlueZ Device1.Modalias. Unsupported products use the generic Bluetooth view.
pub fn model(modalias: &str) -> Option<Model> {
    let alias = modalias.to_ascii_lowercase();
    let value = alias.strip_prefix("bluetooth:").unwrap_or(&alias).strip_prefix("v004cp")?;
    let (id, suffix) = value.split_at_checked(4)?;
    if !suffix.is_empty()
        && !(suffix.len() == 5 && suffix.starts_with('d') && suffix[1..].bytes().all(|c| c.is_ascii_hexdigit()))
    {
        return None;
    }
    use Noise::*;
    const BASIC: &[Noise] = &[Transparency, Off, Cancelling];
    const FULL: &[Noise] = &[Transparency, Off, Adaptive, Cancelling];
    const PRO_3: &[Noise] = &[Transparency, Adaptive, Cancelling];
    let (name, art, modes, single): (_, _, &[Noise], _) = match id {
        "2002" => ("AirPods 1", "airpods_1", &[], false),
        "200f" => ("AirPods 2", "airpods_2", &[], false),
        "2013" => ("AirPods 3", "airpods_3", &[], false),
        "2019" => ("AirPods 4", "airpods_4", &[], false),
        "201b" => ("AirPods 4 (ANC)", "airpods_4_anc", FULL, false),
        "2036" => ("AirPods 5", "airpods_5", FULL, false),
        "2030" => ("AirPods 5 with Wireless Charging Case", "airpods_5_wireless", FULL, false),
        "200e" => ("AirPods Pro 1", "airpods_pro_1", BASIC, false),
        "2014" | "2024" => ("AirPods Pro 2", "airpods_pro_2", FULL, false),
        "2027" | "2028" => ("AirPods Pro 3", "airpods_pro_3", PRO_3, false),
        // Modalias does not distinguish colours. Use the first set of each model.
        "200a" => ("AirPods Max 1", "airpods_max_1_silver", BASIC, true),
        "201f" => ("AirPods Max 1 (USB-C)", "airpods_max_1_usb_c_midnight", BASIC, true),
        "202d" => ("AirPods Max 2", "airpods_max_2_midnight", FULL, true),
        _ => return None,
    };
    Some(Model { name, art, modes, single })
}

/// A reading from the control channel, accurate to one percent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Level {
    /// Remaining charge, from 0 to 100.
    pub percent: u8,
    /// The accessory reports charging.
    pub charging: bool,
}

/// Confirmed readings for a single connection. Writing a request never changes these.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// Left earbud.
    pub left: Option<Level>,
    /// Right earbud.
    pub right: Option<Level>,
    /// Last case reading, retained when the lid closes.
    pub case: Option<Level>,
    /// AirPods Max headset.
    pub single: Option<Level>,
    /// Last noise mode confirmed by the device.
    pub noise: Option<Noise>,
    /// A request expired before the headphones confirmed it.
    pub unanswered: bool,
    pub advanced: Advanced,
    /// Whether at least one ear is wearing the device.
    pub worn: Option<bool>,
}

impl State {
    fn report(&mut self, model: Model, packet: &[u8]) -> bool {
        let [4, 0, 4, 0, opcode, 0, payload @ ..] = packet else { return false };
        match (opcode, payload) {
            (4, [count, records @ ..]) if (1..=4).contains(count) && records.len() == usize::from(*count) * 5 => {
                // Commit all components together. A truncated update must not mix two samples.
                let mut next = *self;
                let mut seen = 0;
                for record in records.as_chunks::<5>().0 {
                    let &[component, 1, percent, status, 1] = record else { return false };
                    let slot = match component {
                        1 => &mut next.single,
                        2 => &mut next.right,
                        4 => &mut next.left,
                        8 => &mut next.case,
                        _ => return false,
                    };
                    if seen & component != 0 {
                        return false;
                    }
                    seen |= component;
                    match status {
                        1 | 2 | 5 if percent <= 100 => *slot = Some(Level { percent, charging: status != 2 }),
                        0 | 4 if component != 8 => *slot = None,
                        0 | 4 => {}
                        _ => return false,
                    }
                }
                *self = next;
            }
            // The mic can switch the primary and secondary earbud at any time.
            (6, [a @ 0..=2, b @ 0..=2]) => self.worn = Some(*a == 0 || *b == 0),
            (9, [0x0d, value, 0, 0, 0]) => {
                let Some(mode) = Noise::from_code(*value) else { return false };
                self.noise = Some(mode);
            }
            (9, [id, value, 0, 0, 0]) => return self.advanced.report(model, *id, *value),
            _ => return false,
        }
        true
    }
}

fn destination(address: &str) -> io::Result<SocketAddrAny> {
    // Linux sockaddr_l2: native family, LE PSM, reversed address, then zero
    // CID, BR/EDR address type and final padding. Protocol zero is L2CAP.
    let mut bytes = [0u8; 14];
    bytes[..2].copy_from_slice(&AddressFamily::BLUETOOTH.as_raw().to_ne_bytes());
    bytes[2..4].copy_from_slice(&0x1001u16.to_le_bytes());
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "invalid Bluetooth address");
    let mut parts = address.split(':');
    for byte in bytes[4..10].iter_mut().rev() {
        let hex =
            parts.next().filter(|s| s.len() == 2 && s.bytes().all(|c| c.is_ascii_hexdigit())).ok_or_else(invalid)?;
        *byte = u8::from_str_radix(hex, 16).map_err(|_| invalid())?;
    }
    if parts.next().is_some() || bytes[4..10] == [0; 6] {
        return Err(invalid());
    }
    let mut storage = std::mem::MaybeUninit::<net::addr::SocketAddrStorage>::uninit();
    // SAFETY: the aligned sockaddr storage holds all 14 initialized bytes of sockaddr_l2.
    unsafe {
        storage.as_mut_ptr().cast::<[u8; 14]>().write(bytes);
        Ok(SocketAddrAny::new(storage, 14))
    }
}

/// A nonblocking AACP session. Dropping it releases the control channel.
pub struct Channel(Async<OwnedFd>, RefCell<VecDeque<Vec<u8>>>, Option<(String, super::identity::Keys)>);

const NOTIFICATIONS: &[u8] = &[4, 0, 4, 0, 15, 0, 255, 255, 255, 255, 255];

impl Channel {
    /// Connect to a paired device on PSM 0x1001 and request pushed reports.
    pub async fn connect(address: &str) -> io::Result<Self> {
        let peer = destination(address)?;
        let fd = net::socket_with(
            AddressFamily::BLUETOOTH,
            SocketType::SEQPACKET,
            SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
            None,
        )?;
        let socket = Async::new(fd)?;
        match net::connect(socket.get_ref(), &peer) {
            Err(rustix::io::Errno::INPROGRESS) => {
                socket.writable().await?;
                net::sockopt::socket_error(socket.get_ref())??;
            }
            result => result?,
        }
        Self::start(socket).await
    }

    pub(super) async fn start(socket: Async<OwnedFd>) -> io::Result<Self> {
        let channel = Self(socket, RefCell::default(), None);
        // Handshake, host capabilities (including Adaptive), then notifications.
        channel.send(&[0, 0, 4, 0, 1, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0]).await?;
        channel.ack(&[1, 0, 4, 0]).await?;
        channel.send(&[4, 0, 4, 0, 0x4d, 0, 0xd7, 0, 0, 0, 0, 0, 0, 0]).await?;
        channel.ack(&[4, 0, 4, 0, 0x2b, 0]).await?;
        channel.send(NOTIFICATIONS).await?;
        Ok(channel)
    }

    // Wait for each acknowledgement before subscribing, as in omarchy-pods.
    // Older models may omit an ack. Buffer any early status reports until
    // receive can interpret them with the model's capabilities.
    async fn ack(&self, prefix: &[u8]) -> io::Result<()> {
        let deadline = Instant::now() + Duration::from_millis(500);
        let mut bytes = [0; 512];
        loop {
            let read = self.0.read_with(|fd| Ok(net::recv(fd, &mut bytes[..], RecvFlags::empty())?));
            match until(deadline, read).await {
                Err(e) if e.kind() == io::ErrorKind::TimedOut => return Ok(()),
                Err(e) => return Err(e),
                Ok((0, _)) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok((n, _)) if bytes[..n].starts_with(prefix) => return Ok(()),
                Ok((n, _)) => {
                    if matches!(&bytes[..n], [4, 0, 4, 0, 4 | 6 | 9, 0, ..]) {
                        let mut early = self.1.borrow_mut();
                        if early.len() < 32 {
                            early.push_back(bytes[..n].to_vec());
                        }
                    }
                    futures_lite::future::yield_now().await;
                }
            }
        }
    }

    pub(super) async fn request_identity(&mut self, address: &str, keys: &super::identity::Keys) -> io::Result<()> {
        self.send(&[4, 0, 4, 0, 0x30, 0, 5, 0]).await?;
        self.2 = Some((address.into(), keys.clone()));
        Ok(())
    }

    async fn send(&self, packet: &[u8]) -> io::Result<()> {
        let sent = self.0.write_with(|fd| Ok(net::send(fd, packet, SendFlags::NOSIGNAL)?)).await?;
        if sent != packet.len() {
            return Err(io::ErrorKind::WriteZero.into());
        }
        Ok(())
    }

    /// Wait for one recognized push. Other notifications and incomplete records never change the snapshot.
    pub(super) async fn receive(&self, model: Model, state: &mut State) -> io::Result<bool> {
        while let Some(packet) = self.1.borrow_mut().pop_front() {
            if state.report(model, &packet) {
                return Ok(packet[4] == 9 && packet[6] == 0x0d);
            }
        }
        let mut bytes = zeroize::Zeroizing::new([0; 512]);
        loop {
            let (n, _) = self.0.read_with(|fd| Ok(net::recv(fd, &mut bytes[..], RecvFlags::empty())?)).await?;
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            if let Some((address, keys)) = &self.2
                && bytes[..n].starts_with(&[4, 0, 4, 0, 0x31, 0])
            {
                keys.receive(address, &bytes[..n]);
            }
            if state.report(model, &bytes[..n]) {
                return Ok(bytes[4] == 9 && bytes[6] == 0x0d);
            }
            futures_lite::future::yield_now().await;
        }
    }

    /// Send only a supported mode. Confirmation arrives later through receive.
    pub async fn set_noise(&self, model: Model, noise: Noise) -> io::Result<()> {
        if !model.modes.contains(&noise) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        self.send(&[4, 0, 4, 0, 9, 0, 0x0d, noise as u8, 0, 0, 0]).await
    }
}

const CONNECT: Duration = Duration::from_secs(5);
const CONFIRM: Duration = Duration::from_secs(2);
const RETRIES: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(4)];

async fn until<T>(deadline: Instant, work: impl Future<Output = io::Result<T>>) -> io::Result<T> {
    or(
        async {
            Timer::at(deadline).await;
            Err(io::ErrorKind::TimedOut.into())
        },
        work,
    )
    .await
}

/// Dropping this future closes the socket, including any connect in progress.
/// If another program keeps control, the coordinator retries on the next panel opening.
pub(super) async fn serve(
    address: &str,
    keys: &super::identity::Keys,
    model: Model,
    commands: Receiver<Command>,
    report: impl Fn(State, Option<Noise>, bool),
) {
    let connect = || async {
        let mut channel = Channel::connect(address).await?;
        if !model.single {
            channel.request_identity(address, keys).await?;
        }
        Ok(channel)
    };
    run(connect, model, commands, report, RETRIES, CONNECT).await;
}

async fn run<F: Future<Output = io::Result<Channel>>>(
    mut connect: impl FnMut() -> F,
    model: Model,
    commands: Receiver<Command>,
    report: impl Fn(State, Option<Noise>, bool),
    retries: [Duration; 2],
    timeout: Duration,
) {
    let mut state = State::default();
    let mut failures = 0;
    while !commands.is_closed() {
        // A PSM may accept a socket but never give it control. Include the
        // first useful report in the deadline, rather than trusting connect.
        let opening = async {
            let channel = connect().await?;
            channel.receive(model, &mut state).await?;
            Ok(channel)
        };
        match until(Instant::now() + timeout, opening).await {
            Ok(channel) => {
                // A gesture made while we had no channel must never be replayed.
                while commands.try_recv().is_ok() {}
                report(state, None, false);
                if channel.follow(model, &commands, &mut state, &report, CONFIRM).await.is_ok() {
                    return;
                }
                failures = 0;
                // Only the case keeps its last reading across control sessions.
                // A stale bud level would suppress the new subscription retry.
                state.left = None;
                state.right = None;
                state.single = None;
                state.worn = None;
                state.noise = None;
                state.unanswered = false;
                state.advanced = Advanced::default();
                report(state, None, false);
            }
            Err(_) => {
                let Some(&delay) = retries.get(failures) else {
                    report(state, None, true);
                    return;
                };
                failures += 1;
                Timer::after(delay).await;
            }
        }
    }
}

impl Channel {
    async fn follow(
        &self,
        model: Model,
        commands: &Receiver<Command>,
        state: &mut State,
        report: &impl Fn(State, Option<Noise>, bool),
        confirm: Duration,
    ) -> io::Result<()> {
        enum Event {
            Report(io::Result<bool>),
            Command(Option<Command>),
            Expired,
        }
        let mut wanted: Option<(Noise, Instant)> = None;
        let mut setting_until: Option<Instant> = None;
        let mut retry = Some(Instant::now() + Duration::from_secs(2));
        loop {
            if state.left.is_some() || state.right.is_some() || state.single.is_some() {
                retry = None;
            }
            let deadline = async {
                if let Some(until) = wanted.map(|w| w.1).into_iter().chain(setting_until).chain(retry).min() {
                    Timer::at(until).await;
                    Event::Expired
                } else {
                    std::future::pending().await
                }
            };
            let next = or(async { Event::Command(commands.recv().await.ok()) }, async {
                Event::Report(self.receive(model, state).await)
            });
            match or(deadline, next).await {
                Event::Command(None) => return Ok(()),
                Event::Command(Some(Command::Setting(setting))) => {
                    if !state.advanced.accepts(setting) {
                        continue;
                    }
                    state.advanced.unanswered = None;
                    state.advanced.pending = Some(setting);
                    let expires = Instant::now() + confirm;
                    setting_until = Some(expires);
                    report(*state, wanted.map(|w| w.0), false);
                    let (id, value) = setting.wire();
                    until(expires, self.send(&[4, 0, 4, 0, 9, 0, id, value, 0, 0, 0])).await?;
                    continue;
                }
                Event::Command(Some(Command::Noise(mode))) => {
                    if !model.modes.contains(&mode) || state.worn == Some(false) {
                        report(*state, wanted.map(|w| w.0), false);
                        continue;
                    }
                    state.unanswered = false;
                    let expires = Instant::now() + confirm;
                    wanted = Some((mode, expires));
                    report(*state, Some(mode), false);
                    until(expires, self.set_noise(model, mode)).await?;
                    continue;
                }
                Event::Report(answer) => {
                    // An unrelated battery report, or a late echo of a
                    // superseded request, does not acknowledge the new mode.
                    if (answer? && state.noise == wanted.map(|w| w.0)) || state.worn == Some(false) {
                        wanted = None;
                    }
                    if state.advanced.pending.is_none() {
                        setting_until = None;
                    }
                }
                Event::Expired => {
                    let now = Instant::now();
                    if retry.is_some_and(|at| at <= now) {
                        retry = None;
                        until(now + confirm, self.send(NOTIFICATIONS)).await?;
                    }
                    if wanted.is_some_and(|(_, at)| at <= now) {
                        state.unanswered = true;
                        wanted = None;
                    }
                    if setting_until.is_some_and(|at| at <= now) {
                        state.advanced.unanswered = state.advanced.pending.take();
                        setting_until = None;
                    }
                }
            }
            report(*state, wanted.map(|w| w.0), false);
        }
    }
}

#[cfg(test)]
mod tests;
