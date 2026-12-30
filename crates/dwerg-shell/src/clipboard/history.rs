//! Recent entries are volatile. Only an explicit pin crosses a session boundary.

use std::{
    fs::{self, File},
    io::{self, BufReader, Cursor, Read, Write},
    path::Path,
    sync::Arc,
};

use dwerg_services::clock;
use dwerg_ui::gpui::RenderImage;
use image::{ImageFormat, ImageReader};
use tempfile::NamedTempFile;

use crate::{picture::drawable, surface::clipboard::RESTORED};

const FILES: &str = "text/uri-list";
const FILE_TYPES: &[&str] = &[FILES, "text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "TEXT", "STRING"];
pub(crate) const TEXT: &[&str] = FILE_TYPES.split_at(1).1;
const IMAGES: &[&str] = &["image/png", "image/jpeg", "image/webp"];
pub const RECENT: usize = 50;
const BUDGET: usize = 64 << 20;
pub const LIMIT: usize = 16 << 20;

// Spreadsheet cells may also come with a rendered image. Keep the searchable text.
fn formats() -> impl Iterator<Item = &'static str> {
    FILE_TYPES.iter().chain(IMAGES).copied()
}

pub fn choose(types: &[String]) -> Option<(&'static str, String)> {
    if types.iter().any(|name| {
        [
            RESTORED,
            "x-kde-passwordManagerHint",
            "application/x-kde-passwordManagerHint",
            "application/x-keepassxc",
            "application/x-kde-onlyReplaceEmpty",
        ]
        .iter()
        .any(|hint| name.eq_ignore_ascii_case(hint))
    }) {
        return None;
    }
    formats().find_map(|name| {
        let offered = types.iter().find(|t| t.eq_ignore_ascii_case(name))?;
        Some((if TEXT.contains(&name) { TEXT[0] } else { name }, offered.clone()))
    })
}

pub struct Entry {
    pub mime: &'static str,
    pub bytes: Arc<[u8]>,
    pub image: Option<Arc<RenderImage>>,
    pub label: String,
    pub detail: String,
    pub time: String,
    pub pinned: bool,
    pub order: usize,
    search: String,
}

impl Entry {
    pub fn new(mime: &'static str, bytes: Vec<u8>, order: usize) -> Option<Self> {
        if bytes.is_empty() || bytes.len() > LIMIT {
            return None;
        }
        let (image, label, detail, search) = if mime.starts_with("image/") {
            let format = ImageFormat::from_mime_type(mime)?;
            let mut reader = ImageReader::with_format(Cursor::new(&bytes), format);
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(8192);
            limits.max_image_height = Some(8192);
            limits.max_alloc = Some(96 << 20);
            reader.limits(limits);
            let picture = reader.decode().ok()?;
            let label = format!("Image · {} × {}", picture.width(), picture.height());
            let preview = drawable(picture.thumbnail(720, 720).into_rgba8());
            let detail = format!("{} · {} KB", format!("{format:?}").to_uppercase(), bytes.len().div_ceil(1024));
            let search = format!("{label} {mime}").to_lowercase();
            (Some(preview), label, detail, search)
        } else {
            let text = str::from_utf8(&bytes).ok()?;
            if text.trim().is_empty() || text.contains('\0') {
                return None;
            }
            let short: String = text.trim_start().chars().take(140).collect();
            let label = short.split_whitespace().collect::<Vec<_>>().join(" ");
            let detail = if mime == FILES {
                "Files".into()
            } else {
                let n = text.chars().count();
                if n == 1 { "1 character".into() } else { format!("{n} characters") }
            };
            (None, label, detail, text.to_lowercase())
        };
        Some(Self {
            mime,
            bytes: bytes.into(),
            image,
            label,
            detail,
            time: clock::now().format("%H:%M").to_string(),
            pinned: false,
            order,
            search,
        })
    }

    pub fn types(&self) -> &[&str] {
        match self.mime {
            FILES => FILE_TYPES,
            mime if mime == TEXT[0] => TEXT,
            _ => std::slice::from_ref(&self.mime),
        }
    }

    fn cost(&self) -> usize {
        self.bytes.len() + self.search.len() + self.image.as_ref().map_or(0, |_| 720 * 720 * 4)
    }
}

#[derive(Default)]
pub struct History {
    pub entries: Vec<Entry>,
    pub query: String,
    pub matches: Vec<usize>,
    pub at: usize,
}

impl History {
    pub fn selected(&self) -> Option<usize> {
        self.matches.get(self.at).copied()
    }

