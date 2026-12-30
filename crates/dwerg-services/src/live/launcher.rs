//! Launcher updates are deltas. A progress-only update must keep the previous visibility.
use super::{Activity, Change, Progress, Source, hints::Fields};
use crate::notices::get;
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct Launchers(HashMap<(String, String), (bool, Option<f64>)>);

impl Launchers {
    pub fn left(&mut self, owner: &str) {
        self.0.retain(|(sender, _), _| sender != owner);
    }

    pub fn read(&mut self, owner: &str, app: Option<&str>, uri: &str, properties: &Fields) -> Option<Change> {
        let id = uri.strip_prefix("application://")?.strip_suffix(".desktop")?;
        if id.is_empty() || id.len() > 255 || id.contains('/') || app.is_some_and(|app| app != id) {
            return None;
        }
        let key = (owner.to_owned(), id.to_owned());
        let source = Source::Launcher(key.0.clone(), key.1.clone());
        let visible = get::<bool>(properties, "progress-visible");
        let value = get::<f64>(properties, "progress").filter(|p| p.is_finite());
        if visible == Some(false) {
            self.0.remove(&key);
            return Some(Change::Close(source));
        }
        if (visible.is_none() && value.is_none()) || (self.0.len() >= 64 && !self.0.contains_key(&key)) {
            return None;
        }
        let (shown, last) = self.0.entry(key).or_default();
        *shown = visible.unwrap_or(*shown);
        *last = value.or(*last);
        if !*shown {
            return None;
        }
        let name = id.rsplit('.').next()?.to_owned();
        let mut item = Activity::new(source, owner.to_owned(), id.to_owned(), name);
        item.progress = last.map_or(Progress::Unknown, |n| Progress::Fraction(n.clamp(0., 1.)));
        Some(Change::Set(Box::new(item)))
    }
}
