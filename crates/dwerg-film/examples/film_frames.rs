//! What the recorder gives FFmpeg, as pictures: reads the stream from its input, and writes for each picture its width, its
//! height and its time in microseconds, each in eight bytes, and then its pixels in red, green, blue and alpha.

use std::io::{Read, Write, stdin, stdout};

use openh264::{decoder::Decoder, formats::YUVSource};

/// The next element: its name and what is in it. One without a length has all that follows.
fn element(from: &mut &[u8]) -> Option<(u32, Vec<u8>)> {
    let mut number = |keep_marker: bool| {
        let first = *from.first()?;
        let bytes = first.leading_zeros() as usize + 1;
        let (all, rest) = from.split_at_checked(bytes)?;
        *from = rest;
        let all = all.iter().fold(0, |all, byte| all << 8 | u64::from(*byte));
        let most = (1 << (7 * bytes)) - 1;
        Some(if keep_marker { (all, false) } else { (all & most, all & most == most) })
    };
    let (name, _) = number(true)?;
    let (length, is_open) = number(false)?;
    // A recording that was cut off has a part of the last one.
    let (data, rest) = from.split_at_checked(if is_open { from.len() } else { length as usize })?;
    *from = rest;
    Some((name as u32, data.to_vec()))
}

fn child(data: &[u8], name: u32) -> Option<Vec<u8>> {
    let mut rest = data;
    std::iter::from_fn(|| element(&mut rest)).find(|(own, _)| *own == name).map(|(_, data)| data)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut all = Vec::new();
    stdin().read_to_end(&mut all)?;
    let segment = child(&all, 0x1853_8067).ok_or("no segment")?;
    let mut decoder = Decoder::new()?;
    let mut rest = segment.as_slice();
    let mut out = stdout().lock();
    while let Some((name, cluster)) = element(&mut rest) {
        if name != 0x1f43_b675 {
            continue;
        }
        let time = child(&cluster, 0xe7).ok_or("a cluster without a time")?;
        let block = child(&cluster, 0xa3).ok_or("a cluster without a picture")?;
        let mut units = &block[4..];
        let mut packet = Vec::new();
        while let Some((length, after)) = units.split_first_chunk() {
            let (unit, after) = after.split_at(u32::from_be_bytes(*length) as usize);
            packet.extend([0, 0, 0, 1]);
            packet.extend(unit);
            units = after;
        }
        // The parameter sets are in the packets too.
        let picture = decoder.decode(&packet)?.ok_or("a packet without a picture")?;
        let (width, height) = picture.dimensions();
        out.write_all(&(width as u64).to_be_bytes())?;
        out.write_all(&(height as u64).to_be_bytes())?;
        out.write_all(&time)?;
        out.write_all(&rgba(&picture))?;
    }
    Ok(())
}

/// The decoder's own conversion is for the colours of BT.601 in the full range.
fn rgba(picture: &impl YUVSource) -> Vec<u8> {
    let ((width, height), strides) = (picture.dimensions(), picture.strides());
    let pixel = |i: usize| {
        let (x, y) = (i % width, i / width);
        let bright = 298 * (i32::from(picture.y()[y * strides.0 + x]) - 16) + 128;
        let blue = i32::from(picture.u()[y / 2 * strides.1 + x / 2]) - 128;
        let red = i32::from(picture.v()[y / 2 * strides.2 + x / 2]) - 128;
        let parts = [bright + 459 * red, bright - 55 * blue - 136 * red, bright + 541 * blue];
        let [red, green, blue] = parts.map(|part| (part >> 8).clamp(0, 255) as u8);
        [red, green, blue, 255]
    };
    (0..width * height).flat_map(pixel).collect()
}
