//! Who can log in, from the system's list of users.

use std::{ffi::CStr, path::Path};

/// Somebody the login screen offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    /// The number of the user.
    pub id: u32,
    /// What they log in with.
    pub login: String,
    /// Their name, or the same.
    pub name: String,
}

/// Numbers of people, from `login.defs(5)`. The one behind them is of nobody.
const PEOPLE: std::ops::RangeInclusive<u32> = 1000..=60_000;

impl Person {
    /// The first letters of their first and last names.
    pub fn initials(&self) -> String {
        let mut words = self.name.split_whitespace();
        let ends = [words.next(), words.next_back()];
        ends.into_iter().flatten().filter_map(|word| word.chars().next()).flat_map(char::to_uppercase).collect()
    }
}

/// Everybody who can, by name. The list can come from a server, so it belongs on a thread that may wait.
pub fn everybody() -> Vec<Person> {
    let mut found = Vec::new();
    // SAFETY: nothing else in this process reads the list, and each entry is copied before the next one is asked for.
    unsafe {
        libc::setpwent();
        while let Some(entry) = libc::getpwent().as_ref() {
            let text = |text: *const libc::c_char| {
                if text.is_null() { String::new() } else { CStr::from_ptr(text).to_string_lossy().into_owned() }
            };
            let full = text(entry.pw_gecos);
            found.extend(person(entry.pw_uid, text(entry.pw_name), &full, &text(entry.pw_shell)));
        }
        libc::endpwent();
    }
    in_order(found)
}

fn person(id: u32, login: String, full: &str, shell: &str) -> Option<Person> {
    let shell = Path::new(shell).file_name().unwrap_or_default();
    if !PEOPLE.contains(&id) || shell == "nologin" || shell == "false" {
        return None;
    }
    let full = full.split(',').next().unwrap_or_default().trim();
    Some(Person { id, name: if full.is_empty() { login.clone() } else { full.to_owned() }, login })
}

fn in_order(mut people: Vec<Person>) -> Vec<Person> {
    people.sort_by_cached_key(|person| (person.name.to_lowercase(), person.login.clone()));
    people.dedup_by(|a, b| a.id == b.id);
    people
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_people_who_can_log_in_are_offered() {
        let is = |id, shell| person(id, "a".into(), "", shell).is_some();
        assert!(is(1000, "/bin/zsh") && is(1000, "") && is(60_000, "/bin/sh"));
        assert!(!is(0, "/bin/sh") && !is(962, "/bin/sh") && !is(65_534, "/bin/sh"));
        assert!(!is(1000, "/usr/bin/nologin") && !is(1000, "/sbin/nologin") && !is(1000, "/bin/false"));
    }

    #[test]
    fn a_person_has_a_name_and_its_initials() {
        let of = |full| person(1000, "kai".into(), full, "/bin/sh").unwrap();
        for (full, name, initials) in [
            ("Kai van der Berg,Room 1,,", "Kai van der Berg", "KB"),
            ("Ámbar", "Ámbar", "Á"),
            ("ßa ñu", "ßa ñu", "SSÑ"),
            (" ,1", "kai", "K"),
            ("", "kai", "K"),
        ] {
            assert_eq!((of(full).name.as_str(), of(full).initials().as_str()), (name, initials));
        }
    }

    #[test]
    fn they_are_in_the_order_of_their_names() {
        let people = [("b", "Zoe"), ("c", "ana"), ("a", "Zoe")]
            .into_iter()
            .zip(1000..)
            .map(|((login, name), id)| person(id, login.into(), name, "/bin/sh").unwrap());
        let logins: Vec<_> = in_order(people.collect()).into_iter().map(|person| person.login).collect();
        assert_eq!(logins, ["c", "a", "b"]);
    }
}
