//! A film as a Matroska stream: what tells another program when each picture was shown.

use std::time::Duration;

use crate::{Packet, h264};

/// Writes one element: its name, how long it is, and what is in it.
fn element(name: u32, data: &[u8]) -> Vec<u8> {
    let from = name.leading_zeros() as usize / 8;
    let mut all = name.to_be_bytes()[from..].to_vec();
    // Eight bytes, of which the first says that there are so many.
    all.extend((data.len() as u64 | 1 << 56).to_be_bytes());
    all.extend(data);
    all
}

fn number(name: u32, number: u64) -> Vec<u8> {
    element(name, &number.to_be_bytes())
}

/// What is before the first picture, or nothing when the packet has no parameter sets.
pub fn head(first: &Packet) -> Option<Vec<u8>> {
    let set = |kind| h264::units(&first.data).find(|unit| h264::kind(unit) == kind);
    let record = h264::record(set(h264::SEQUENCE)?, set(h264::PICTURE)?);
    let (width, height) = first.size;
    let ebml = [element(0x4282, b"matroska"), number(0x4287, 4), number(0x4285, 2)];
    // Times are in microseconds.
    let info = [number(0x2a_d7b1, 1_000), element(0x4d80, b"dwerg-film"), element(0x5741, b"dwerg-film")];
    let video = [number(0xb0, width.into()), number(0xba, height.into())];
    let track = [
        number(0xd7, 1),
        number(0x73c5, 1),
        number(0x83, 1),
        element(0x86, b"V_MPEG4/ISO/AVC"),
        element(0x63a2, &record),
        element(0xe0, &video.concat()),
    ];
    let mut all = element(0x1a45_dfa3, &ebml.concat());
    // The segment, whose length nobody knows yet.
    all.extend([0x18, 0x53, 0x80, 0x67, 0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]);
    all.extend(element(0x1549_a966, &info.concat()));
    all.extend(element(0x1654_ae6b, &element(0xae, &track.concat())));
    Some(all)
}

/// A picture, shown at this time. Each is a cluster of its own, since the times in one are at most 32 ms apart.
pub fn block(packet: &Packet, at: Duration) -> Vec<u8> {
    let flags = if packet.is_key { 0x80 } else { 0 };
    let block = [&[0x81, 0, 0, flags][..], &h264::with_lengths(&packet.data)].concat();
    let cluster = [number(0xe7, at.as_micros() as u64), element(0xa3, &block)];
    element(0x1f43_b675, &cluster.concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_says_when_it_is_shown_and_whether_decoding_can_begin() {
        let packet = Packet { data: vec![0, 0, 0, 1, 0x65, 9], is_key: true, at: Duration::ZERO, size: (2, 2) };
        let block = block(&packet, Duration::from_micros(0x0102_0304));
        let wanted = [
            &[0x1f, 0x43, 0xb6, 0x75, 1, 0, 0, 0, 0, 0, 0, 17 + 9 + 10][..],
            &[0xe7, 1, 0, 0, 0, 0, 0, 0, 8, 0, 0, 0, 0, 1, 2, 3, 4],
            &[0xa3, 1, 0, 0, 0, 0, 0, 0, 10, 0x81, 0, 0, 0x80, 0, 0, 0, 2, 0x65, 9],
        ];
        assert_eq!(block, wanted.concat());
        assert!(head(&packet).is_none(), "there are no parameter sets");
    }
}
