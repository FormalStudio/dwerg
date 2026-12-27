//! Who can log in, from the system's list of users.

use std::{
    ffi::{CStr, CString},
    io::ErrorKind,
    mem::MaybeUninit,
    path::Path,
    ptr::null_mut,
    sync::Arc,
};

use dwerg_curtain::{FACE, Look, Part};
use dwerg_ui::gpui::RenderImage;
use image::{Frame, RgbaImage};

/// Somebody the login screen offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    /// The number of the user.
    pub id: u32,
    /// What they log in with.
    pub login: String,
    /// Their name, or the same.
    pub name: String,
    /// What their session left with the curtain, if there was one.
    pub look: Option<Theirs>,
}

/// How somebody's desktop looks.
#[derive(Clone, Debug)]
pub struct Theirs {
    pub look: Look,
    pub face: Option<Arc<RenderImage>>,
}

impl PartialEq for Theirs {
    fn eq(&self, other: &Self) -> bool {
        self.look == other.look
    }
}

impl Eq for Theirs {}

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

/// GPUI has blue first, and something for how much is seen.
fn picture(pixels: &[u8]) -> Option<Arc<RenderImage>> {
    let pixels = pixels.as_chunks::<3>().0.iter().flat_map(|[r, g, b]| [*b, *g, *r, 255]).collect();
    Some(Arc::new(RenderImage::new(vec![Frame::new(RgbaImage::from_raw(FACE, FACE, pixels)?)])))
}

/// Adds what each of them has left with the curtain. It is on the same machine, so it is asked before anybody is shown, and no
/// more once it does not answer.
pub fn with_looks(mut people: Vec<Person>, socket: &Path) -> Vec<Person> {
    for person in &mut people {
        match dwerg_curtain::look(socket, person.id, Some(Part::Face)) {
            Ok((look, face)) => person.look = Some(Theirs { look, face: picture(&face) }),
            // It hangs up where there is nothing.
            Err(error)
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused | ErrorKind::TimedOut) =>
            {
                tracing::warn!("nobody has a picture: {error}");
                break;
            }
            Err(_) => {}
        }
    }
    people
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

/// The number of somebody who has written their name. PAM has just found the same entry, so nobody waits for it.
pub fn number_of(name: &str) -> Option<u32> {
    let name = CString::new(name).ok()?;
    let mut entry = MaybeUninit::uninit();
    let (mut texts, mut found) = (vec![0; 16 * 1024], null_mut());
    // SAFETY: all of these live until the call is over, and the length is that of the buffer. The entry is only read when it was
    // found, and is filled in then.
    unsafe {
        libc::getpwnam_r(name.as_ptr(), entry.as_mut_ptr(), texts.as_mut_ptr(), texts.len(), &raw mut found);
        found.as_ref().map(|found| found.pw_uid)
    }
}

fn person(id: u32, login: String, full: &str, shell: &str) -> Option<Person> {
    let shell = Path::new(shell).file_name().unwrap_or_default();
    if !PEOPLE.contains(&id) || shell == "nologin" || shell == "false" {
        return None;
    }
    let full = full.split(',').next().unwrap_or_default().trim();
    Some(Person { id, name: if full.is_empty() { login.clone() } else { full.to_owned() }, login, look: None })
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
    fn who_writes_their_name_has_a_number_too() {
        assert_eq!(number_of("root"), Some(0));
        assert_eq!((number_of("nobody-has-this-name"), number_of("a\0b")), (None, None));
    }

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
