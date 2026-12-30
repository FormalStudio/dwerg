use crate::{ring::Ring, scanout::Scanout};
use std::{cmp::Reverse, collections::BinaryHeap};

const SECOND: u64 = 1_000_000_000;
const COLUMN: u64 = SECOND / 10;

pub(super) struct Sample {
    pub fps: u32,
    pub average: u32,
    pub p99: u32,
    pub worst: u32,
    pub hitches: u32,
    pub click: u32,
    pub scanout: Scanout,
    pub graph: Vec<u8>,
}

pub(super) fn summarize(ring: Option<&Ring>, since: u64, now: u64) -> Sample {
    let mut peaks = [0u32; 300];
    let mut gaps = Vec::new();
    let mut clicks = Vec::new();
    let mut lower = BinaryHeap::<u64>::new();
    let mut upper = BinaryHeap::<Reverse<u64>>::new();
    let mut previous = None;
    let (mut hitches, mut fps) = (0, 0);
    let mut scanout = Scanout::Desktop;
    for frame in ring.into_iter().flat_map(Ring::iter).filter(|r| r.seen >= since && r.seen <= now) {
        scanout = frame.scanout;
        let age = now - frame.seen;
        let prior = frame.fresh.then(|| previous.replace(frame.seen)).flatten();
        if age >= 30 * SECOND {
            previous = None;
            continue;
        }
        let column = &mut peaks[299 - (age / COLUMN) as usize];
        if frame.panel {
            *column |= 1 << 31;
        }
        if !frame.fresh {
            continue;
        }
        fps += u32::from(age < SECOND);
        if frame.click_us != 0 {
            clicks.push(frame.click_us);
        }
        let Some(last) = prior else { continue };
        let gap = frame.seen - last;
        let twice = lower
            .peek()
            .map(|&low| if lower.len() == upper.len() { low + upper.peek().map_or(low, |r| r.0) } else { 2 * low });
        if gap > 25_000_000 || twice.is_some_and(|threshold| gap > threshold) {
            *column |= 1 << 30;
            hitches += 1;
        }
        *column = (*column & 0xc0000000) | (*column & 0x3fffffff).max((gap / 1000) as u32);
        if lower.peek().is_none_or(|&low| gap <= low) {
            lower.push(gap);
        } else {
            upper.push(Reverse(gap));
        }
        if lower.len() > upper.len() + 1 {
            if let Some(v) = lower.pop() {
                upper.push(Reverse(v));
            }
        } else if upper.len() > lower.len()
            && let Some(Reverse(v)) = upper.pop()
        {
            lower.push(v);
        }
        gaps.push(gap);
    }
    let micros = |ns: u64| u32::try_from(ns / 1000).unwrap_or(u32::MAX);
    gaps.sort_unstable();
    clicks.sort_unstable();
    let n = gaps.len();
    let average = micros(gaps.iter().sum::<u64>() / n.max(1) as u64);
    let p99 = micros(gaps.get((n * 99).saturating_sub(1) / 100).copied().unwrap_or_default());
    let worst = micros(gaps.last().copied().unwrap_or_default());
    let click = clicks.get(clicks.len() / 2).copied().unwrap_or_default();
    let graph = peaks.into_iter().flat_map(u32::to_ne_bytes).collect();
    Sample { fps, average, p99, worst, hitches, click, scanout, graph }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ring::Record;

    #[test]
    fn cut_bars_keep_their_own_times() {
        let mut ring = Ring::default();
        for ms in [1, 61, 81, 281] {
            ring.push(Record {
                seen: ms * 1_000_000,
                changed: 0,
                planned: 0,
                began: 0,
                handed: 0,
                drawn: 0,
                since_input: None,
                scanout: Scanout::Shown,
                click_us: 0,
                panel: false,
                fresh: true,
            });
        }
        let result = summarize(Some(&ring), 0, 281_000_000);
        let peaks: Vec<_> = result
            .graph
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter_map(|(i, word)| {
                let peak = u32::from_ne_bytes(*word) & 0x3fffffff;
                (peak >= 50_000).then_some((i, peak))
            })
            .collect();
        assert_eq!(peaks, [(297, 60_000), (299, 200_000)]);
    }

    #[test]
    fn one_hitch_and_an_unrelated_flip() {
        let mut ring = Ring::default();
        for n in 0..=102 {
            let seen = n * 10_000_000 + if n == 102 { 50_000_000 } else { 0 };
            ring.push(Record {
                seen,
                changed: 0,
                planned: 0,
                began: 0,
                handed: 0,
                drawn: 0,
                since_input: None,
                scanout: Scanout::Shown,
                click_us: if n == 3 { 3456 } else { 0 },
                panel: n >= 101,
                fresh: n != 2,
            });
        }
        let result = summarize(Some(&ring), 10_000_000, 1_070_000_000);
        assert_eq!((result.fps, result.p99, result.worst, result.hitches, result.click), (95, 20_000, 60_000, 1, 3456));
        assert_eq!(result.average, 10600);
        assert_eq!(&result.graph[1196..], &(0xc0000000u32 | 60_000).to_ne_bytes());
        let expired = summarize(Some(&ring), 0, 32 * SECOND);
        assert_eq!((expired.fps, expired.worst, expired.click), (0, 0, 0));
    }
}
