//! Where the results of a search come from beside the desktop itself: the user's order, and who is not asked.

use toml::Value;

use crate::of_pin;

/// What stands for the user's files, which the desktop finds itself.
pub const FILES: &str = "files";

/// The app that finds files for GNOME. To ask it as well would show each file twice.
const FILES_OF_GNOME: &str = "org.gnome.Nautilus";

fn known(id: &str) -> &str {
    match of_pin(id) {
        FILES_OF_GNOME => FILES,
        id => id,
    }
}

/// All in their order, each with whether it is asked: those of `overview.providers`, also when they are not there, and then
/// the others of those that are, as they say themselves.
pub fn providers<'a>(said: &'a [String], there: impl IntoIterator<Item = (&'a str, bool)>) -> Vec<(String, bool)> {
    let said = said.iter().map(|id| id.strip_prefix('-').map_or((&**id, true), |id| (id, false)));
    let mut all: Vec<(String, bool)> = Vec::new();
    for (id, is_on) in said.chain([(FILES, true)]).chain(there) {
        let id = known(id);
        if !id.is_empty() && all.iter().all(|(other, _)| other != id) {
            all.push((id.to_owned(), is_on));
        }
    }
    all
}

/// The value of `overview.providers` that says this.
pub fn of_providers(all: &[(String, bool)]) -> Vec<String> {
    all.iter().map(|(id, is_on)| if *is_on { id.clone() } else { format!("-{id}") }).collect()
}

/// That value from GNOME's `sort-order`, `disabled` and `enabled`.
pub(crate) fn of_gnome(said: &[Option<&Value>]) -> Option<Value> {
    let ids = |at: usize| {
        said[at]
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|id| known(id).to_owned())
    };
    let (order, off, on): (Vec<_>, Vec<_>, Vec<_>) = (ids(0).collect(), ids(1).collect(), ids(2).collect());
    let mut all: Vec<(String, bool)> = Vec::new();
    for id in order.iter().chain(&off).chain(&on) {
        if all.iter().all(|(other, _)| other != id) {
            all.push((id.clone(), !off.contains(id)));
        }
    }
    Some(of_providers(&all).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(said: &[&str], there: &[(&str, bool)]) -> String {
        let said: Vec<_> = said.iter().map(ToString::to_string).collect();
        of_providers(&providers(&said, there.iter().copied())).join(" ")
    }

    #[test]
    fn those_that_are_named_come_first_and_the_others_as_they_say() {
        let there = [("org.a", true), ("org.b", false), ("org.c", true)];
        assert_eq!(all(&[], &there), "files org.a -org.b org.c");
        assert_eq!(all(&["org.c", "-files", "org.b"], &there), "org.c -files org.b org.a");
        assert_eq!(
            all(&["-org.gone", "org.a.desktop", "org.a", "-", ""], &there),
            "-org.gone org.a files -org.b org.c"
        );
    }

    #[test]
    fn gnomes_app_of_files_is_the_search_for_files() {
        assert_eq!(all(&[], &[("org.gnome.Nautilus", true)]), "files");
        assert_eq!(all(&["-org.gnome.Nautilus.desktop"], &[("org.gnome.Nautilus", true)]), "-files");
    }

    #[test]
    fn gnomes_three_lists_are_one() {
        let list = |ids: &[&str]| Value::from(ids.to_vec());
        let order = list(&["org.a.desktop", "org.gnome.Nautilus.desktop"]);
        let (off, on) = (list(&["org.c.desktop", "org.gnome.Nautilus.desktop"]), list(&["org.b.desktop"]));
        assert_eq!(
            of_gnome(&[Some(&order), Some(&off), Some(&on)]),
            Some(list(&["org.a", "-files", "-org.c", "org.b"]))
        );
        assert_eq!(of_gnome(&[None, None, None]), Some(list(&[])));
    }
}
