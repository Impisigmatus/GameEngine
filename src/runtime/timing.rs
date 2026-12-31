use std::time::{Duration, Instant};

pub(crate) struct Timing {
    previous_frame: Option<Instant>,
    accumulated: Duration,
    fixed_timestep: Duration,
    max_fixed_steps: u32,
}

impl Timing {
    pub(crate) fn new(fixed_timestep: Duration, max_fixed_steps: u32) -> Self {
        Self {
            previous_frame: None,
            accumulated: Duration::ZERO,
            fixed_timestep,
            max_fixed_steps,
        }
    }

    pub(crate) fn reset(&mut self) {
        self.previous_frame = None;
        self.accumulated = Duration::ZERO;
    }

    pub(crate) fn interpolation_alpha(&self) -> f32 {
        let fraction = self.accumulated.as_secs_f64() / self.fixed_timestep.as_secs_f64();
        (fraction as f32).min(1.0_f32.next_down())
    }

    fn elapsed(&mut self, now: Instant) -> Duration {
        self.previous_frame
            .replace(now)
            .map_or(Duration::ZERO, |previous| {
                now.saturating_duration_since(previous)
            })
    }

    #[cfg(feature = "diagnostics")]
    pub(crate) fn skip_simulation(&mut self, now: Instant) -> Duration {
        self.accumulated = Duration::ZERO;
        self.elapsed(now)
    }

    pub(crate) fn advance(&mut self, now: Instant) -> (Duration, u32) {
        let elapsed = self.elapsed(now);
        self.accumulated = self.accumulated.saturating_add(elapsed);

        let timestep_nanos = self.fixed_timestep.as_nanos();
        let accumulated_nanos = self.accumulated.as_nanos();
        let steps = (accumulated_nanos / timestep_nanos).min(u128::from(self.max_fixed_steps));
        // Drop excess whole steps so a slow frame can't keep later frames behind.
        let remainder = accumulated_nanos % timestep_nanos;
        const NANOS_PER_SECOND: u128 = 1_000_000_000;
        self.accumulated = Duration::new(
            (remainder / NANOS_PER_SECOND) as u64,
            (remainder % NANOS_PER_SECOND) as u32,
        );
        (elapsed, steps as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: Duration = Duration::from_millis(10);

    #[test]
    fn accumulates_partial_steps() {
        let mut timing = Timing::new(STEP, 3);
        let start = Instant::now();
        assert_eq!(timing.advance(start), (Duration::ZERO, 0));
        assert_eq!(
            timing.advance(start + Duration::from_millis(6)),
            (Duration::from_millis(6), 0)
        );
        assert_eq!(timing.advance(start + STEP), (Duration::from_millis(4), 1));
    }

    #[test]
    fn drops_excess_steps_and_keeps_remainder() {
        let mut timing = Timing::new(STEP, 3);
        let start = Instant::now();
        timing.advance(start);
        assert_eq!(timing.advance(start + Duration::from_millis(105)).1, 3);
        assert_eq!(timing.interpolation_alpha(), 0.5);
        assert_eq!(timing.advance(start + Duration::from_millis(110)).1, 1);
    }

    #[test]
    fn resets_elapsed_time_and_remainder_after_a_pause() {
        let mut timing = Timing::new(STEP, 3);
        let start = Instant::now();
        timing.advance(start);
        timing.advance(start + Duration::from_millis(9));
        timing.reset();
        assert_eq!(timing.interpolation_alpha(), 0.0);
        let resumed = start + Duration::from_secs(30);
        assert_eq!(timing.advance(resumed), (Duration::ZERO, 0));
        assert_eq!(timing.advance(resumed + Duration::from_millis(1)).1, 0);
    }

    #[test]
    fn interpolation_stays_below_one_after_rounding() {
        let step = Duration::from_secs(1);
        let mut timing = Timing::new(step, 3);
        let start = Instant::now();
        timing.advance(start);
        timing.advance(start + step - Duration::from_nanos(1));
        assert_eq!(timing.interpolation_alpha(), 1.0_f32.next_down());
    }
}
