//! Only the paired accessory channel supplies an identity. A model or alias is never enough.
use crate::keyring;
use aes::{
    Aes128,
    cipher::{BlockEncrypt, KeyInit},
};
use async_channel::{Receiver, Sender};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_lite::{StreamExt, future::or};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
};
use zbus::Connection;
use zeroize::Zeroizing;

type Irk = Zeroizing<[u8; 16]>;

fn identity(packet: &[u8]) -> Option<Irk> {
    let [4, 0, 4, 0, 0x31, 0, count, records @ ..] = packet else { return None };
    if records.len() != usize::from(*count) * 20 {
        return None;
    }
    let mut key = None;
    for entry in records.as_chunks::<20>().0 {
        if let [1, 0, 16, 0, bytes @ ..] = entry {
            if key.is_some() || *bytes == [0; 16] {
                return None;
            }
            // AAP carries the IRK least significant octet first.
            let mut value = Irk::new(*bytes);
            value.reverse();
            key = Some(value);
        }
    }
    key
}

// Bluetooth Core, Vol 3, Part H, 2.2.2. BlueZ displays prand before the hash.
fn matches(key: &Irk, address: &[u8; 6]) -> bool {
    if address[0] & 0xc0 != 0x40 {
        return false;
    }
    let mut block = aes::Block::default();
    block[13..].copy_from_slice(&address[..3]);
    Aes128::new((&**key).into()).encrypt_block(&mut block);
    block[13..] == address[3..]
}

#[derive(Default)]
struct Cache {
    known: HashMap<String, Irk>,
    pending: HashSet<String>,
}

#[derive(Clone)]
pub(super) struct Keys {
    cache: Rc<RefCell<Cache>>,
    work: (Sender<()>, Receiver<()>),
    changed: (Sender<()>, Receiver<()>),
}

impl Default for Keys {
    fn default() -> Self {
        Self { cache: Rc::default(), work: async_channel::bounded(1), changed: async_channel::bounded(1) }
    }
}

fn entry<'a>(attributes: &'a [(&'a str, &'a str)]) -> keyring::Entry<'a> {
    keyring::Entry { schema: "org.dwerg.Headphones.Identity", attributes, label: "AirPods Bluetooth identity" }
}

impl Keys {
    pub(super) fn receive(&self, address: &str, packet: &[u8]) {
        let Some(key) = identity(packet) else { return };
        {
            let mut cache = self.cache.borrow_mut();
            if cache.known.get(address) != Some(&key) {
                cache.known.insert(address.into(), key);
                cache.pending.insert(address.into());
                let _ = self.changed.0.try_send(());
            }
        }
        self.retry();
    }

    pub(super) fn retry(&self) {
        if !self.cache.borrow().pending.is_empty() {
            let _ = self.work.0.try_send(());
        }
    }

    pub(super) async fn changed(&self) {
        let _ = self.changed.1.recv().await;
    }

    pub(super) async fn persist(&self, bus: &Connection) {
        let mut unlocks = keyring::unlocks(bus).await.ok();
        self.retry();
        loop {
            let unlocked = async {
                if let Some(stream) = &mut unlocks
                    && stream.next().await.is_some()
                {
                    return;
                }
                std::future::pending().await
            };
            or(unlocked, async {
                let _ = self.work.1.recv().await;
            })
            .await;
            let pending = self.cache.borrow().pending.clone();
            for address in pending {
                let key = self.cache.borrow().known.get(&address).cloned();
                let Some(key) = key else {
                    self.load(bus, &address).await;
                    continue;
                };
                let encoded = Zeroizing::new(STANDARD.encode(&key[..]));
                if keyring::save_quietly(bus, &entry(&[("address", &address)]), &encoded).await.is_ok() {
                    let mut cache = self.cache.borrow_mut();
                    if cache.known.get(&address) == Some(&key) {
                        cache.pending.remove(&address);
                    }
                }
            }
        }
    }

    pub(super) async fn load(&self, bus: &Connection, address: &str) {
        if self.cache.borrow().known.contains_key(address) {
            return;
        }
        self.cache.borrow_mut().pending.insert(address.into());
        let Ok((value, false)) = keyring::lookup(bus, &entry(&[("address", address)])).await else { return };
        let mut cache = self.cache.borrow_mut();
        // An AAP response received during the lookup supersedes the older key and still needs saving.
        if cache.known.contains_key(address) {
            return;
        }
        cache.pending.remove(address);
        if let Some(value) = value {
            let encoded = Zeroizing::new(value);
            let mut key = Irk::default();
            if STANDARD.decode_slice(encoded.as_bytes(), &mut key[..]) == Ok(16) {
                cache.known.insert(address.into(), key);
                let _ = self.changed.0.try_send(());
            }
        }
    }

    pub(super) fn resolve<'a>(&self, address: &str, paired: &'a HashMap<String, String>) -> Option<&'a str> {
        let mut bytes = [0; 6];
        let mut parts = address.split(':');
        for octet in &mut bytes {
            let part = parts.next().filter(|s| s.len() == 2)?;
            *octet = u8::from_str_radix(part, 16).ok()?;
        }
        if parts.next().is_some() {
            return None;
        }
        let cache = self.cache.borrow();
        let mut candidates =
            paired.iter().filter(|(_, public)| cache.known.get(*public).is_some_and(|k| matches(k, &bytes)));
        let (path, _) = candidates.next()?;
        candidates.next().is_none().then_some(path.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_specification_d7_resolves_only_the_matching_private_address() {
        let key = Irk::new(0xec0234a357c8ad05341010a60a397d9bu128.to_be_bytes());
        assert!(matches(&key, &[0x70, 0x81, 0x94, 0x0d, 0xfb, 0xaa]));
        assert!(!matches(&key, &[0x70, 0x81, 0x94, 0x0d, 0xfb, 0xab]));
        let mut response = vec![4, 0, 4, 0, 0x31, 0, 1, 1, 0, 16, 0];
        response.extend(key.iter().rev());
        assert!(identity(&response).as_ref() == Some(&key));
        response.pop();
        assert!(identity(&response).is_none());
    }
}
