//! What the user writes at the lock.

use zeroize::{Zeroize, Zeroizing};

use super::wire::LONGEST_ANSWER;

/// A text that is only added to at its end, is never copied by growing, and is wiped when it is gone.
pub struct Secret(Zeroizing<String>);

impl Default for Secret {
    fn default() -> Self {
        Self(Zeroizing::new(String::with_capacity(LONGEST_ANSWER)))
    }
}

impl Secret {
    /// Adds what a key writes, unless it is no text or there is no room for it.
    pub fn write(&mut self, text: &str) {
        if self.0.len() + text.len() <= LONGEST_ANSWER && !text.chars().any(char::is_control) {
            self.0.push_str(text);
        }
    }

    /// Takes the last character away.
    pub fn erase(&mut self) {
        if let Some((at, last)) = self.0.char_indices().next_back() {
            // `pop` would leave it in the memory behind.
            self.0.replace_range(at.., &"\0".repeat(last.len_utf8()));
            self.0.truncate(at);
        }
    }

    pub fn clear(&mut self) {
        self.0.zeroize();
    }

    pub fn text(&self) -> &str {
        &self.0
    }

    /// Takes it out.
    pub fn take(&mut self) -> Zeroizing<String> {
        std::mem::take(self).0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_never_moves_and_leaves_nothing_behind() {
        let mut secret = Secret::default();
        let place = secret.text().as_ptr();
        "aé\u{1f600}".chars().for_each(|c| secret.write(c.encode_utf8(&mut [0; 4])));
        secret.write("\n");
        secret.write("\u{1b}");
        assert_eq!(secret.text(), "aé\u{1f600}");
        secret.erase();
        secret.erase();
        assert_eq!(secret.text(), "a");
        // SAFETY: that much was reserved, and the first bytes of it were written.
        assert_eq!(unsafe { std::slice::from_raw_parts(place, 7) }, b"a\0\0\0\0\0\0");
        for _ in 0..2 * LONGEST_ANSWER {
            secret.write("é");
        }
        assert_eq!((secret.text().len(), secret.text().as_ptr()), (LONGEST_ANSWER, place));
        secret.clear();
        secret.erase();
        assert_eq!((secret.text(), secret.text().as_ptr()), ("", place));
    }
}
