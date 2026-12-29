use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// A pair of states bracketing the playback cursor, with a clamped blend factor.
#[derive(Debug)]
pub struct SnapshotPair<'a, T> {
    pub previous: &'a T,
    pub next: &'a T,
    pub blend: f32,
}

/// Bounded playback history for decoded game snapshots.
///
/// The first arrival in an epoch aligns the local monotonic clock with the
/// server tick. Playback advances independently of individual arrivals until
/// it reaches the newest received state. If playback runs past the tail,
/// the next arrival resumes from that last state.
pub struct SnapshotBuffer<T> {
    tick_period: Duration,
    delay: Duration,
    capacity: usize,
    anchor: Option<(u64, u64, Instant)>,
    states: VecDeque<(u64, T)>,
}

impl<T> SnapshotBuffer<T> {
    /// Panics if the tick period is zero or capacity is less than two.
    pub fn new(tick_period: Duration, delay: Duration, capacity: usize) -> Self {
        assert!(!tick_period.is_zero());
        assert!(capacity >= 2);
        Self {
            tick_period,
            delay,
            capacity,
            anchor: None,
            states: VecDeque::new(),
        }
    }

    /// Insert a snapshot, rejecting old epochs and duplicate or out-of-order ticks.
    /// A newer epoch replaces the entire previous history.
    pub fn push(&mut self, epoch: u64, tick: u64, received_at: Instant, state: T) -> bool {
        if let Some((current_epoch, _, _)) = self.anchor {
            if epoch < current_epoch {
                return false;
            }
            if epoch > current_epoch {
                self.clear();
            }
        }
        if let (Some((_, initial_tick, anchor)), Some((last_tick, _))) =
            (self.anchor, self.states.back())
        {
            if tick <= *last_tick {
                return false;
            }
            let cursor = self.cursor(anchor, received_at);
            if cursor > (*last_tick - initial_tick) as f64
                && let Some(anchor) = received_at.checked_sub(self.delay)
            {
                // Playback has already reached the last state. Anchor new
                // arrivals there instead of leaving the cursor ahead forever.
                let last_tick = *last_tick;
                self.states.drain(..self.states.len() - 1);
                self.anchor = Some((epoch, last_tick, anchor));
            }
        }
        self.anchor.get_or_insert((epoch, tick, received_at));
        if self.states.len() == self.capacity {
            self.states.pop_front();
        }
        self.states.push_back((tick, state));
        true
    }

    pub fn clear(&mut self) {
        self.anchor = None;
        self.states.clear();
    }

    fn cursor(&self, anchor: Instant, now: Instant) -> f64 {
        now.saturating_duration_since(anchor)
            .saturating_sub(self.delay)
            .as_secs_f64()
            / self.tick_period.as_secs_f64()
    }

    pub fn sample(&self, now: Instant) -> Option<SnapshotPair<'_, T>> {
        let (_, initial_tick, anchor) = self.anchor?;
        let cursor = self.cursor(anchor, now);
        let mut previous = self.states.front()?;
        for next in self.states.iter().skip(1) {
            let next_tick = (next.0 - initial_tick) as f64;
            if next_tick >= cursor {
                let previous_tick = (previous.0 - initial_tick) as f64;
                let blend = ((cursor - previous_tick) / (next.0 - previous.0) as f64)
                    .clamp(0.0, 1.0) as f32;
                return Some(SnapshotPair {
                    previous: &previous.1,
                    next: &next.1,
                    blend,
                });
            }
            previous = next;
        }
        Some(SnapshotPair {
            previous: &previous.1,
            next: &previous.1,
            blend: 1.0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_reanchors_at_the_last_frame_after_an_underrun() {
        let now = Instant::now();
        let tick = Duration::from_millis(50);
        let mut buffer = SnapshotBuffer::new(tick, tick * 2, 4);
        buffer.push(1, 5, now, 0);
        buffer.push(1, 6, now + tick, 10);
        let resumed = now + tick * 10;
        assert_eq!(*buffer.sample(resumed).unwrap().next, 10);
        buffer.push(1, 7, resumed, 20);
        let sample = buffer.sample(resumed + tick / 2).unwrap();
        assert_eq!(
            (*sample.previous, *sample.next, sample.blend),
            (10, 20, 0.5)
        );
    }

    #[test]
    fn smooths_jitter_and_gaps_without_extrapolation() {
        let now = Instant::now();
        let tick = Duration::from_millis(50);
        let mut buffer = SnapshotBuffer::new(tick, tick * 2, 2);
        assert!(buffer.push(1, 100, now, 0));
        assert!(buffer.push(1, 102, now + tick * 2, 10));
        let sample = buffer.sample(now + tick * 3).unwrap();
        assert_eq!((*sample.previous, *sample.next, sample.blend), (0, 10, 0.5));
        assert_eq!(*buffer.sample(now + tick * 20).unwrap().next, 10);
        assert!(!buffer.push(1, 101, now, 6));
        assert!(buffer.push(1, 104, now + tick * 4, 20));
        assert_eq!(*buffer.sample(now).unwrap().previous, 10);
        assert!(buffer.push(2, 1, now, 30));
        assert!(!buffer.push(1, 105, now, 20));
        let sample = buffer.sample(now).unwrap();
        assert_eq!((*sample.previous, *sample.next), (30, 30));
        buffer.clear();
        assert!(buffer.sample(now).is_none());
    }
}
