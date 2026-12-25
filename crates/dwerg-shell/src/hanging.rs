//! The dialogs over windows whose app does not answer. Each lies in the middle of its window, and the desktop goes on around
//! it.

use std::collections::HashMap;

use dwerg_ui::gpui::{
    App, AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, Render, Window, px,
    size,
};

use crate::{
    apps::Apps,
    dialog::{self, RADIUS, Texts, WIDTH},
    focus,
    look::Look,
    model::Desktop,
    surface::{Role, State, Surface, SurfaceEvent, SurfaceOptions, open_surface},
    words,
};

/// All of them, by their windows.
pub struct Hanging {
    desktop: Entity<Desktop>,
    apps: Entity<Apps>,
    open: HashMap<u32, Surface>,
}

impl Hanging {
    pub fn new(desktop: Entity<Desktop>, apps: Entity<Apps>, cx: &mut Context<Self>) -> Self {
        cx.observe(&desktop, |hanging, _, cx| hanging.follow(cx)).detach();
        Self { desktop, apps, open: HashMap::new() }
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let windows = &self.desktop.read(cx).windows;
        let hangs = |id: &u32| windows.get(id).is_some_and(|window| window.hanging);
        self.open.iter().filter(|(id, _)| !hangs(id)).for_each(|(_, surface)| surface.close());
        // One that is still on its way out is made anew when that is over.
        let new: Vec<_> = windows.keys().filter(|id| hangs(id) && !self.open.contains_key(id)).copied().collect();
        let gone: Vec<_> = self.open.keys().filter(|id| !windows.contains_key(id)).copied().collect();
        for id in new {
            if let Err(error) = self.add(id, cx) {
                tracing::error!("no dialog for a window that hangs: {error:#}");
            }
        }
        gone.into_iter().for_each(|id| self.remove(id, cx));
    }

    fn add(&mut self, id: u32, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let app_id = self.desktop.read(cx).windows.get(&id).map(|window| window.app_id.clone()).unwrap_or_default();
        let name = self.apps.read(cx).name_of(&app_id).unwrap_or_default();
        let (desktop, dialogs) = (self.desktop.clone(), cx.weak_entity());
        let listener = move |event, cx: &mut App| {
            if event == SurfaceEvent::Settled(State::Closed) {
                let again = |hanging: &mut Self, cx: &mut Context<Self>| {
                    hanging.remove(id, cx);
                    hanging.follow(cx);
                };
                dialogs.update(cx, again).ok();
            }
        };
        let name_of_dialog = id.to_string().into();
        let options =
            SurfaceOptions { role: Role::WindowDialog, name: name_of_dialog, display: None, size: size(WIDTH, px(1.)) };
        let surface = open_surface(cx, options, listener, |window, cx| {
            let texts = [words::NOT_RESPONDING.into(), dialog::plain(&name), words::WAIT_OR_END.into()];
            let height = dialog::height(&texts, &Look::of(cx).desktop.on(window), window);
            window.resize(size(WIDTH, height));
            cx.new(|cx| Dialog {
                desktop,
                window: id,
                texts,
                all: cx.focus_handle(),
                buttons: [(); 2].map(|()| cx.focus_handle().tab_stop(true)),
            })
        })?;
        surface.role().set_radius(RADIUS.into());
        let opens = surface.clone();
        surface.window().update(cx, |_, window, _| window.on_next_frame(move |_, _| opens.open()))?;
        self.open.insert(id, surface);
        Ok(())
    }

    fn remove(&mut self, id: u32, cx: &mut App) {
        let Some(surface) = self.open.remove(&id) else { return };
        if let Err(error) = surface.window().update(cx, |_, window, _| window.remove_window()) {
            tracing::debug!("the dialog of a window is gone already: {error}");
        }
    }
}

struct Dialog {
    desktop: Entity<Desktop>,
    window: u32,
    texts: Texts,
    /// Its own, which it begins with: what is typed into the window presses no button.
    all: FocusHandle,
    /// To end the app, and to wait.
    buttons: [FocusHandle; 2],
}

impl Dialog {
    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            self.desktop.read(cx).wait_for(self.window);
        } else if !focus::step(event, Look::of(cx).desktop.is_rtl(), window, cx) {
            return;
        }
        cx.stop_propagation();
    }
}

impl Render for Dialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).desktop.on(window);
        let [end, wait] = &self.buttons;
        let ends = cx.listener(|dialog, _, _, cx| dialog.desktop.read(cx).end(dialog.window));
        let waits = cx.listener(|dialog, _, _, cx| dialog.desktop.read(cx).wait_for(dialog.window));
        let buttons = [
            dialog::button(words::FORCE_QUIT, end, &style, window, ends),
            dialog::button(words::WAIT, wait, &style, window, waits),
        ];
        dialog::card(self.texts.clone(), buttons, &style)
            .track_focus(&self.all)
            .on_key_down(cx.listener(|dialog, event, window, cx| dialog.key(event, window, cx)))
    }
}
