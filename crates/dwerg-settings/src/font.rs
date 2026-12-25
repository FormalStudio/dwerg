//! Fonts as Pango writes them, which is how GNOME and the settings file have them: `Inter Semi-Bold 10.5`.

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

/// The first family of a font, and its size in points where it says one.
pub(crate) fn read(font: &str) -> (String, Option<f64>) {
    // Variations and features of the font come last.
    let mut words: Vec<_> = font.split(['@', '#']).next().unwrap_or_default().split_whitespace().collect();
    let points = |word: &str| match word.strip_suffix("px") {
        Some(pixels) => pixels.parse().ok().map(|pixels: f64| pixels * 0.75),
        None => word.parse().ok(),
    };
    let size = words.last().and_then(|word| points(word)).filter(|size| size.is_finite() && *size > 0.);
    if size.is_some() {
        words.pop();
    }
    let name = words.join(" ");
    // With a comma the families end there, and a word before it is a part of the name.
    if let Some((family, _)) = name.split_once(',') {
        return (family.trim().into(), size);
    }
    let is_style = |word: &&&str| STYLES.contains(&&*word.replace('-', "").to_lowercase());
    let styles = words.iter().skip(1).rev().take_while(is_style).count();
    (words[..words.len() - styles].join(" "), size)
}

#[cfg(test)]
mod tests {
    use super::read;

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
            assert_eq!(read(font), (family.into(), size), "{font}");
        }
    }
}
