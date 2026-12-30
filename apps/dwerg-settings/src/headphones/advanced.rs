//! Only controls which have a reading from the device are offered.
use std::{cell::Cell, collections::BTreeMap, mem::discriminant, rc::Rc, time::Duration};

use dwerg_services::{
    headphones::{Headset, Noise, Setting},
    machine::Ask,
};
use nd::prelude::*;

use crate::{Model, network::toggled, prefs};

/// One draft per headset. Holding a slider never queues a stream of Bluetooth writes.
#[derive(Default)]
pub(crate) struct Drafts(BTreeMap<String, Rc<Cell<u8>>>);

impl Drafts {
    pub fn retain(&mut self, sets: &[Headset]) {
        self.0.retain(|path, _| sets.iter().any(|set| set.path == *path && adjustable(set)));
    }
}

fn adjustable(set: &Headset) -> bool {
    set.mode == Some(Noise::Adaptive)
        && set.advanced.adaptive.is_some()
        && !set.control_held
        && set.advanced.pending.is_none()
}

fn drag(model: &mut Model, path: String, to: u8, cx: &mut Context<Model>) {
    if !model.machine().known().headphones.iter().any(|set| set.path == path && adjustable(set)) {
        return;
    }
    if let Some(draft) = model.adaptive.0.get(&path) {
        draft.set(to);
    } else {
        let draft = Rc::new(Cell::new(to));
        model.adaptive.0.insert(path.clone(), draft.clone());
        settle(path, draft, cx);
    }
    cx.notify();
}

// One timer per moving thumb. Changing device, disconnecting or leaving Adaptive
// cancels the draft, even when the next connection has the same BlueZ path.
fn settle(path: String, draft: Rc<Cell<u8>>, cx: &mut Context<Model>) {
    let before = draft.get();
    let model = cx.weak_entity();
    nd::system::after(Duration::from_millis(100), move |cx| {
        let _ = model.update(cx, |model, cx| {
            if !model.adaptive.0.get(&path).is_some_and(|current| Rc::ptr_eq(current, &draft)) {
                return;
            }
            if draft.get() != before {
                return settle(path, draft, cx);
            }
            model.adaptive.0.remove(&path);
            let current = model.machine().known().headphones.iter().find(|set| set.path == path);
            if current.is_some_and(|set| adjustable(set) && set.advanced.adaptive != Some(before)) {
                model.ask(Ask::HeadphoneSetting(path, Setting::Adaptive(before)), cx);
            } else {
                cx.notify();
            }
        });
    });
}

pub(super) fn rows(set: &Headset, model: &Entity<Model>, cx: &App) -> Vec<AnyElement> {
    let machine = model.read(cx).machine();
    let request = machine.wanted(|ask| match ask {
        Ask::HeadphoneSetting(path, setting) if path == &set.path => Some(*setting),
        _ => None,
    });
    let advanced = set.advanced;
    let pending = advanced.pending.or(request);
    let disabled = pending.is_some() || set.control_held;
    let draft = model.read(cx).adaptive.0.get(&set.path);
    let help = |setting: Setting| {
        let same = |other: Setting| discriminant(&setting) == discriminant(&other);
        let refused = machine
            .refused(|ask| matches!(ask, Ask::HeadphoneSetting(path, value) if path == &set.path && same(*value)));
        if pending.is_some_and(same) {
            Some("Changing…".to_owned())
        } else if advanced.unanswered.is_some_and(same) || refused.is_some() {
            Some("The headphones did not answer. Try again.".to_owned())
        } else {
            None
        }
    };
    let mut rows = Vec::new();
    if let Some(value) = advanced.adaptive.filter(|_| set.mode == Some(Noise::Adaptive)) {
        let id = format!("headphones-adaptive-{}", set.path);
        let path = set.path.clone();
        let to = model.clone();
        let level = draft.map_or(value, |draft| draft.get());
        let slider = slider(id.clone(), f32::from(level))
            .label("Adaptive Level")
            .range(0.0..=100.0)
            .step(1.)
            .tab_stop(!disabled)
            .disabled(disabled)
            .w_full()
            .on_change(move |change: &SliderChanged, _, cx| {
                let value = change.value.round().clamp(0., 100.) as u8;
                to.update(cx, |model, cx| drag(model, path.clone(), value, cx));
            });
        let caption = |label| text(label).text_size(px(13.)).text_color(cx.theme().text.secondary);
        let labels = h_flex().w_full().justify_between().child(caption("More noise")).child(caption("Less noise"));
        let control = v_flex().w_full().gap(px(4.)).pb(px(6.)).child(slider).child(labels);
        rows.push(
            prefs::row(format!("{id}-row"), "Adaptive Level")
                .beside(Some(
                    text(format!("{level}%")).ml(px(8.)).text_color(cx.theme().text.secondary).into_any_element(),
                ))
                .help(help(Setting::Adaptive(value)))
                .below(control.into_any_element())
                .build(cx),
        );
    }
    let toggle = |key: &str, label: &'static str, value: bool, setting: fn(bool) -> Setting| {
        let id = format!("headphones-{key}-{}", set.path);
        let path = set.path.clone();
        let row = prefs::row(format!("{id}-row"), label).help(help(setting(value)));
        toggled(row, &id, label, value, disabled || draft.is_some(), model, move |on| {
            Ask::HeadphoneSetting(path.clone(), setting(on))
        })
        .build(cx)
    };
    if let Some(on) = advanced.personalised {
        rows.push(toggle("personalised", "Personalised Volume", on, Setting::Personalised));
    }
    if let Some(on) = advanced.one_bud {
        rows.push(toggle("one-bud", "Noise Cancelling with One AirPod", on, Setting::OneBud));
    }
    rows
}
