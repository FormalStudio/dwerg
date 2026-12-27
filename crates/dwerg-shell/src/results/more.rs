//! Rows under the apps. Each carries its own destination, including when two labels are alike.

use dwerg_services::machine::{
    Ask,
    session::{Able, End},
};
use dwerg_ui::{
    gpui::{
        App, ClipboardItem, Context, Div, InteractiveElement, ParentElement, Pixels, Role, SharedString,
        StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
    },
    style::{Style, Type},
};
use nd_adwaita::{Glyph, glyph};
use nd_icons::Icon;

use super::{
    Results, calc,
    index::{Words, fold},
    system::System,
    turns,
};
use crate::{
    dialogs::end,
    model::{Overview, Wanted},
    search::Search,
    words,
};

pub(super) struct Row {
    label: SharedString,
    detail: SharedString,
    action: Action,
}

#[derive(Clone, Copy)]
enum Action {
    System(System),
    Copy,
    Setting { key: &'static str, file: bool },
}

impl Row {
    pub(super) fn exact(&self, query: &str) -> bool {
        match self.action {
            Action::System(action) => action.names().contains(&query),
            _ => fold(&self.label) == query,
        }
    }

    pub(super) fn system(&self) -> Option<System> {
        match self.action {
            Action::System(action) => Some(action),
            _ => None,
        }
    }

    pub(super) fn answer(&self) -> bool {
        matches!(self.action, Action::Copy)
    }
}

struct Setting {
    label: &'static str,
    detail: &'static str,
    key: &'static str,
    file: bool,
    words: Words,
    help: String,
}

fn settings() -> &'static [Setting] {
    use std::sync::OnceLock;
    static SETTINGS: OnceLock<Vec<Setting>> = OnceLock::new();
    SETTINGS.get_or_init(|| {
        let mut settings = Vec::new();
        let mut pages = Vec::new();
        // One that waits for a part of the desktop has no place in Settings yet.
        for record in dwerg_settings::records().iter().filter(|record| record.about.more.waits.is_none()) {
            let about = record.about;
            let page = about.page;
            if !pages.contains(&page) {
                pages.push(page);
                settings.push(Setting {
                    file: false,
                    label: page.title(),
                    detail: words::SETTINGS,
                    key: page.id(),
                    words: Words::new(page.title(), page.id()),
                    help: String::new(),
                });
            }
            let more = about.more;
            let other = format!("{} {} {}", record.key, more.words, more.gnome.join(" "));
            let file = about.level == dwerg_settings::Level::File;
            let detail = if file { words::OPEN_SETTINGS_FILE } else { page.title() };
            settings.push(Setting {
                label: about.label,
                file,
                detail,
                key: &record.key,
                words: Words::new(about.label, &other),
                help: fold(&format!("{} {}", record.help, more.note)),
            });
        }
        settings
    })
}

fn system_row(action: System) -> Row {
    let label = match action {
        System::Lock => words::LOCK,
        System::End(End::LogOut) => words::LOG_OUT_ASKS,
        System::End(End::Restart) => words::RESTART_ASKS,
        System::End(End::PowerOff) => words::POWER_OFF_ASKS,
        System::Suspend => words::SUSPEND,
    };
    Row { label: label.into(), detail: words::SYSTEM.into(), action: Action::System(action) }
}

pub(super) fn find(text: &str, query: &str, able: Option<&Able>) -> Vec<Row> {
    if let Some(value) = calc::calculate(text) {
        return vec![Row { label: value.into(), detail: words::COPY_RESULT.into(), action: Action::Copy }];
    }
    if query.is_empty() {
        return Vec::new();
    }
    let mut matched: Vec<_> = settings()
        .iter()
        .filter_map(|s| {
            let score = if text.eq_ignore_ascii_case(s.key) { 110 } else { s.words.score_with_help(query, &s.help)? };
            Some((-score, s))
        })
        .collect();
    matched.sort_by_key(|(score, _)| *score);
    let settings = matched.into_iter().map(|(_, setting)| Row {
        label: setting.label.into(),
        detail: setting.detail.into(),
        action: Action::Setting { key: setting.key, file: setting.file },
    });
    let mut rows: Vec<_> = System::matching(query, able).map(system_row).collect();
    let first = rows.len();
    rows.extend(settings);
    // For "power" the page is a better match than the action "Power Off".
    if first > 0
        && rows.get(first).is_some_and(|row| row.exact(query))
        && !rows[..first].iter().any(|row| row.exact(query))
    {
        rows[..=first].rotate_right(1);
    }
    rows
}

impl Results {
    pub(super) fn take(&self, index: usize, cx: &mut App) {
        let Some(row) = self.more.get(index) else { return };
        match row.action {
            Action::System(action) => {
                self.desktop.read(cx).show(Overview::Closed);
                match action {
                    System::Lock => self.desktop.read(cx).lock(),
                    System::Suspend => self.machine.update(cx, |machine, cx| machine.ask(Ask::Suspend, cx)),
                    System::End(which) => self.desktop.update(cx, |_, cx| cx.emit(Wanted(end::name(which).into()))),
                }
            }
            Action::Setting { key, file } => self.apps.update(cx, |apps, cx| apps.setting(key, file, cx)),
            Action::Copy => {
                cx.write_to_clipboard(ClipboardItem::new_string(row.label.to_string()));
                self.desktop.read(cx).show(Overview::Closed);
            }
        }
    }

