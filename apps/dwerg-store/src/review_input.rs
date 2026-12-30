//! An answer belongs to one uninterrupted presentation of one question.
use crate::View;
use dwerg_store::QuestionId;
use nd::prelude::{Context, Window, gpui};
use nd_backend_gpui::GpuiBackend;
use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

const DELAY: Duration = Duration::from_millis(500);

#[derive(Default)]
pub(crate) struct Input {
    gate: Option<Rc<Gate>>,
    // The semantic test backend has a manually advanced frame clock.
    deadline: Option<f64>,
    elapsed: bool,
}

struct Gate {
    current: RefCell<Rc<Presentation>>,
    notify: Box<dyn Fn()>,
    answer: Box<dyn Fn(bool)>,
    listener: OnceCell<gpui::Subscription>,
}

// Replacing this on blur invalidates both unfinished gestures and the timer.
// The window and timer keep only weak references.
#[derive(Default)]
struct Presentation {
    started: Cell<bool>,
    ready: Cell<bool>,
    finger: Cell<Option<bool>>,
    mouse: Cell<Option<bool>>,
    pending: Cell<Option<bool>>,
    key: Cell<Option<String>>,
}

fn active(window: &gpui::Window) -> bool {
    window.is_window_active() && window.is_visible()
}

impl Input {
    pub(crate) fn ready(&self) -> bool {
        self.gate.as_ref().map_or(self.elapsed, |gate| gate.current.borrow().ready.get())
    }

    // NativeDesktop dispatches the focused action before our interceptor gets
    // the raw key and repeat bit. Only a matching key can carry that action.
    pub(crate) fn key(&self, yes: bool) -> bool {
        if yes && !self.ready() {
            return false;
        }
        let Some(gate) = &self.gate else { return self.deadline.is_some() };
        gate.current.borrow().pending.set(Some(yes));
        false
    }

    pub(crate) fn show(&mut self, id: QuestionId, window: &Window, cx: &Context<View>) {
        if self.gate.is_some() {
            return;
        }
        let Some(backend) = cx.backend_as::<GpuiBackend>().cloned() else {
            let deadline = self.deadline.get_or_insert_with(|| window.now() + DELAY.as_secs_f64());
            self.elapsed = window.now() >= *deadline;
            return;
        };
        let Some(app) = backend.async_app() else { return };
        let view = cx.weak_entity();
        let entity = cx.entity_id();
        let window = window.id();
        let redraw = backend.clone();
        let host = backend.clone();
        let gate = self.gate.insert(Rc::new(Gate {
            current: RefCell::default(),
            listener: OnceCell::new(),
            notify: Box::new(move || redraw.defer(move |app| app.notify(entity))),
            answer: Box::new(move |yes| {
                let view = view.clone();
                host.defer(move |app| {
                    if yes
                        && !app
                            .node_with_id(window, "approve")
                            .is_some_and(|(node, _)| app.focused(window) == Some(node))
                    {
                        return;
                    }
                    view.update(app, |view, cx| {
                        view.answer_to(id, yes);
                        cx.notify();
                    });
                });
            }),
        }));
        let gate = Rc::downgrade(gate);
        app.spawn(async move |cx| {
            let Some(handle) = backend.window_handle(window) else { return };
            let _ = handle.update(cx, |content, window, cx| {
                let Some(current) = gate.upgrade() else { return };
                let keys = gate.clone();
                current.listener.get_or_init(|| {
                    cx.intercept_keystrokes(move |event, window, _| {
                        if window.window_handle() == handle
                            && let Some(gate) = keys.upgrade()
                        {
                            gate.key_down(event, window);
                        }
                    })
                });
                if let Some(root) = window.root::<ReviewWindow>().flatten() {
                    root.update(cx, |root, cx| {
                        root.gate = gate;
                        cx.notify();
                    });
                } else {
                    window.replace_root(cx, |window, cx| {
                        cx.observe_window_activation(window, |root: &mut ReviewWindow, _, cx| root.restart(cx))
                            .detach();
                        cx.observe_window_visibility(window, |root, _, _, cx| root.restart(cx)).detach();
                        ReviewWindow { content, gate }
                    });
                }
            });
        })
        .detach();
    }
}

