//! The lock is another process. Only the already filtered rows cross that boundary.
use super::{Kind, Progress, Store};
use crate::bus::{Again, hear, owners};
use futures_lite::StreamExt;
use serde::{Deserialize, Serialize};
use std::{
    sync::{Arc, Mutex},
    time::{Instant, SystemTime},
};
use zbus::{Connection, MatchRule, interface, message::Type};

const PATH: &str = "/org/dwerg/Live";
const INTERFACE: &str = "org.dwerg.Live";

/// A row without action handles, short text, paths or sender data.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LockRow {
    /// Symbolic icon.
    pub kind: Kind,
    /// App name or the permitted title.
    pub title: String,
    /// Empty unless full details are permitted.
    pub detail: String,
    /// The measure only.
    pub progress: Progress,
    /// Wall time frozen on pause.
    pub paused: Option<SystemTime>,
}

/// At most three lock rows, then a count.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rows {
    /// Visible entries.
    pub rows: Vec<LockRow>,
    /// Remaining count.
    pub more: usize,
}

impl Store {
    /// Filters before the data leaves the shell.
    pub fn for_lock(&self, details: Option<bool>, now: Instant, wall: SystemTime) -> Rows {
        let Some(details) = details else { return Rows::default() };
        let mut order = self.order(now, wall);
        order.retain(|e| !e.live.state.ended());
        let more = order.len().saturating_sub(3);
        let rows = order
            .into_iter()
            .take(3)
            .map(|e| {
                let item = &e.live;
                let all = details && !item.private;
                LockRow {
                    kind: item.kind,
                    title: if all { item.title.clone() } else { item.name.clone() },
                    detail: if all { item.detail.clone() } else { String::new() },
                    progress: item.progress,
                    paused: e.paused,
                }
            })
            .collect();
        Rows { rows, more }
    }
}

#[derive(Clone, Default)]
pub(crate) struct Screen(Arc<Mutex<Rows>>);

#[interface(name = "org.dwerg.Live")]
impl Screen {
    fn rows(&self) -> String {
        serde_json::to_string(&*self.0.lock().unwrap_or_else(|e| e.into_inner())).unwrap_or_default()
    }
}

impl Screen {
    pub async fn install(&self, bus: &Connection) -> zbus::Result<()> {
        bus.object_server().at(PATH, self.clone()).await.map(drop)
    }
    pub fn publish(&self, bus: &Connection, rows: Rows) {
        let mut last = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if *last == rows {
            return;
        }
        *last = rows;
        let conn = bus.clone();
        bus.executor()
            .spawn(
                async move {
                    let _ = conn.emit_signal(None::<()>, PATH, INTERFACE, "Changed", &()).await;
                },
                "live lock change",
            )
            .detach();
    }
}

/// Watches the shell's filtered view, including the first frame after locking.
pub async fn follow_lock(hear: impl FnMut(Rows)) -> zbus::Result<()> {
    follow_on(&crate::bus::session().await?, hear).await
}

async fn follow_on(bus: &Connection, mut tell: impl FnMut(Rows)) -> zbus::Result<()> {
    let proxy = zbus::Proxy::new(bus, fs_notifd::BUS_NAME, PATH, INTERFACE).await?;
    let changes = MatchRule::builder().msg_type(Type::Signal).sender(fs_notifd::BUS_NAME)?.path(PATH)?;
    let changes = changes.interface(INTERFACE)?.member("Changed")?.build();
    let mut changes = hear(bus, [changes, owners(fs_notifd::BUS_NAME)?], Again::when(|_| true)).await?;
    loop {
        let text: zbus::Result<String> = proxy.call("Rows", &()).await;
        tell(text.ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default());
        if changes.next().await.is_none() {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::tests::{answer, flooded};

    #[test]
    fn many_changes_hold_up_no_rows() {
        let name = fs_notifd::BUS_NAME;
        let row = LockRow {
            kind: Kind::Task,
            title: "Files".into(),
            detail: String::new(),
            progress: Progress::Unknown,
            paused: None,
        };
        let there = Rows { rows: vec![row], more: 2 };
        let answers = |call: &zbus::Message| answer(call, &serde_json::to_string(&there).unwrap_or_default());
        flooded(name, [PATH, INTERFACE, "Changed"], &(), answers, async |bus| {
            let (tells, told) = async_channel::unbounded();
            let follows = follow_on(bus, |rows| _ = tells.try_send(rows));
            let ends = async { follows.await.ok().and(None) };
            let rows = futures_lite::future::or(ends, async { told.recv().await.ok() }).await;
            assert_eq!(rows.as_ref(), Some(&there));
        });
    }
}
