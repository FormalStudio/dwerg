//! Finds settings by their words, and by the names that GNOME has for them.

use crate::record::{Kind, Record, records};

/// The settings that have every word of a text, the best first: in their label or their other words, then in their key or
/// GNOME's name, and then in what they do.
pub fn search(text: &str) -> Vec<&'static Record> {
    if let Some(name) = of_command(text) {
        return records().iter().filter(|record| record.about.more.gnome.contains(&&*name)).collect();
    }
    let words: Vec<_> = text.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let rank = |record: &Record| {
        let label = [record.about.label, record.about.more.words].join(" ").to_lowercase();
        let names = [&[&*record.key], record.about.more.gnome].concat().join(" ").to_lowercase();
        let help = [record.help, record.about.more.note].join(" ").to_lowercase();
        let places = words.iter().map(|word| {
            if label.split_whitespace().any(|part| part.starts_with(&**word)) {
                Some(0)
            } else if names.split([' ', '.', '-']).any(|part| part.starts_with(&**word)) || names.contains(&**word) {
                Some(1)
            } else {
                help.contains(&**word).then_some(2)
            }
        });
        // The label itself, as far as it is written, comes before all, and so does what can be chosen.
        let whole = words.join(" ");
        let is_choice =
            matches!(&record.form.kind, Kind::Choice(all) if all.iter().any(|one| one.label.to_lowercase() == whole));
        let is_label = label.starts_with(&whole) || is_choice;
        // What is for every app comes before the same for one.
        Some((!is_label, places.sum::<Option<u32>>()?, record.key.contains('*')))
    };
    let mut found: Vec<_> = records().iter().filter_map(|record| Some((rank(record)?, record))).collect();
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().map(|(_, record)| record).collect()
}

/// GNOME's name in what a guide says to type: `gsettings set org.gnome.desktop.interface color-scheme prefer-dark`, or a
/// path of `dconf`'s.
fn of_command(text: &str) -> Option<String> {
    let mut words = text.split_whitespace().skip_while(|word| ["$", "sudo"].contains(word)).peekable();
    if words.next_if_eq(&"gsettings").is_some() {
        return Some([words.nth(1)?, words.next()?].join(" "));
    }
    let path =
        text.split_whitespace().map(|word| word.trim_matches(['"', '\''])).find(|word| word.starts_with("/org/"))?;
    let (folder, key) = path.rsplit_once('/')?;
    Some(format!("{} {key}", folder[1..].replace('/', ".")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guides_for_gnome_and_plain_words_find_a_setting() {
        for (text, key) in [
            ("workspace display names", "workspaces.names"),
            ("button-layout", "windows.buttons"),
            ("minimize", "keys.minimise"),
            ("minimize button", "windows.buttons"),
            ("gsettings set org.gnome.desktop.wm.keybindings close \"['<Super>q']\"", "keys.close"),
            ("gsettings set org.gnome.mutter overlay-key ''", "keys.super"),
            ("/org/gnome/settings-daemon/plugins/media-keys/volume-up-static", "keys.volume-up"),
            (
                "dconf write /org/gnome/desktop/peripherals/touchpad/click-method \"'areas'\"",
                "touchpad.secondary-click",
            ),
            ("gsettings set org.gnome.desktop.input-sources xkb-options \"['caps:escape']\"", "keyboard.options"),
            ("tile left", "keys.tile-left"),
            ("title bar buttons", "windows.buttons"),
            ("org.gnome.desktop.interface color-scheme", "appearance.style"),
            ("DARK", "appearance.style"),
            ("windows.round-corners", "windows.round-corners"),
            ("favorite", "dock.pinned"),
            ("night light", "night-light.when"),
            ("transparency", "appearance.blur"),
            ("gsettings set org.gnome.desktop.interface color-scheme 'prefer-dark'", "appearance.style"),
            ("$ gsettings get org.gnome.desktop.interface icon-theme", "appearance.icons"),
            ("/org/gnome/desktop/interface/clock-format", "clock.format"),
            ("dconf write /org/gnome/mutter/dynamic-workspaces false", "workspaces.count"),
        ] {
            let found: Vec<_> = search(text).into_iter().map(|record| &*record.key).collect();
            assert_eq!(found.first(), Some(&key), "{text}: {found:?}");
        }
        assert!(search("").is_empty() && search("dark zebra").is_empty());
        assert!(search("gsettings set org.gnome.none some 1").is_empty() && search("gsettings").is_empty());
    }

    #[test]
    fn every_setting_is_found_by_its_key_and_its_label() {
        for record in records() {
            for text in [&*record.key, record.about.label] {
                assert!(search(text).iter().any(|found| found.key == record.key), "{text}");
            }
        }
    }
}
