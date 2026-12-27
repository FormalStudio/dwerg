//! Fonts as Pango writes them, which is how GNOME and the settings file have them: `Inter Semi-Bold 10.5`.

use std::fmt;

/// Pango's words for a style, without their dashes.
const STYLES: [&str; 36] = [
    "normal",
    "roman",
    "oblique",
    "italic",
    "smallcaps",
    "thin",
    "ultralight",
    "extralight",
    "light",
    "semilight",
    "demilight",
    "book",
    "regular",
    "medium",
    "semibold",
    "demibold",
    "bold",
    "ultrabold",
    "extrabold",
    "heavy",
    "black",
    "ultraheavy",
    "extraheavy",
    "ultrablack",
    "extrablack",
    "ultracondensed",
    "extracondensed",
    "condensed",
    "semicondensed",
    "semiexpanded",
    "expanded",
    "extraexpanded",
    "ultraexpanded",
    "unicase",
    "titlecaps",
    "petitecaps",
];

/// A font as Pango writes one: `Inter Semi-Bold 10.5`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Font {
    /// Its family, or more of them with commas between, for letters that the first does not have.
    pub families: String,
    /// The words for its weight and slope, or none for an upright regular one.
    pub style: String,
    /// Its size in points, where it says one.
    pub size: Option<f64>,
    /// Variations and features, as they are written: `@wght=450`.
    pub more: String,
}

impl Font {
    /// Reads one. Anything is one.
    pub fn read(font: &str) -> Self {
        let (words, more) = font.split_at(font.find(['@', '#']).unwrap_or(font.len()));
        let mut words: Vec<_> = words.split_whitespace().collect();
        let points = |word: &str| match word.strip_suffix("px") {
            Some(pixels) => pixels.parse().ok().map(|pixels: f64| pixels * 0.75),
            None => word.parse().ok(),
        };
        let size = words.last().and_then(|word| points(word)).filter(|size| size.is_finite() && *size > 0.);
        if size.is_some() {
            words.pop();
        }
        // With a comma the families end there, and a word before it is a part of the name.
        let first = words.iter().rposition(|word| word.ends_with(',')).map_or(1, |at| at + 1);
        let is_style = |word: &&&str| STYLES.contains(&&*word.replace('-', "").to_lowercase());
        let styles = words.iter().skip(first).rev().take_while(is_style).count();
        let (families, style) = words.split_at(words.len() - styles);
        let families = families.join(" ").trim_end_matches(',').to_owned();
        Self { families, style: style.join(" "), size, more: more.trim().into() }
    }

    /// Its first family.
    pub fn family(&self) -> &str {
        self.families.split(',').next().unwrap_or_default().trim()
    }
}

impl fmt::Display for Font {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.families)?;
        // Without it the last word of such a name is read as a style or a size.
        if Self::read(&self.families).families != self.families {
            f.write_str(",")?;
        }
        let size = self.size.map(|size| size.to_string());
        for part in [Some(&self.style), size.as_ref(), Some(&self.more)].into_iter().flatten() {
            if !part.is_empty() {
                write!(f, " {part}")?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Font;

    #[test]
    fn a_font_is_a_family_and_a_size() {
        for (font, family, size) in [
            ("Adwaita Sans 11", "Adwaita Sans", Some(11.)),
            ("Cantarell Bold Italic 10.5", "Cantarell", Some(10.5)),
            ("Inter Semi-Bold 12px", "Inter", Some(9.)),
            ("Inter Variable 11 @wght=450", "Inter Variable", Some(11.)),
            ("Inter, Noto Sans 12", "Inter", Some(12.)),
            ("Archivo Black, 12", "Archivo Black", Some(12.)),
            ("Black", "Black", None),
            ("Monospace", "Monospace", None),
            ("Geist -3", "Geist -3", None),
            ("11", "", Some(11.)),
            ("", "", None),
        ] {
            let read = Font::read(font);
            assert_eq!((read.family(), read.size), (family, size), "{font}");
        }
    }

    #[test]
    fn a_font_is_written_so_that_it_is_read_the_same() {
        for font in [
            "Adwaita Sans 11",
            "Cantarell Bold Italic 10.5",
            "Inter Variable Medium 11 @wght=450",
            "Inter, Noto Sans Bold 12 #ss01,tnum",
            "Archivo Black, 12",
            "Archivo Black, Bold 12",
            "Source Sans 3, 11",
            "Monospace",
            "",
        ] {
            assert_eq!(Font::read(font).to_string(), font);
        }
        assert_eq!(Font::read("Inter, Noto Sans Bold 12").style, "Bold");
        assert_eq!(
            Font { families: "Arial Black".into(), size: Some(9.), ..Font::default() }.to_string(),
            "Arial Black, 9"
        );
    }
}
