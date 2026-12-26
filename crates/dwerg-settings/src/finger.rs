/// Whether a reader of fingerprints is Apple's, by the name that fprintd has for it. It is called "Touch ID" then, and every
/// other one by what it reads.
pub fn is_touch_id(name: &str) -> bool {
    name.contains("Apple")
}
