//! Text that other programs have written.

/// In one line, without control characters and what can not be seen or turns the text after it round.
pub fn one_line(text: &str) -> String {
    let is_hidden = |letter: &char| {
        letter.is_control()
            || matches!(letter, '\u{ad}' | '\u{61c}' | '\u{200b}' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}' | '\u{feff}')
    };
    let spaced = text.chars().map(|letter| if letter.is_whitespace() { ' ' } else { letter });
    let text: String = spaced.filter(|letter| !is_hidden(letter)).collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What another program has written, in one line that turns nothing round. Of a longer one the middle is left out, since
/// a command or the name of a file can have what matters at its end.
pub fn clean(text: &str, longest: usize) -> String {
    let line = one_line(text);
    let letters = line.chars().count();
    if letters <= longest {
        return line;
    }
    let half = longest / 2;
    let part = |from| line.chars().skip(from).take(half).collect::<String>();
    let (start, end) = (part(0), part(letters - half));
    format!("{} \u{2026} {}", start.trim_end(), end.trim_start())
}