    pub fn filter(&mut self, keep: Option<usize>) {
        let query = self.query.trim().to_lowercase();
        self.matches = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.search.contains(&query))
            .map(|(i, _)| i)
            .collect();
        self.matches.sort_by_key(|&i| (!self.entries[i].pinned, std::cmp::Reverse(self.entries[i].order)));
        self.at =
            keep.and_then(|id| self.matches.iter().position(|&i| self.entries[i].order == id)).unwrap_or_default();
    }

    pub fn add(&mut self, entry: Entry, open: bool) -> Vec<Entry> {
        let mut keep = self.selected().filter(|_| open).map(|i| self.entries[i].order);
        if let Some(old) = self.entries.iter_mut().find(|e| e.mime == entry.mime && e.bytes == entry.bytes) {
            if old.order < entry.order {
                if keep == Some(old.order) {
                    keep = Some(entry.order);
                }
                old.time = entry.time;
                old.order = entry.order;
            }
            old.pinned |= entry.pinned;
        } else {
            self.entries.push(entry);
        }
        self.entries.sort_by_key(|e| std::cmp::Reverse(e.order));
        let removed = self.trim();
        self.filter(keep);
        removed
    }

    pub fn trim(&mut self) -> Vec<Entry> {
        let mut recent = 0;
        let mut cost = 0;
        self.entries
            .extract_if(.., |e| {
                if e.pinned {
                    return false;
                }
                recent += 1;
                cost += e.cost();
                recent > RECENT || cost > BUDGET
            })
            .collect()
    }

    pub fn can_pin(&self, index: usize) -> bool {
        let pins = self.entries.iter().filter(|e| e.pinned);
        pins.clone().count() < RECENT && pins.map(Entry::cost).sum::<usize>() + self.entries[index].cost() <= BUDGET
    }
}

pub type Pin = (&'static str, Arc<[u8]>);

pub fn save(path: &Path, pins: &[Pin]) -> io::Result<()> {
    let Some(dir) = path.parent() else { return Ok(()) };
    fs::create_dir_all(dir)?;
    let mut file = NamedTempFile::new_in(dir)?;
    for (mime, bytes) in pins {
        file.write_all(&[mime.len() as u8])?;
        file.write_all(mime.as_bytes())?;
        file.write_all(&(bytes.len() as u32).to_le_bytes())?;
        file.write_all(bytes)?;
    }
    file.persist(path)?;
    Ok(())
}

pub fn load(path: &Path) -> io::Result<Vec<Entry>> {
    let mut file = BufReader::new(File::open(path)?);
    let mut pins = Vec::new();
    let mut cost = 0;
    for order in (1..=RECENT).rev() {
        let mut length = [0];
        if file.read(&mut length)? == 0 {
            break;
        }
        let mut name = vec![0; length[0] as usize];
        file.read_exact(&mut name)?;
        let mime = formats().find(|mime| mime.as_bytes() == name).ok_or(io::ErrorKind::InvalidData)?;
        let mut size = [0; 4];
        file.read_exact(&mut size)?;
        let size = u32::from_le_bytes(size) as usize;
        if size > LIMIT {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut bytes = vec![0; size];
        file.read_exact(&mut bytes)?;
        let mut entry = Entry::new(mime, bytes, order).ok_or(io::ErrorKind::InvalidData)?;
        cost += entry.cost();
        if cost > BUDGET {
            return Err(io::ErrorKind::InvalidData.into());
        }
        entry.pinned = true;
        entry.time.clear();
        pins.push(entry);
    }
    Ok(pins)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn text(value: &str, order: usize) -> Entry {
        Entry::new(TEXT[0], value.as_bytes().to_vec(), order).unwrap()
    }

    #[test]
    fn sensitive_offers_and_our_own_restores_are_never_requested() {
        for skip in ["x-kde-passwordManagerHint", "X-KDE-PASSWORDMANAGERHINT", RESTORED] {
            assert_eq!(choose(&[TEXT[0].into(), skip.into(), "image/png".into()]), None);
        }
        assert_eq!(choose(&["TEXT/PLAIN;CHARSET=UTF-8".into()]), Some((TEXT[0], "TEXT/PLAIN;CHARSET=UTF-8".into())));
        assert_eq!(choose(&["image/png".into(), TEXT[0].into()]), Some((TEXT[0], TEXT[0].into())));
        assert_eq!(choose(&["text/html".into(), "image/png".into()]), Some(("image/png", "image/png".into())));
        assert_eq!(choose(&["text/html".into()]), None);
        for bytes in [vec![0xff], b" \n ".to_vec(), b"x\0y".to_vec()] {
            assert!(Entry::new(TEXT[0], bytes, 1).is_none());
        }
    }

    #[test]
    fn copies_are_ordered_by_the_offer_even_when_a_read_finishes_late() {
        let mut h = History::default();
        for (i, value) in [(2, "second"), (4, "first"), (1, "first"), (3, "third")] {
            h.add(text(value, i), false);
        }
        assert_eq!(h.entries.iter().map(|e| e.order).collect::<Vec<_>>(), [4, 3, 2]);
        h.at = 1;
        h.add(text("next", 5), true);
        assert_eq!(h.entries[h.selected().unwrap()].label, "third");
        h.add(text("third", 6), true);
        assert_eq!(h.at, 0);
        h.entries[0].pinned = true;
        for i in 7..100 {
            h.add(text(&i.to_string(), i), false);
        }
        assert_eq!(h.entries.len(), RECENT + 1);
        assert_eq!(h.entries[h.selected().unwrap()].label, "third");
    }

    #[test]
    fn only_pins_survive_and_their_exact_bytes_are_private() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pins");
        let value = "  piña\n\tline two\n";
        save(&path, &[(TEXT[0], Arc::from(value.as_bytes()))]).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
        let mut h = History::default();
        h.add(load(&path).unwrap().pop().unwrap(), false);
        h.add(text(value, 101), false);
        assert_eq!(h.entries.len(), 1);
        assert!(h.entries[0].pinned);
        assert_eq!(&*h.entries[0].bytes, value.as_bytes());
        save(&path, &[]).unwrap();
        assert!(load(&path).unwrap().is_empty());
    }
}
