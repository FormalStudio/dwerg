//! The units of an H.264 stream, and the two ways in which they lie behind each other.

/// A sequence parameter set.
pub const SEQUENCE: u8 = 7;
/// A picture parameter set.
pub const PICTURE: u8 = 8;

const BEGINS: [u8; 4] = [0, 0, 0, 1];

/// What a unit is, by its first byte.
pub fn kind(unit: &[u8]) -> u8 {
    unit.first().map_or(0, |first| first & 0x1f)
}

/// The units of a packet, without what they begin with.
pub fn units(packet: &[u8]) -> impl Iterator<Item = &[u8]> {
    let begins = move |from: usize| {
        let rest = packet.get(from..)?;
        rest.windows(3).position(|three| three == [0, 0, 1]).map(|at| from + at + 3)
    };
    let mut next = begins(0);
    std::iter::from_fn(move || {
        let start = next?;
        next = begins(start);
        let end = next.map_or(packet.len(), |next| next - 3);
        let unit = &packet[start..end];
        // A unit never ends in zero. Those here belong to what the next one begins with.
        let last = unit.iter().rposition(|byte| *byte != 0).map_or(0, |last| last + 1);
        Some(&unit[..last])
    })
}

/// The units of a packet as files have them, each after its length in four bytes.
pub fn with_lengths(packet: &[u8]) -> Vec<u8> {
    let mut all = Vec::with_capacity(packet.len() + 16);
    for unit in units(packet) {
        all.extend((unit.len() as u32).to_be_bytes());
        all.extend(unit);
    }
    all
}

/// Adds such units to a packet.
pub(crate) fn from_lengths(mut units: &[u8], packet: &mut Vec<u8>) {
    while let Some((length, rest)) = units.split_first_chunk() {
        let Some((unit, rest)) = rest.split_at_checked(u32::from_be_bytes(*length) as usize) else { break };
        packet.extend(BEGINS);
        packet.extend(unit);
        units = rest;
    }
}

/// What a file says of a stream: the `AVCDecoderConfigurationRecord` of ISO 14496-15.
pub fn record(sequence: &[u8], picture: &[u8]) -> Vec<u8> {
    let part = |from: usize| sequence.get(from).copied().unwrap_or(0);
    // Lengths have four bytes, and there is one set of each.
    let mut all = vec![1, part(1), part(2), part(3), 0xff, 0xe1];
    all.extend((sequence.len() as u16).to_be_bytes());
    all.extend(sequence);
    all.push(1);
    all.extend((picture.len() as u16).to_be_bytes());
    all.extend(picture);
    all
}

/// The parameter sets in such a record, as a packet has them.
pub(crate) fn sets(record: &[u8]) -> Option<Vec<u8>> {
    let mut packet = Vec::new();
    let mut rest = record.get(5..)?;
    for bits in [0x1f, 0xff] {
        let (count, after) = rest.split_first()?;
        rest = after;
        for _ in 0..count & bits {
            let (length, after) = rest.split_first_chunk()?;
            let (set, after) = after.split_at_checked(u16::from_be_bytes(*length).into())?;
            packet.extend(BEGINS);
            packet.extend(set);
            rest = after;
        }
    }
    Some(packet)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_are_found_after_either_beginning() {
        let packet = [0, 0, 0, 1, 0x67, 1, 0, 0, 1, 0x68, 2, 0, 0, 0, 1, 0x65, 0, 0, 3];
        let all: Vec<_> = units(&packet).collect();
        assert_eq!(all, [&[0x67, 1][..], &[0x68, 2], &[0x65, 0, 0, 3]]);
        assert_eq!(all.iter().map(|unit| kind(unit)).collect::<Vec<_>>(), [SEQUENCE, PICTURE, 5]);
        assert_eq!(units(&[]).count(), 0);
    }

    #[test]
    fn lengths_and_the_record_lead_back_to_the_packet() {
        let packet = [&BEGINS[..], &[0x67, 66, 0, 40, 9], &BEGINS, &[0x68, 2]].concat();
        let mut back = Vec::new();
        from_lengths(&with_lengths(&packet), &mut back);
        assert_eq!(back, packet);
        assert_eq!(sets(&record(&[0x67, 66, 0, 40, 9], &[0x68, 2])).unwrap(), packet);
        assert_eq!(sets(&[1, 2, 3]), None);
    }
}
