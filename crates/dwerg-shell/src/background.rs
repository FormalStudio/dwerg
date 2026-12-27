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
    /// The exact instances for which a normal quit was unavailable.
    offer: Option<App>,
}

impl Background {
    /// Without any. With `asks` it has those of the session.
    pub fn new(asks: bool, cx: &mut Context<Self>) -> Self {
        if asks {
            cx.spawn(async move |this, cx| {
                let hear = |apps: Vec<App>| {
                    let hear = |this: &mut Self, cx: &mut Context<Self>| {
                        if this.offer.as_ref().is_some_and(|app| !apps.contains(app)) {
                            this.offer = None;
                        }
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
    pub(crate) fn apps(&self) -> impl Iterator<Item = (&App, bool, bool)> {
        self.apps.iter().map(|app| (app, self.leaving.contains(&app.id), self.offer.as_ref() == Some(app)))
    }

    /// Has one end. It is as it was when it does not.
    pub(crate) fn end(&mut self, id: &str, instances: &[String], force: bool, cx: &mut Context<Self>) {
        let Some(app) = self.apps.iter().find(|app| app.id == id && app.instances == instances).cloned() else {
            return;
        };
        if force && self.offer.as_ref() != Some(&app) {
            return;
        }
        if !self.leaving.insert(app.id.clone()) {
            return;
        }
        self.offer = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let outcome = background::end(&app, force).await;
            let ended = |this: &mut Self, cx: &mut Context<Self>| {
                this.leaving.remove(&app.id);
                if outcome == background::Outcome::Unavailable && this.apps.contains(&app) {
                    this.offer = Some(app);
                } else if outcome == background::Outcome::Gone {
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
