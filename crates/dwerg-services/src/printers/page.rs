//! The page that shows whether a printer works: black, greys and the inks, with lines at the edges.

/// A PDF of one page of A4, which a printer with other paper scales. `name` is written on it, and what is not in Latin
/// letters is left out: the fonts that every printer has know no others.
pub(super) fn test(name: &str, when: &str) -> Vec<u8> {
    let plain = |text: &str| -> String {
        let known = text.chars().filter(|letter| (' '..='~').contains(letter));
        known.flat_map(|letter| ['\\'].into_iter().filter(move |_| "()\\".contains(letter)).chain([letter])).collect()
    };
    let mut draw = String::from("1 w 28.5 28.5 538 785 re S\n");
    draw += &format!(
        "BT /F 26 Tf 56 746 Td (Test page) Tj 0 -28 Td /F 13 Tf ({}) Tj 0 -18 Td ({}) Tj ET\n",
        plain(name),
        plain(when)
    );
    // Cyan, magenta, yellow and black, then red, green and blue, which two inks make.
    let inks = ["1 0 0 0", "0 1 0 0", "0 0 1 0", "0 0 0 1", "0 1 1 0", "1 0 1 0", "1 1 0 0"];
    for (at, ink) in inks.iter().enumerate() {
        draw += &format!("{ink} k {} 520 63 120 re f\n", 56 + at * 69);
    }
    for step in 0..11 {
        draw += &format!("0 0 0 {:.1} k {} 420 44 70 re f\n", f64::from(step) / 10., 56 + step * 44);
    }
    draw += "0 0 0 1 k\n";
    for (at, wide) in [0.25, 0.5, 1., 2., 4.].iter().enumerate() {
        draw += &format!("{wide} w 56 {} m 539 {} l S\n", 380 - at * 14, 380 - at * 14);
    }
    let mut below = 290;
    draw += "BT\n";
    for size in [7, 9, 11, 14, 18, 24] {
        draw += &format!("/F {size} Tf 1 0 0 1 56 {below} Tm (The quick brown fox jumps over the lazy dog) Tj\n");
        below -= size + 12;
    }
    draw += "ET\n";
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R /Resources << /Font << /F 5 0 R >> >> >>"
            .to_owned(),
        format!("<< /Length {} >>\nstream\n{draw}endstream", draw.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
    ];
    let (mut page, mut table) = (String::from("%PDF-1.4\n"), String::from("0000000000 65535 f \n"));
    for (at, object) in objects.iter().enumerate() {
        table += &format!("{:010} 00000 n \n", page.len());
        page += &format!("{} 0 obj\n{object}\nendobj\n", at + 1);
    }
    let (count, begin) = (objects.len() + 1, page.len());
    page += &format!("xref\n0 {count}\n{table}trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{begin}\n%%EOF\n");
    page.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_object_is_where_the_table_says() {
        let page = String::from_utf8(test("Front (desk) \\ ñ", "29 December 2026")).unwrap();
        assert!(page.contains(r"(Front \(desk\) \\ ) Tj"), "{page}");
        let begin: usize = page.split("startxref\n").nth(1).unwrap().lines().next().unwrap().parse().unwrap();
        let entries: Vec<_> = page[begin..].lines().skip(3).take(5).collect();
        for (at, entry) in entries.iter().enumerate() {
            assert_eq!(entry.len(), 19, "a line of the table has 20 bytes with its end");
            let object: usize = entry[..10].parse().unwrap();
            assert!(page[object..].starts_with(&format!("{} 0 obj\n", at + 1)), "{entry}");
        }
        let stream = page.split("stream\n").nth(1).unwrap().strip_suffix("end").unwrap();
        assert!(page.contains(&format!("/Length {} ", stream.len())));
    }
}
