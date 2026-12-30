//! Feedback while choosing a keyring password.

use dwerg_setup::{Strength, strength};

pub fn hint(password: &str, confirmation: &str) -> &'static str {
    if !confirmation.is_empty() && password != confirmation {
        return "Passwords don’t match";
    }
    if password.is_empty() {
        return "Use several words or at least 8 characters";
    }
    match strength(password, &[]).0 {
        Strength::Weak => "Weak password. Try a longer phrase",
        Strength::Fair => "Fair password",
        Strength::Good => "Good password",
        Strength::Strong => "Strong password",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mismatch_takes_priority_over_strength() {
        assert!(hint("abc", "").contains("Weak"));
        assert!(hint("abc", "ab").contains("match"));
        assert_eq!(hint("abc", "abc"), hint("abc", ""));
    }
}
