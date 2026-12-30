//! Archives from elsewhere. Any of them can be cut off, or made to become far larger than it is.

use std::{
    cell::Cell,
    io::{self, Read},
    rc::Rc,
};

use flate2::read::GzDecoder;
use ruzstd::decoding::StreamingDecoder;

/// How large an archive may be.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// All of it, in bytes, once it is unpacked.
    pub bytes: u64,
    /// The files in it.
    pub entries: usize,
    /// Each of these, in bytes.
    pub entry: u64,
}

/// Hands every file of a packed tar archive to `each`: its path, its kind and what is in it. It is an error unless the
/// archive is there to its very end, so what `each` made of it counts only then.
pub fn read(
    from: impl Read,
    limits: Limits,
    mut each: impl FnMut(&std::path::Path, tar::EntryType, Vec<u8>) -> io::Result<()>,
) -> io::Result<()> {
    let zeros = Rc::new(Cell::new(0));
    let mut whole = Bounded { from: unpacked(from)?, left: limits.bytes, zeros: zeros.clone() };
    let mut archive = tar::Archive::new(&mut whole);
    for (number, entry) in archive.entries()?.enumerate() {
        let mut entry = entry?;
        if number >= limits.entries || entry.size() > limits.entry {
            return Err(io::Error::other("there is more in it than there can be"));
        }
        let path = entry.path()?.into_owned();
        let mut content = Vec::new();
        entry.read_to_end(&mut content)?;
        if content.len() as u64 != entry.size() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        each(&path, entry.header().entry_type(), content)?;
    }
    // The sum over all of it is behind the last file.
    io::copy(&mut whole, &mut io::sink())?;
    // An archive ends with two empty blocks. Without them it was cut off between two files.
    if zeros.get() < 1024 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(())
}

/// What is in a file, however it was packed. Arch packs its lists with gzip and CachyOS with Zstandard.
pub fn unpacked<'a>(mut from: impl Read + 'a) -> io::Result<Box<dyn Read + 'a>> {
    let mut first = [0; 4];
    from.read_exact(&mut first)?;
    let whole = io::Cursor::new(first).chain(from);
    match first {
        [0x1f, 0x8b, ..] => Ok(Box::new(GzDecoder::new(whole))),
        [0x28, 0xb5, 0x2f, 0xfd] => Ok(Box::new(StreamingDecoder::new(whole).map_err(io::Error::other)?)),
        _ => Err(io::Error::other("it is packed in a way that is not known")),
    }
}

/// Fails after so many bytes, and counts the zeros that it ends with.
pub struct Bounded<R> {
    from: R,
    left: u64,
    zeros: Rc<Cell<usize>>,
}

impl<R> Bounded<R> {
    /// At most this many bytes of it.
    pub fn new(from: R, most: u64) -> Self {
        Self { from, left: most, zeros: Rc::default() }
    }
}

impl<R: Read> Read for Bounded<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.from.read(buffer)?;
        self.left =
            self.left.checked_sub(read as u64).ok_or_else(|| io::Error::other("it is larger than it can be"))?;
        let zeros = buffer[..read].iter().rev().take_while(|byte| **byte == 0).count();
        self.zeros.set(if zeros == read { self.zeros.get() + read } else { zeros });
        Ok(read)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

    use std::io::Write;

    use flate2::{Compression, write::GzEncoder};
    use ruzstd::encoding::{CompressionLevel, compress_to_vec};

    use super::*;

    const LIMITS: Limits = Limits { bytes: 1 << 20, entries: 3, entry: 4096 };

    pub fn tar(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut archive = tar::Builder::new(Vec::new());
        for (name, content) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(content.len() as u64);
            archive.append_data(&mut header, name, *content).unwrap();
        }
        archive.into_inner().unwrap()
    }

    pub fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut packed = GzEncoder::new(Vec::new(), Compression::fast());
        packed.write_all(bytes).unwrap();
        packed.finish().unwrap()
    }

    fn count(packed: &[u8]) -> io::Result<usize> {
        let mut count = 0;
        read(packed, LIMITS, |_, _, _| {
            count += 1;
            Ok(())
        })?;
        Ok(count)
    }

    #[test]
    fn an_archive_that_is_cut_off_anywhere_is_an_error() {
        // Bytes that do not pack, so that every cut takes something away.
        let noise: Vec<_> = (0..1500_u32).map(|it| (it.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        let whole = tar(&[("a", &noise), ("b", b"two")]);
        for packed in [gzip(&whole), compress_to_vec(&*whole, CompressionLevel::Fastest)] {
            assert_eq!(count(&packed).unwrap(), 2);
            for cut in (0..packed.len()).step_by(7).chain([packed.len() - 1]) {
                assert!(count(&packed[..cut]).is_err(), "{cut} of {}", packed.len());
            }
        }
        // Packed well, but what was packed had been cut off, between two files and in one.
        for cut in [512 + 1536, whole.len() - 1024, 700] {
            assert!(count(&gzip(&whole[..cut])).is_err(), "{cut}");
        }
    }

    #[test]
    fn an_archive_has_bounds() {
        assert_eq!(count(&gzip(&tar(&[]))).unwrap(), 0, "an empty repository is one");
        assert!(count(&gzip(&tar(&[("a", b""), ("b", b""), ("c", b""), ("d", b"")]))).is_err());
        assert!(count(&gzip(&tar(&[("a", &[1; 5000])]))).is_err());
        assert!(count(&gzip(&vec![0; 2 << 20])).is_err());
    }
}