    pub(super) fn rows(&self, wide: Pixels, high: Pixels, style: &Style, cx: &Context<Search>) -> Div {
        let ink = style.shell.text;
        let width = (wide - px(24.)).min(style.em(620.)).max(px(1.));
        let height = style.em(52.);
        let count = (((high - px(36.)) / height).floor() as usize).clamp(1, 4);
        let start = self.selected.saturating_sub(self.found.len()) / count * count;
        let mut section = div().absolute().bottom(px(0.)).h(high).w(width).left((wide - width) / 2.);
        for (i, row) in self.more.iter().enumerate().skip(start).take(count) {
            let selected = self.selected == self.found.len() + i;
            let symbol = match row.action {
                Action::System(System::Lock) => Glyph::symbolic(Icon::Lock, "system-lock-screen-symbolic"),
                Action::System(System::Suspend) => Glyph::symbolic(Icon::Moon, "weather-clear-night-symbolic"),
                Action::System(System::End(End::LogOut)) => Glyph::symbolic(Icon::Circle, "system-log-out-symbolic"),
                Action::System(System::End(End::PowerOff)) => Glyph::symbolic(Icon::Circle, "system-shutdown-symbolic"),
                Action::System(System::End(End::Restart)) => Glyph::symbolic(Icon::Circle, "system-reboot-symbolic"),
                Action::Setting { .. } => Glyph::symbolic(Icon::Settings, "preferences-system-symbolic"),
                Action::Copy => Glyph::symbolic(Icon::Copy, "edit-copy-symbolic"),
            };
            let line = style
                .row()
                .id(("result", i))
                .role(Role::Button)
                .aria_label(row.label.clone())
                .aria_selected(selected)
                .w_full()
                .h(height)
                .px(style.em(16.))
                .gap(style.em(12.))
                .rounded(style.em(14.))
                .border_2()
                .border_color(ink.opacity(0.))
                .when(selected, |d| d.bg(ink.opacity(0.13)).border_color(style.shell.focus))
                .when(!selected, |d| d.hover(|h| h.bg(ink.opacity(0.09))))
                .active(|d| d.bg(ink.opacity(0.22)))
                .child(glyph(symbol, style.em(20.), ink, nd_adwaita::button::STROKE))
                .child(style.text(div(), Type::Title).child(row.label.clone()))
                .child(div().flex_1())
                .child(style.text(div(), Type::Caption).text_color(ink.opacity(0.7)).child(row.detail.clone()))
                .on_click(cx.listener(move |view, _, _, cx| view.results.take(i, cx)));
            section = section.child(line);
        }
        if self.more.len() > count {
            section = section
                .child(turns(self.found.len(), start, count, self.more.len(), style, cx).top(height * count as f32));
        }
        section
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Able {
        Able { power_off: true, restart: true, suspend: Some(Vec::new()) }
    }

    #[test]
    fn only_what_the_machine_can_do_is_offered() {
        for word in ["restart", "sleep", "power off"] {
            let rows = find(word, word, Some(&Able::default()));
            assert!(!rows.iter().any(|row| matches!(row.action, Action::System(_))));
        }
    }

    #[test]
    fn system_words_select_their_row_only_when_offered() {
        for (word, action) in [
            ("lock screen", System::Lock),
            ("lock", System::Lock),
            ("sign out", System::End(End::LogOut)),
            ("logout", System::End(End::LogOut)),
            ("log out", System::End(End::LogOut)),
            ("reboot", System::End(End::Restart)),
            ("restart", System::End(End::Restart)),
            ("shutdown", System::End(End::PowerOff)),
            ("shut down", System::End(End::PowerOff)),
            ("switch off", System::End(End::PowerOff)),
            ("power off", System::End(End::PowerOff)),
            ("sleep", System::Suspend),
            ("suspend", System::Suspend),
        ] {
            let hidden = find(word, word, None);
            assert!(!hidden.iter().any(|row| matches!(row.action, Action::System(_))));
            let rows = find(word, word, Some(&all()));
            assert!(matches!(rows[0].action, Action::System(a) if a == action), "{word}");
            assert!(rows[0].exact(word));
            assert_eq!(rows[0].label.ends_with('…'), matches!(action, System::End(_)));
        }
    }

    #[test]
    fn short_prefixes_leave_apps_and_exact_settings_first() {
        assert_eq!(System::matching("l", Some(&all())).count(), 0);
        let rows = find("lo", "lo", Some(&all()));
        assert!(matches!(rows[0].action, Action::System(System::Lock)));
        assert!(!rows[0].exact("lo"));
        let rows = find("power", "power", Some(&all()));
        assert!(matches!(rows[0].action, Action::Setting { key: "power", .. }));
        assert!(matches!(rows[1].action, Action::System(System::End(End::PowerOff))));
    }

    #[test]
    fn only_long_word_prefixes_find_settings_by_help() {
        let found = |query: &str, key: &str| {
            settings().iter().any(|s| s.key == key && s.words.score_with_help(query, &s.help).is_some())
        };
        // The size of the pointer, in logical pixels.
        for short in ["the", "of", "log", "ogic"] {
            assert!(!found(short, "appearance.cursor-size"), "{short}");
        }
        for word in ["logi", "logical", "cursor pixels"] {
            assert!(found(word, "appearance.cursor-size"), "{word}");
        }
        assert!(found("affects", "appearance.blur"));
        assert!(!found("ffects", "appearance.blur"));
    }
}
