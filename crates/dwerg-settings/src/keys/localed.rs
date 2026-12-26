//! The keyboard of the whole system, which counts where the user has set none.

/// Where `localectl` writes it.
const FILE: &str = "/etc/X11/xorg.conf.d/00-keyboard.conf";

/// A keyboard in XKB's words.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SystemKeyboard {
    /// The layouts, each with its variant, which can be empty.
    pub layouts: Vec<(String, String)>,
    /// The options, with commas.
    pub options: Option<String>,
}

impl SystemKeyboard {
    /// That of this machine. Nothing where nobody has set it.
    pub fn of_this() -> Self {
        std::fs::read_to_string(FILE).map(|file| Self::read(&file)).unwrap_or_default()
    }

    /// Of the system's file for X11, `Option "XkbLayout" "es,us"`.
    fn read(file: &str) -> Self {
        let (mut layouts, mut variants, mut options) = ("", "", None);
        // Nothing that XKB is asked for can have a zero in it.
        for line in file.lines().filter(|line| !line.contains('\0')) {
            let mut words = line.split('"');
            let is_option = words.next().is_some_and(|word| word.trim() == "Option");
            let (Some(key), Some(value), true) = (words.next(), words.nth(1), is_option) else { continue };
            match key {
                "XkbLayout" => layouts = value,
                "XkbVariant" => variants = value,
                "XkbOptions" => options = Some(value.to_owned()),
                _ => {}
            }
        }
        let layouts = layouts.split(',').filter(|_| !layouts.is_empty()).map(ToString::to_string);
        let variants = variants.split(',').map(ToString::to_string).chain(std::iter::repeat(String::new()));
        Self { layouts: layouts.zip(variants).collect(), options }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_layout_of_the_system_is_read_from_its_file() {
        let file = "# Written by systemd-localed(8)\nSection \"InputClass\"\n        Identifier \"system-keyboard\"\n\
                    \x20       Option \"XkbLayout\" \"es,us\"\n        Option \"XkbVariant\" \",intl\"\n\
                    #       Option \"XkbLayout\" \"de\"\n        Option \"XkbOptions\" \"caps:escape\"\nEndSection\n";
        let layouts = [("es", ""), ("us", "intl")].map(|(layout, variant)| (layout.to_owned(), variant.to_owned()));
        let options = Some("caps:escape".to_owned());
        assert_eq!(SystemKeyboard::read(file), SystemKeyboard { layouts: layouts.into(), options });
        assert_eq!(SystemKeyboard::read("nothing \"of\" \"that\""), SystemKeyboard::default());
    }
}
