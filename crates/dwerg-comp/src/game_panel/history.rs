use std::collections::VecDeque;

use smithay::wayland::presentation::Refresh;

use crate::{
    ring::{Record, Ring},
    scanout::Scanout,
};

const SECOND: u64 = 1_000_000_000;
const COLUMN: u64 = SECOND / 10;
/// How many frames before one and after it say what is usual there.
const BESIDE: usize = 8;
/// So many of those may be late as well. With more of them it is how the game goes, as with 40 frames a second on a display
/// of 60, where every second one stays twice as long.
const LATE: usize = 2;
/// What a frame has to be longer than usual by, so that what it differs by at 500 frames a second is none.
const LEAST: u64 = 3_000_000;
/// So many frames that stay a refresh longer, with about as many others between each two, are a steady rate.
const BEATS: usize = 4;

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

/// When pictures of the panel came while those of the game tore. The next frame has one in it and cannot tear with that. It or
/// the one after it then waits for the display, on NVIDIA the one after it. Each picture holds up one frame.
#[derive(Default)]
pub(super) struct Updates(VecDeque<u64>);

impl Updates {
    pub fn push(&mut self, now: u64) {
        while self.0.front().is_some_and(|&first| first + 30 * SECOND < now) {
            self.0.pop_front();
        }
        self.0.push_back(now);
    }
}