impl Gate {
    fn key_down(&self, event: &gpui::KeystrokeEvent, window: &gpui::Window) {
        let current = self.current.borrow();
        let action = current.pending.take();
        if event.is_held || !active(window) {
            return;
        }
        let key = event.keystroke.key.as_str();
        current.key.take();
        match (action, key) {
            (Some(true), "enter" | "space") if current.ready.get() => current.key.set(Some(key.to_owned())),
            (Some(false), "enter" | "space" | "escape" | "left") => (self.answer)(false),
            _ => {}
        }
    }

    fn painted(self: &Rc<Self>, window: &mut gpui::Window) {
        let current = self.current.borrow();
        if active(window) && !current.started.replace(true) {
            Self::after_frame(window, Rc::downgrade(self), Rc::downgrade(&current), Instant::now());
        }
        // GPUI synthesizes both mouse events of a tap at lift. The drag
        // offer is the original contact. Observe it without claiming a drag.
        let touch = Rc::downgrade(self);
        window.on_mouse_event(move |event: &gpui::TouchDragEvent, phase, window, _| {
            if phase == gpui::DispatchPhase::Capture
                && event.phase == gpui::TouchPhase::Started
                && let Some(gate) = touch.upgrade()
            {
                let current = gate.current.borrow();
                current.finger.set(active(window).then(|| current.ready.get()));
            }
        });
        let down = Rc::downgrade(self);
        window.on_mouse_event(move |event: &gpui::MouseDownEvent, phase, window, cx| {
            if phase == gpui::DispatchPhase::Capture
                && event.button == gpui::MouseButton::Left
                && let Some(gate) = down.upgrade()
            {
                let current = gate.current.borrow();
                let start = if window.last_input_was_touch() {
                    current.finger.take()
                } else {
                    active(window).then(|| current.ready.get())
                };
                current.mouse.set(start);
                if start.is_none() {
                    cx.stop_propagation();
                }
            }
        });
        let up = Rc::downgrade(self);
        window.on_mouse_event(move |event: &gpui::MouseUpEvent, phase, window, cx| {
            if phase == gpui::DispatchPhase::Capture
                && event.button == gpui::MouseButton::Left
                && let Some(gate) = up.upgrade()
            {
                let current = gate.current.borrow();
                if !active(window) || current.mouse.take() != Some(current.ready.get()) {
                    cx.stop_propagation();
                }
            }
        });
    }

    // Request this from paint, so layout and the first draw cannot consume
    // the delay. Where available, wait for the compositor's presentation.
    fn after_frame(window: &gpui::Window, gate: Weak<Self>, current: Weak<Presentation>, painted: Instant) {
        window.on_next_frame(move |window, cx| {
            if !active(window) || current.strong_count() == 0 {
                return;
            }
            if window.last_presentation().is_some_and(|frame| frame.presented < painted) {
                Self::after_frame(window, gate, current, painted);
                return;
            }
            let delay = cx.background_executor().timer(DELAY);
            cx.spawn(async move |_| {
                delay.await;
                if let (Some(gate), Some(current)) = (gate.upgrade(), current.upgrade()) {
                    current.ready.set(true);
                    (gate.notify)();
                }
            })
            .detach();
        });
    }
}

// NativeDesktop exposes actions and clicks. Keep its view intact inside one
// window-level listener for the earlier touch and the later key release.
struct ReviewWindow {
    content: gpui::AnyView,
    gate: Weak<Gate>,
}

impl ReviewWindow {
    fn restart(&self, cx: &mut gpui::Context<Self>) {
        if let Some(gate) = self.gate.upgrade() {
            gate.current.replace(Rc::default());
            (gate.notify)();
            cx.notify();
        }
    }
}

impl gpui::Render for ReviewWindow {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
        use gpui::{InteractiveElement as _, ParentElement as _, Styled as _};
        let keys = self.gate.clone();
        let paint = self.gate.clone();
        gpui::div()
            .size_full()
            .capture_key_up(move |event, window, _| {
                if let Some(gate) = keys.upgrade()
                    && active(window)
                    && gate.current.borrow().key.take().as_deref() == Some(&event.keystroke.key)
                {
                    (gate.answer)(true);
                }
            })
            .child(
                gpui::canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        if let Some(gate) = paint.upgrade() {
                            gate.painted(window);
                        }
                    },
                )
                .absolute(),
            )
            .child(self.content.clone())
    }
}
