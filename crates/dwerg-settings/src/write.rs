//! Changes one value of the user's file and leaves the rest of it as the user wrote it.

use std::{fs, io, path::Path};

use toml_edit::{Array, DocumentMut, Item, table, value};

use crate::Dock;

/// Why a value was not written.
#[derive(Debug, thiserror::Error)]
pub enum NotWritten {
    /// The file can not be read or replaced.
    #[error("{0}")]
    File(#[from] io::Error),
    /// The file has a mistake, which only the user can put right.
    #[error("{0}")]
    Mistake(String),
}

/// Writes which apps are pinned into the user's file, which is made when there is none. The default is not written, as
/// the file has only what differs from it.
pub fn write_pinned(file: &Path, pinned: &[String]) -> Result<(), NotWritten> {
    let text = match fs::read_to_string(file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        read => read?,
    };
    let text = with_pinned(&text, pinned)?;
    // The file may be a link into a folder of dotfiles, and stays one.
    let target = file.canonicalize().unwrap_or_else(|_| file.to_owned());
    if let Some(folder) = target.parent() {
        fs::create_dir_all(folder)?;
    }
    let new = target.with_extension("toml.new");
    fs::write(&new, text)?;
    if let Ok(before) = target.metadata() {
        fs::set_permissions(&new, before.permissions())?;
    }
    Ok(fs::rename(&new, &target)?)
}

fn with_pinned(text: &str, pinned: &[String]) -> Result<String, NotWritten> {
    let mut file: DocumentMut = text.parse().map_err(|error| NotWritten::Mistake(format!("{error}")))?;
    let dock = file.entry("dock").or_insert_with(table);
    let dock = dock.as_table_like_mut().ok_or_else(|| NotWritten::Mistake("dock is no table".into()))?;
    if *pinned == Dock::default().pinned {
        dock.remove("pinned");
        if dock.is_empty() {
            file.remove("dock");
        }
        return Ok(file.to_string());
    }
    let mut new = Array::from_iter(pinned);
    let before = dock.get("pinned").and_then(Item::as_value);
    if let Some(before) = before {
        *new.decor_mut() = before.decor().clone();
    }
    // One app on each line stays that way.
    if before.and_then(|before| before.as_array()).is_some_and(|before| before.to_string().contains('\n')) {
        new.iter_mut().for_each(|id| id.decor_mut().set_prefix("\n    "));
        new.set_trailing("\n");
        new.set_trailing_comma(true);
    }
    dock.insert("pinned", value(new));
    Ok(file.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Origin, Settings};

    fn pins() -> Vec<String> {
        ["org.a.One", "org.b.Two"].map(Into::into).to_vec()
    }

    #[test]
    fn only_the_pins_are_other_ones() {
        for (before, after) in [
            ("", "[dock]\npinned = [\"org.a.One\", \"org.b.Two\"]\n"),
            (
                "# Mine\n[dock]\npinned = [\"x\"] # few\nrunning = false\n\n[fonts]\nscale = 1.5",
                "# Mine\n[dock]\npinned = [\"org.a.One\", \"org.b.Two\"] # few\nrunning = false\n\n[fonts]\nscale = 1.5",
            ),
            ("dock.running = false\n", "dock.running = false\ndock.pinned = [\"org.a.One\", \"org.b.Two\"]\n"),
            ("[dock]\npinned = [\n  \"x\",\n]\n", "[dock]\npinned = [\n    \"org.a.One\",\n    \"org.b.Two\",\n]\n"),
        ] {
            let written = with_pinned(before, &pins()).unwrap();
            assert_eq!(written.trim_end(), after.trim_end());
            assert_eq!(Settings::from_layers([(Origin::User, written)]).unwrap().dock.pinned, pins());
        }
        assert!(with_pinned("dock = 3", &pins()).is_err());
        let default = Dock::default().pinned;
        assert_eq!(
            with_pinned("[dock]\npinned = []\n[fonts]\nscale = 2.0\n", &default).unwrap(),
            "[fonts]\nscale = 2.0\n"
        );
        assert_eq!(with_pinned("[dock]\nrunning = false\n", &default).unwrap(), "[dock]\nrunning = false\n");
        assert!(with_pinned("[dock", &pins()).is_err());
    }

    #[test]
    fn a_link_stays_a_link_and_a_file_with_a_mistake_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let [link, real] = ["settings.toml", "dotfiles.toml"].map(|name| dir.path().join(name));
        fs::write(&real, "[fonts]\nscale = 2.0\n").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        write_pinned(&link, &pins()).unwrap();
        assert!(link.is_symlink() && fs::read_to_string(&real).unwrap().contains("org.b.Two"));
        fs::write(&real, "[dock").unwrap();
        write_pinned(&link, &pins()).unwrap_err();
        assert_eq!(fs::read_to_string(&real).unwrap(), "[dock");
        write_pinned(&dir.path().join("new/dwerg/settings.toml"), &pins()).unwrap();
        assert!(dir.path().join("new/dwerg/settings.toml").is_file());
    }
}
