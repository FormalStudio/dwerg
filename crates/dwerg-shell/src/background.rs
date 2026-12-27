//! The apps that run without a window, for the quick settings.

use std::collections::BTreeSet;

use dwerg_services::background::{self, App};
use dwerg_ui::gpui::Context;

/// Those that the portal tells of.
#[derive(Default)]
pub struct Background {
    apps: Vec<App>,
    /// Those that were asked to end and have not, by their ids.
    leaving: BTreeSet<String>,
}

impl Background {
    /// Without any. With `asks` it has those of the session.
    pub fn new(asks: bool, cx: &mut Context<Self>) -> Self {
        if asks {
            cx.spawn(async move |this, cx| {
                let hear = |apps| {
                    let hear = |this: &mut Self, cx: &mut Context<Self>| {
                        this.apps = apps;
                        cx.notify();
                    };
                    this.update(cx, hear).ok();
                };
                if let Err(error) = background::follow(hear).await {
                    tracing::warn!("nobody says which apps run without a window: {error}");
                }
            })
            .detach();
        }
        Self::default()
    }

    /// All of them, each with whether it is about to end.
    pub(crate) fn apps(&self) -> impl Iterator<Item = (&App, bool)> {
        self.apps.iter().map(|app| (app, self.leaving.contains(&app.id)))
    }

    /// Has one end. It is as it was when it does not.
    pub(crate) fn end(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(app) = self.apps.iter().find(|app| app.id == id).cloned() else { return };
        if !self.leaving.insert(app.id.clone()) {
            return;
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let is_gone = background::end(&app).await;
            let ended = |this: &mut Self, cx: &mut Context<Self>| {
                this.leaving.remove(&app.id);
                if is_gone {
                    // One that was started again meanwhile stays.
                    this.apps.retain(|other| *other != app);
                }
                cx.notify();
            };
            this.update(cx, ended).ok();
        })
        .detach();
    }
}