pub(super) fn summarize(ring: Option<&Ring>, since: u64, now: u64, updates: &Updates, refresh: Refresh) -> Sample {
    let mut peaks = [0u32; 300];
    let mut gaps = Vec::new();
    let mut clicks = Vec::new();
    let mut columns = Vec::new();
    // Whether the frame that each gap ends with tore.
    let mut tore = Vec::new();
    // When the frames began, each gap between the one of its number and the next, and the one before all of them.
    let (mut starts, mut before) = (Vec::new(), None);
    let mut previous = None::<&Record>;
    let mut fps = 0;
    let mut scanout = Scanout::Desktop;
    for frame in ring.into_iter().flat_map(Ring::iter).filter(|r| r.seen >= since && r.seen <= now) {
        scanout = frame.scanout;
        let age = now - frame.seen;
        let prior = frame.fresh.then(|| previous.replace(frame)).flatten();
        if age >= 30 * SECOND {
            before = previous.take().map(|last| last.began).or(before);
            continue;
        }
        let at = 299 - (age / COLUMN) as usize;
        let column = &mut peaks[at];
        if frame.panel {
            *column |= 1 << 31;
        }
        if !frame.fresh {
            continue;
        }
        fps += u32::from(age < SECOND);
        starts.push(frame.began);
        if frame.click_us != 0 {
            clicks.push(frame.click_us);
        }
        let Some(last) = prior else { continue };
        let gap = frame.seen - last.seen;
        *column = (*column & 0xc0000000) | (*column & 0x3fffffff).max((gap / 1000) as u32);
        gaps.push(gap);
        columns.push(at);
        tore.push(frame.tore);
    }
    let late = hitches(&gaps, &tore, &starts, before, updates, refresh);
    late.iter().for_each(|number| peaks[columns[*number]] |= 1 << 30);
    let hitches = late.len() as u32;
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

/// Which of the gaps are hitches: those that are longer than usual and are neither the panel's doing nor how a steady rate
/// looks on a display with another one. One that tears is seen when it is made, and no refresh makes the one before it longer.
fn hitches(
    gaps: &[u64],
    tore: &[bool],
    starts: &[u64],
    before: Option<u64>,
    updates: &Updates,
    refresh: Refresh,
) -> Vec<usize> {
    let (longest, steps) = match refresh {
        Refresh::Fixed(period) => (period.as_nanos() as u64, Some(period.as_nanos() as u64)),
        Refresh::Variable(period) => (period.as_nanos() as u64, None),
        Refresh::Unknown => (0, None),
    };
    let mut held = vec![false; gaps.len()];
    for update in &updates.0 {
        let frame = starts.partition_point(|began| began < update);
        if frame == 0 && before.is_none_or(|before| before >= *update) {
            continue;
        }
        let could = (frame.saturating_sub(1)..=frame).filter(|gap| *gap < gaps.len() && !held[*gap]);
        let found = could.into_iter().find(|gap| is_late(gaps, *gap, 0) && !is_late(gaps, *gap, longest));
        found.into_iter().for_each(|gap| held[gap] = true);
    }
    let is_hitch = |gap: &usize| {
        !held[*gap] && is_late(gaps, *gap, 0) && !steps.is_some_and(|period| is_in_step(gaps, tore, *gap, period))
    };
    (0..gaps.len()).filter(is_hitch).collect()
}

/// What is usual around a frame, or nothing when there are too few others.
fn usual(gaps: &[u64], number: usize) -> Option<u64> {
    let from = number.saturating_sub(BESIDE).min(gaps.len().saturating_sub(2 * BESIDE + 1));
    let to = (from + 2 * BESIDE + 1).min(gaps.len());
    let mut beside = [&gaps[from..number], &gaps[number + 1..to]].concat();
    (beside.len() > LATE).then(|| *beside.select_nth_unstable_by(LATE, |a, b| b.cmp(a)).1)
}

/// Whether a frame stayed longer than those around it do, without what it was held. At a steady rate on a display that keeps
/// up with it none does, and neither does one where the rate changes.
fn is_late(gaps: &[u64], number: usize, held: u64) -> bool {
    usual(gaps, number).is_some_and(|usual| gaps[number].saturating_sub(held) > (usual + usual / 2).max(usual + LEAST))
}

/// Whether a late frame is one of those that stay a refresh longer since the display shows more frames than the game makes,
/// as every fifth one at 50 frames a second on a display of 60.
fn is_in_step(gaps: &[u64], tore: &[bool], number: usize, period: u64) -> bool {
    let own = gaps[number];
    let Some(usual) = usual(gaps, number) else { return false };
    let longer = usual + period - period / 10;
    if tore[number] || !(longer..=usual + period + period / 10).contains(&own) {
        return false;
    }
    let is_alike = |other: &usize| !tore[*other] && gaps[*other] >= longer && gaps[*other].abs_diff(own) < period / 2;
    let mut beats: Vec<_> = (0..number).rev().filter(is_alike).take(BEATS - 1).collect();
    beats.reverse();
    beats.push(number);
    beats.extend((number + 1..gaps.len()).filter(is_alike).take(BEATS - 1));
    beats.windows(BEATS).any(|beats| {
        let apart = beats.windows(2).map(|two| two[1] - two[0]);
        let most = apart.clone().max().unwrap_or_default();
        // The game's own times waver, and the further apart they are the more that moves them.
        most - apart.min().unwrap_or_default() <= (most / 5).max(2)
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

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
                tore: false,
                fresh: true,
            });
        }
        let result = summarize(Some(&ring), 0, 281_000_000, &Updates::default(), Refresh::Unknown);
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
    fn a_hitch_at_each_end_and_an_unrelated_flip() {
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
                tore: false,
                fresh: n != 2,
            });
        }
        let result = summarize(Some(&ring), 10_000_000, 1_070_000_000, &Updates::default(), Refresh::Unknown);
        assert_eq!((result.fps, result.p99, result.worst, result.hitches, result.click), (95, 20_000, 60_000, 2, 3456));
        assert_eq!(result.average, 10600);
        assert_eq!(&result.graph[1196..], &(0xc0000000u32 | 60_000).to_ne_bytes());
        let expired = summarize(Some(&ring), 0, 32 * SECOND, &Updates::default(), Refresh::Unknown);
        assert_eq!((expired.fps, expired.worst, expired.click), (0, 0, 0));
    }

    /// How many hitches there are among frames that stay so many microseconds.
    fn hitches(stay: impl IntoIterator<Item = u64>) -> u32 {
        hitches_on(Refresh::Unknown, stay)
    }

    fn hitches_on(refresh: Refresh, stay: impl IntoIterator<Item = u64>) -> u32 {
        hitches_when(false, refresh, stay)
    }

    fn hitches_when(tears: bool, refresh: Refresh, stay: impl IntoIterator<Item = u64>) -> u32 {
        let (mut ring, mut seen) = (Ring::default(), SECOND);
        for micros in std::iter::once(0).chain(stay) {
            seen += micros * 1000;
            ring.push(Record {
                seen,
                changed: 0,
                planned: 0,
                began: 0,
                handed: 0,
                drawn: 0,
                since_input: None,
                scanout: Scanout::Shown,
                click_us: 0,
                panel: true,
                tore: tears,
                fresh: true,
            });
        }
        summarize(Some(&ring), 0, seen, &Updates::default(), refresh).hitches
    }

    #[test]
    fn a_steady_rate_has_no_hitches() {
        for rate in [24, 30, 40, 60, 144, 240, 1000] {
            let wavering = (0..300).map(|n| 1_000_000 / rate + n % 3 * 200);
            assert_eq!(hitches(wavering), 0, "{rate} frames a second");
        }
        assert_eq!(hitches([16_667, 33_333].repeat(100)), 0, "40 frames a second at 60 Hz");
        assert_eq!(hitches([16_667, 16_667, 16_667, 33_333].repeat(50)), 0, "48 frames a second at 60 Hz");
    }

    fn every(hertz: u64) -> Refresh {
        Refresh::Fixed(Duration::from_nanos(SECOND / hertz))
    }

    /// How long the frames of 30 seconds stay on a display when a game makes so many tenths of one in a second.
    fn steady(tenths: u64, hertz: u64) -> Vec<u64> {
        let frames = (3 * tenths).min(8000);
        let seen: Vec<_> = (0..frames).map(|n| (n * 10 * hertz + tenths / 3).div_ceil(tenths)).collect();
        seen.windows(2).map(|two| (two[1] - two[0]) * 1_000_000 / hertz).collect()
    }

    #[test]
    fn a_steady_rate_has_no_hitches_on_a_display_with_another_one() {
        let reported = [vec![16_667; 4], vec![33_333]].concat().repeat(40);
        assert_eq!(hitches_on(every(60), reported), 0, "50 frames a second at 60 Hz");
        for hertz in [60, 75, 144, 165, 240] {
            // Nearer to the display's own rate there are too few in 30 seconds to tell.
            for tenths in (200..=hertz * 10 - 2).step_by(7).chain([300, 500, 600, hertz * 10]) {
                let found = hitches_on(every(hertz), steady(tenths, hertz));
                assert_eq!(found, 0, "{tenths} tenths of a frame a second at {hertz} Hz");
            }
        }
    }

    #[test]
    fn a_hitch_counts_once_beside_what_a_steady_rate_looks_like() {
        for (tenths, at, late) in [(500, 203, 83_333), (590, 900, 33_333), (590, 900, 50_000), (300, 400, 66_667)] {
            let mut stay = steady(tenths, 60);
            stay[at] = late;
            assert_eq!(hitches_on(every(60), stay), 1, "{late} at {tenths} tenths of a frame a second");
        }
        let two_refreshes: Vec<_> = (0..600).map(|n| if n % 20 == 7 { 50_000 } else { 16_667 }).collect();
        assert_eq!(hitches_on(every(60), two_refreshes), 30, "a regular one of two refreshes is no steady rate");
        let varies = Refresh::Variable(Duration::from_nanos(SECOND / 240));
        let regular: Vec<_> = (0..600).map(|n| if n % 20 == 7 { 12_000 } else { 7_000 }).collect();
        assert_eq!(hitches_on(varies, regular), 30, "a display that waits for the game shows its rate as it is");
    }

    #[test]
    fn a_frame_that_is_late_by_less_than_a_refresh_is_no_beat() {
        let mut fast = vec![4_000; 600];
        fast[300] = 8_000;
        assert_eq!(hitches_on(every(60), fast), 1, "the others are no further from it than half a refresh");
        let slower: Vec<_> = (0..600).map(|n| if n % 20 == 7 { 13_000 } else { 4_000 }).collect();
        assert_eq!(hitches_on(every(60), slower), 30, "no display holds a frame for a part of a refresh");
    }

    #[test]
    fn a_game_that_tears_has_no_beat() {
        let stay: Vec<_> = (0..600).map(|n| if n % 20 == 7 { 20_667 } else { 4_000 }).collect();
        assert_eq!(hitches_when(true, every(60), stay.clone()), 30);
        assert_eq!(hitches_on(every(60), stay), 0, "the same frames where the display holds them");
    }

    #[test]
    fn a_stall_at_the_start_is_a_hitch() {
        for at in [0, 1, 2, 3] {
            let mut stay = vec![16_667; 40];
            stay[at] = 100_000;
            for refresh in [Refresh::Unknown, every(60)] {
                assert_eq!(hitches_on(refresh, stay.clone()), 1, "{at}");
            }
        }
        assert_eq!(hitches([16_667, 100_000, 16_667]), 0, "nobody knows yet what is usual");
    }

    #[test]
    fn another_rate_is_no_hitch() {
        let goes_to = |from: u64, to: u64| [vec![from; 200], vec![to; 200]].concat();
        for (from, to) in [(1000, 4167), (4167, 33_333), (33_333, 4167)] {
            assert_eq!(hitches(goes_to(from, to)), 0, "from {from} to {to}");
        }
        assert_eq!(hitches([goes_to(1000, 4167), vec![4167; 2], vec![1000; 200]].concat()), 0);
    }

    #[test]
    fn a_frame_that_stays_longer_than_those_around_it_is_a_hitch() {
        for (usual, late) in [(4167, 8333), (16_667, 33_333), (33_333, 66_667), (1000, 20_000)] {
            let mut stay = vec![usual; 100];
            stay[50] = late;
            stay[53] = late;
            stay[99] = late;
            assert_eq!(hitches(stay), 3, "{late} among {usual}");
        }
    }

    #[test]
    fn what_the_panel_holds_up_is_no_hitch_of_the_game() {
        const REFRESH: u64 = 4_167_000;
        let (mut ring, mut updates, mut seen) = (Ring::default(), Updates::default(), SECOND);
        for number in 1..=1000 {
            let began = seen + 1_000_000;
            seen += 1_600_000;
            if number % 60 == 0 {
                updates.push(began - 500_000);
            }
            if number > 60 && number % 60 == 1 {
                seen += REFRESH;
            }
            if number % 400 == 30 {
                seen += REFRESH;
            }
            if number == 600 {
                seen += 20_000_000;
            }
            ring.push(Record {
                seen,
                changed: 0,
                planned: 0,
                began,
                handed: 0,
                drawn: 0,
                since_input: None,
                scanout: Scanout::Overlay,
                click_us: 0,
                panel: true,
                tore: false,
                fresh: true,
            });
        }
        let refresh = Refresh::Variable(Duration::from_nanos(REFRESH));
        let hitches = |updates: &Updates| summarize(Some(&ring), 0, seen, updates, refresh).hitches;
        assert_eq!(hitches(&updates), 4, "three without the panel and one that is longer than it holds any");
        assert_eq!(hitches(&Updates::default()), 20);
    }

    #[test]
    fn a_picture_of_the_panel_holds_up_one_frame() {
        const REFRESH: u64 = 4_167_000;
        // The frames that stay a refresh longer, before which of them pictures of the panel came, and what is left of them.
        let cases: [(&[usize], &[usize], u32); 7] = [
            (&[50, 51], &[50], 1),
            (&[50, 51], &[50, 50], 0),
            (&[50, 51], &[50, 51], 0),
            (&[51, 52], &[50, 51], 0),
            (&[51], &[50], 0),
            (&[52], &[50], 1),
            (&[50], &[], 1),
        ];
        for (late, pictures, left) in cases {
            let (mut ring, mut updates, mut seen) = (Ring::default(), Updates::default(), SECOND);
            for number in 0..100 {
                let began = seen + 1_000_000;
                let came = pictures.iter().filter(|picture| **picture == number);
                came.for_each(|_| updates.push(began - 500_000));
                seen += 1_600_000 + if late.contains(&number) { REFRESH } else { 0 };
                ring.push(Record {
                    seen,
                    changed: 0,
                    planned: 0,
                    began,
                    handed: 0,
                    drawn: 0,
                    since_input: None,
                    scanout: Scanout::Overlay,
                    click_us: 0,
                    panel: true,
                    tore: false,
                    fresh: true,
                });
            }
            let refresh = Refresh::Variable(Duration::from_nanos(REFRESH));
            let found = summarize(Some(&ring), 0, seen, &updates, refresh).hitches;
            assert_eq!(found, left, "{late:?} after pictures at {pictures:?}");
        }
    }
}
