//! What the GPU draws beside the frames of lit displays, and since when it is idle.

use dwerg_render::{OutputId, Time};

/// The GPU, as far as its fences tell of it.
#[derive(Debug, Default)]
pub struct Gpu {
    /// When it was done with the last picture.
    idle_since: Time,
    /// First pictures of displays that come, and until when each keeps it by all that is known. No frame may be planned into
    /// that time, and none of it is what the next frame costs.
    firsts: Vec<(OutputId, Time)>,
}

impl Gpu {
    /// It draws a first picture.
    pub fn draws_first(&mut self, output: OutputId, until: Time) {
        self.firsts.push((output, until));
    }

    /// That one is drawn. A display can have two in a row, which are drawn in their order.
    pub fn drew_first(&mut self, output: OutputId, at: Time) {
        if let Some(first) = self.firsts.iter().position(|(on, _)| *on == output) {
            self.firsts.remove(first);
        }
        self.drew(at);
    }

    /// Something is drawn. Says from when on it could be: what was there before is done since then.
    pub fn drew(&mut self, at: Time) -> Time {
        std::mem::replace(&mut self.idle_since, at)
    }

    /// Until when first pictures keep it.
    pub fn busy_until(&self) -> Option<Time> {
        self.firsts.iter().map(|(_, until)| *until).max()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn at(milliseconds: u64) -> Time {
        Time::from_start(Duration::from_millis(milliseconds))
    }

    #[test]
    fn a_first_picture_keeps_the_gpu_and_is_no_cost_of_the_next_frame() {
        let mut gpu = Gpu::default();
        assert_eq!(gpu.busy_until(), None);
        gpu.drew(at(5));
        let new = OutputId::new(2).unwrap();
        gpu.draws_first(new, at(14));
        gpu.draws_first(new, at(18));
        assert_eq!(gpu.busy_until(), Some(at(18)));
        gpu.drew_first(new, at(13));
        assert_eq!(gpu.busy_until(), Some(at(18)), "the second one is not drawn yet");
        gpu.drew_first(new, at(16));
        assert_eq!(gpu.busy_until(), None);
        // A frame that was handed over at 11 and drawn at 17 took one millisecond and not six.
        assert_eq!(gpu.drew(at(17)), at(16));
    }
}
