//! Input belongs to the question that was visible when the press began.
use crate::View;
use dwerg_store::QuestionId;
use nd::prelude::*;
use nd_backend_gpui::GpuiBackend;
use std::{
    cell::{Cell, OnceCell},
    rc::Rc,
    time::Duration,
};

const DELAY: Duration = Duration::from_millis(500);

#[derive(Default)]
pub(crate) struct Input {
    ready: Rc<Cell<bool>>,
    keys: Option<Rc<Keys>>,
    deadline: Option<f64>,
}

#[derive(Default)]
struct Keys {
    pending: Cell<Option<bool>>,
    listener: OnceCell<gpui::Subscription>,
}

impl Input {
    pub(crate) fn ready(&self) -> bool {
        self.ready.get()
    }

    // NativeDesktop dispatches the focused action in its GPUI interceptor, but
    // drops the repeat bit. Our interceptor runs next, in the same dispatch.
    // The semantic test backend delivers individual actions without a host.
    pub(crate) fn key(&self, yes: bool) -> bool {
        if yes && !self.ready() {
            return false;
        }
        let Some(keys) = &self.keys else { return self.deadline.is_some() };
        if keys.listener.get().is_some() {
            keys.pending.set(Some(yes));
        }
        false
    }

    pub(crate) fn show(&mut self, id: QuestionId, window: &Window, cx: &Context<View>) {
        if self.keys.is_some() {
            return;
        }
        let Some(backend) = cx.backend_as::<GpuiBackend>().cloned() else {
            // The semantic backend has a manually advanced frame clock.
            let deadline = self.deadline.get_or_insert_with(|| window.now() + DELAY.as_secs_f64());
            self.ready.set(window.now() >= *deadline);
            return;
        };
        let Some(app) = backend.async_app() else { return };
        let keys = Rc::downgrade(self.keys.insert(Rc::default()));
        let ready = Rc::downgrade(&self.ready);
        let view = cx.weak_entity();
        let entity = cx.entity_id();
        let window = window.id();
        app.spawn(async move |cx| {
            let Some(keys) = keys.upgrade() else { return };
            let Some(handle) = backend.window_handle(window) else { return };
            let _ = handle.update(cx, |_, window, cx| {
                let pending = Rc::downgrade(&keys);
                let host = backend.clone();
                keys.listener.get_or_init(|| {
                    cx.intercept_keystrokes(move |event, window, _| {
                        if window.window_handle() != handle {
                            return;
                        }
                        let Some(yes) = pending.upgrade().and_then(|keys| keys.pending.take()) else { return };
                        if event.is_held {
                            return;
                        }
                        let view = view.clone();
                        host.defer(move |app| {
                            view.update(app, |view, cx| {
                                view.answer_to(id, yes);
                                cx.notify();
                            });
                        });
                    })
                });

                // Start after presentation. No animation or frame polling while we wait.
                window.on_next_frame(move |_, cx| {
                    let delay = cx.background_executor().timer(DELAY);
                    cx.spawn(async move |_| {
                        delay.await;
                        backend.defer(move |app| {
                            if let Some(ready) = ready.upgrade() {
                                ready.set(true);
                                app.notify(entity);
                            }
                        });
                    })
                    .detach();
                });
            });
        })
        .detach();
    }
}
