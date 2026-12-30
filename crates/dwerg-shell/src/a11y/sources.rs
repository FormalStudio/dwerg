use dwerg_services::engines::{self, Engines};
use dwerg_settings::Settings;
use dwerg_ui::gpui::{App, AppContext, Entity, SharedString, Task};

use crate::{
    menu::Row,
    model::{Desktop, Layout},
    popup::{Popup, Under, sheet},
    surface::Modifiers,
};

#[derive(Default)]
pub(crate) struct Sources {
    methods: Vec<(String, Layout)>,
    active: Option<usize>,
    discovery: Option<Task<()>>,
    popup: Option<Entity<Popup>>,
}

impl Sources {
    pub fn shown(&self, desktop: &Desktop) -> Option<Layout> {
        if let Some((_, layout)) = self.active.and_then(|index| self.methods.get(index)) {
            return Some(layout.clone());
        }
        desktop.layout().filter(|_| desktop.layouts.len() > 1 || !self.methods.is_empty()).cloned()
    }
    pub fn available(&self) -> bool {
        !self.methods.is_empty()
    }
}

pub(super) fn set(desktop: &Entity<Desktop>, settings: &Settings, cx: &mut App) {
    let ids = settings.keyboard.input_methods.clone();
    desktop.update(cx, |desktop, cx| {
        desktop.sources.discovery = None;
        desktop.sources.methods.clear();
        desktop.sources.active = None;
        cx.notify();
    });
    if ids.is_empty() {
        return;
    }
    let to = desktop.downgrade();
    let discovery = cx.spawn(async move |cx| {
        let found = cx.background_spawn(async { Engines::read() }).await;
        let methods: Vec<_> = ids
            .into_iter()
            .filter_map(|id| {
                let (_, name) = found.choices.iter().find(|(key, _)| key == &id)?;
                let short = name.chars().take(3).collect::<String>().into();
                Some((id, Layout { short, name: name.clone().into() }))
            })
            .collect();
        let Some(framework) = found.framework.filter(|_| !methods.is_empty()) else { return };
        to.update(cx, |desktop, cx| {
            desktop.sources.methods = methods;
            cx.notify();
        })
        .ok();
        let (tx, rx) = async_channel::unbounded();
        let _watch = cx.background_spawn(async move {
            if let Err(error) = engines::follow(framework, |id| tx.try_send(id).is_ok()).await {
                tracing::debug!("cannot follow input method changes: {error}");
            }
        });
        while let Ok(id) = rx.recv().await {
            if to
                .update(cx, |desktop, cx| {
                    let sources = &mut desktop.sources;
                    let active = sources.methods.iter().position(|(key, _)| *key == id);
                    if sources.active != active {
                        sources.active = active;
                        cx.notify();
                    }
                })
                .is_err()
            {
                break;
            }
        }
    });
    desktop.update(cx, |desktop, _| desktop.sources.discovery = Some(discovery));
}

pub(crate) fn cycle(desktop: &Entity<Desktop>, by: i32, cx: &mut App) {
    let data = desktop.read(cx);
    let at = data.sources.active.map_or(data.layout, |n| data.layouts.len() + n);
    let count = data.layouts.len() + data.sources.methods.len();
    if count > 0 {
        choose(desktop, (at as i32 + by).rem_euclid(count as i32) as usize, cx);
    }
}

fn choose(desktop: &Entity<Desktop>, index: usize, cx: &mut App) {
    let data = desktop.read(cx);
    let engine = index.checked_sub(data.layouts.len());
    let old = data.sources.active.and_then(|i| data.sources.methods.get(i));
    let name = data.layouts.get(index).map(|layout| layout.short.to_string()).unwrap_or_default();
    let method = match engine {
        None => {
            data.select_layout(index);
            old.map(|(id, _)| if id.starts_with("ibus:") { "ibus:".to_owned() } else { "fcitx5:".to_owned() })
        }
        Some(i) => data.sources.methods.get(i).map(|(id, _)| id.clone()),
    };
    let Some(method) = method else { return };
    let to = desktop.downgrade();
    cx.spawn(async move |cx| {
        let result = cx.background_spawn(async move { engines::select(&method, &name).await }).await;
        if let Err(error) = result {
            tracing::warn!("cannot switch input method: {error}");
            return;
        }
        to.update(cx, |desktop, cx| {
            desktop.sources.active = engine;
            cx.notify();
        })
        .ok();
    })
    .detach();
}

pub(crate) fn menu(desktop: Entity<Desktop>, under: Under, by_key: bool, cx: &mut App) {
    let popup =
        desktop.update(cx, |data, cx| data.sources.popup.get_or_insert_with(|| cx.new(|_| Popup::default())).clone());
    if popup.read(cx).is_open() {
        return popup.read(cx).close();
    }
    cx.defer(move |cx| {
        let data = desktop.read(cx);
        let selected = data.sources.active.map_or(data.layout, |n| data.layouts.len() + n);
        let methods = data.sources.methods.iter().map(|(_, layout)| layout);
        let rows = data
            .layouts
            .iter()
            .chain(methods)
            .enumerate()
            .map(|(i, layout)| {
                let desktop = desktop.clone();
                Row::one_of(layout.name.clone(), i == selected, move |cx| choose(&desktop, i, cx))
            })
            .collect();
        let sheet = under.bar.window().update(cx, |_, window, cx| sheet(vec![rows], &desktop, window, cx));
        let result = sheet.and_then(|sheet| {
            popup.update(cx, |popup, cx| popup.open("sources", "Input Sources".into(), sheet, Some(under), by_key, cx))
        });
        if let Err(error) = result {
            tracing::warn!("cannot open input sources: {error}");
        }
    });
}

pub(crate) fn sticky(latched: u32, locked: u32) -> Option<(SharedString, SharedString)> {
    let mut keys = Vec::new();
    let mut names = Vec::new();
    for (bit, name) in
        [(Modifiers::Shift, "Shift"), (Modifiers::Ctrl, "Ctrl"), (Modifiers::Alt, "Alt"), (Modifiers::Super, "Super")]
    {
        if locked & bit.bits() != 0 {
            keys.push(format!("{name} ×2"));
            names.push(format!("{name} locked"));
        } else if latched & bit.bits() != 0 {
            keys.push(name.to_owned());
            names.push(format!("{name} latched"));
        }
    }
    (!keys.is_empty()).then(|| (keys.join("  ").into(), names.join(", ").into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sticky_keys_say_which_hold_for_one_press() {
        let (seen, read) = sticky(1, 2).unwrap();
        assert_eq!(&*seen, "Shift  Ctrl ×2");
        assert_eq!(&*read, "Shift latched, Ctrl locked");
        assert_eq!(sticky(0, 0), None);
    }
}
