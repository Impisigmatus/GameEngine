use std::time::Duration;

use crate::Vec2;

/// Number of timer cycles crossed by one advance.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TimerTick {
    pub elapsed_cycles: u128,
    pub finished: bool,
}

/// An elapsed-time timer advanced explicitly by the caller.
#[derive(Clone, Copy, Debug)]
pub struct Timer {
    period: Duration,
    elapsed: Duration,
    repeating: bool,
    finished: bool,
}

impl Timer {
    pub fn once(duration: Duration) -> Self {
        Self {
            period: duration,
            elapsed: Duration::ZERO,
            repeating: false,
            finished: false,
        }
    }

    /// Returns `None` for a zero period.
    pub fn repeating(period: Duration) -> Option<Self> {
        (!period.is_zero()).then(|| Self {
            repeating: true,
            ..Self::once(period)
        })
    }

    /// Advance the timer. A zero-duration one-shot fires on its first advance.
    /// A repeating timer reports every elapsed cycle and retains the remainder.
    pub fn advance(&mut self, elapsed: Duration) -> TimerTick {
        if self.repeating {
            let period = self.period.as_nanos();
            let total = self.elapsed.as_nanos() + elapsed.as_nanos();
            let remainder = total % period;
            self.elapsed = Duration::new(
                (remainder / 1_000_000_000) as u64,
                (remainder % 1_000_000_000) as u32,
            );
            return TimerTick {
                elapsed_cycles: total / period,
                finished: false,
            };
        }
        let was_finished = self.finished;
        self.elapsed = self.elapsed.saturating_add(elapsed).min(self.period);
        self.finished = self.elapsed == self.period;
        TimerTick {
            elapsed_cycles: if self.finished && !was_finished { 1 } else { 0 },
            finished: self.finished,
        }
    }

    pub fn reset(&mut self) {
        self.elapsed = Duration::ZERO;
        self.finished = false;
    }
}

/// A curve mapping normalized time to normalized progress.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Easing {
    #[default]
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
}

impl Easing {
    /// Samples the curve after clamping time to [0, 1]. NaN samples the start.
    pub fn sample(self, time: f32) -> f32 {
        let t = if time.is_nan() {
            0.0
        } else {
            time.clamp(0.0, 1.0)
        };
        match self {
            Self::Linear => t,
            Self::EaseIn => t * t,
            Self::EaseOut => t * (2.0 - t),
            Self::EaseInOut => t * t * (3.0 - 2.0 * t),
        }
    }
}

/// Values supported by a tween. Implementations receive a fraction in [0, 1].
pub trait TweenValue: Copy {
    fn interpolate(from: Self, to: Self, fraction: f32) -> Self;
}

impl TweenValue for f32 {
    fn interpolate(from: Self, to: Self, fraction: f32) -> Self {
        from * (1.0 - fraction) + to * fraction
    }
}

impl TweenValue for Vec2 {
    fn interpolate(from: Self, to: Self, fraction: f32) -> Self {
        from * (1.0 - fraction) + to * fraction
    }
}

/// An interpolation between two values advanced on the caller's clock.
#[derive(Clone, Copy, Debug)]
pub struct Tween<T> {
    from: T,
    to: T,
    duration: Duration,
    elapsed: Duration,
    easing: Easing,
}

impl<T: TweenValue> Tween<T> {
    pub fn new(from: T, to: T, duration: Duration, easing: Easing) -> Self {
        Self {
            from,
            to,
            duration,
            elapsed: Duration::ZERO,
            easing,
        }
    }

    pub fn value(&self) -> T {
        self.sample(self.elapsed)
    }

    pub fn finished(&self) -> bool {
        self.elapsed == self.duration
    }

    pub fn advance(&mut self, elapsed: Duration) -> T {
        self.elapsed = self.elapsed.saturating_add(elapsed).min(self.duration);
        self.value()
    }

    pub fn reset(&mut self) {
        self.elapsed = Duration::ZERO;
    }

    fn sample(&self, elapsed: Duration) -> T {
        if elapsed >= self.duration {
            return self.to;
        }
        if elapsed.is_zero() {
            return self.from;
        }
        let fraction = (elapsed.as_secs_f64() / self.duration.as_secs_f64()) as f32;
        T::interpolate(self.from, self.to, self.easing.sample(fraction))
    }
}

struct Scheduled<T, Tag> {
    start: Duration,
    tag: Tag,
    tween: Option<Tween<T>>,
}

impl<T, Tag> Scheduled<T, Tag> {
    fn end(&self) -> Duration {
        self.start
            .saturating_add(self.tween.as_ref().map_or(Duration::ZERO, |t| t.duration))
    }
}

/// A finite schedule of delayed, tagged events and tweens.
///
/// Advance from fixed simulation or visual update time as appropriate.
/// Sequence children start after the previous child; parallel children start
/// together and the group lasts until the longest child finishes. Composing a
/// timeline starts its children over. Durations saturate at `Duration::MAX`.
pub struct ActionTimeline<T, Tag> {
    duration: Duration,
    elapsed: Duration,
    started: bool,
    entries: Vec<Scheduled<T, Tag>>,
}

impl<T: TweenValue, Tag> ActionTimeline<T, Tag> {
    pub fn delay(duration: Duration) -> Self {
        Self {
            duration,
            elapsed: Duration::ZERO,
            started: false,
            entries: Vec::new(),
        }
    }

    pub fn event(tag: Tag) -> Self {
        let mut timeline = Self::delay(Duration::ZERO);
        timeline.entries.push(Scheduled {
            start: Duration::ZERO,
            tag,
            tween: None,
        });
        timeline
    }

    pub fn tween(tag: Tag, tween: Tween<T>) -> Self {
        let mut timeline = Self::delay(tween.duration);
        timeline.entries.push(Scheduled {
            start: Duration::ZERO,
            tag,
            tween: Some(tween),
        });
        timeline
    }

    pub fn sequence(children: impl IntoIterator<Item = Self>) -> Self {
        let mut timeline = Self::delay(Duration::ZERO);
        for child in children {
            let start = timeline.duration;
            timeline.duration = start.saturating_add(child.duration);
            timeline
                .entries
                .extend(child.entries.into_iter().map(|mut entry| {
                    entry.start = entry.start.saturating_add(start);
                    entry
                }));
        }
        timeline
    }

    pub fn parallel(children: impl IntoIterator<Item = Self>) -> Self {
        let mut timeline = Self::delay(Duration::ZERO);
        for child in children {
            timeline.duration = timeline.duration.max(child.duration);
            timeline.entries.extend(child.entries);
        }
        timeline
    }

    pub fn duration(&self) -> Duration {
        self.duration
    }

    pub fn finished(&self) -> bool {
        self.started && self.elapsed == self.duration
    }

    pub fn reset(&mut self) {
        self.elapsed = Duration::ZERO;
        self.started = false;
    }

    /// Advance and emit events reached in this step and a sample for every
    /// active or newly completed tween.
    ///
    /// Callbacks are ordered by event or sample time, with construction order
    /// breaking ties. A large step samples a completed tween at its end.
    /// The first advance includes time zero; subsequent advances never emit the
    /// same event twice. Each call emits at most one callback per entry.
    pub fn advance(
        &mut self,
        elapsed: Duration,
        mut on_value: impl FnMut(&Tag, T),
        mut on_event: impl FnMut(&Tag),
    ) {
        if self.finished() {
            return;
        }
        let from = self.elapsed;
        let to = from.saturating_add(elapsed).min(self.duration);
        let mut due: Vec<_> = self
            .entries
            .iter()
            .filter_map(|entry| {
                let end = entry.end();
                (entry.start <= to && (!self.started || end > from)).then_some((end.min(to), entry))
            })
            .collect();
        due.sort_by_key(|(time, _)| *time);
        for (time, entry) in due {
            if let Some(tween) = entry.tween {
                let value = if time == entry.end() {
                    tween.to
                } else {
                    tween.sample(time - entry.start)
                };
                on_value(&entry.tag, value);
            } else {
                on_event(&entry.tag);
            }
        }
        self.elapsed = to;
        self.started = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    #[test]
    fn timer_keeps_a_remainder_and_counts_large_steps() {
        let mut timer = Timer::repeating(ms(10)).unwrap();
        assert_eq!(timer.advance(ms(27)).elapsed_cycles, 2);
        assert_eq!(timer.advance(ms(3)).elapsed_cycles, 1);
        timer.reset();
        assert_eq!(timer.advance(ms(3)).elapsed_cycles, 0);
        let mut timer = Timer::repeating(Duration::from_nanos(1)).unwrap();
        assert_eq!(
            timer.advance(Duration::MAX).elapsed_cycles,
            Duration::MAX.as_nanos()
        );
    }

    #[test]
    fn one_shot_and_tween_have_defined_zero_and_boundaries() {
        assert!(Timer::repeating(Duration::ZERO).is_none());
        let mut timer = Timer::once(Duration::ZERO);
        assert_eq!(timer.advance(Duration::ZERO).elapsed_cycles, 1);
        assert_eq!(timer.advance(Duration::MAX).elapsed_cycles, 0);
        assert!(timer.advance(Duration::ZERO).finished);
        let mut tween = Tween::new(Vec2::ZERO, Vec2::ONE, ms(100), Easing::EaseIn);
        assert_eq!(tween.advance(ms(50)), Vec2::splat(0.25));
        assert_eq!(tween.advance(Duration::MAX), Vec2::ONE);
        tween.reset();
        assert_eq!(tween.value(), Vec2::ZERO);
        assert_eq!(
            Tween::new(0.0_f32, 2.0, Duration::ZERO, Easing::Linear).value(),
            2.0
        );
    }

    fn scenario() -> ActionTimeline<f32, &'static str> {
        ActionTimeline::sequence([
            ActionTimeline::event("start"),
            ActionTimeline::parallel([
                ActionTimeline::sequence([
                    ActionTimeline::delay(ms(20)),
                    ActionTimeline::event("middle"),
                ]),
                ActionTimeline::tween("x", Tween::new(0.0, 10.0, ms(100), Easing::Linear)),
            ]),
            ActionTimeline::event("end"),
        ])
    }

    #[test]
    fn timeline_sequence_parallel_and_reset() {
        let mut timeline = scenario();
        assert_eq!(timeline.duration(), ms(100));
        let events = RefCell::new(Vec::new());
        timeline.advance(
            Duration::MAX,
            |tag, value| events.borrow_mut().push((*tag, value)),
            |tag| events.borrow_mut().push((*tag, -1.0)),
        );
        assert_eq!(
            events.into_inner(),
            [
                ("start", -1.0),
                ("middle", -1.0),
                ("x", 10.0),
                ("end", -1.0)
            ]
        );
        assert!(timeline.finished());
        timeline.reset();
        let mut tags = Vec::new();
        let mut sampled = 0.0;
        for elapsed in [ms(0), ms(20), ms(30), ms(50), Duration::MAX] {
            timeline.advance(elapsed, |_, value| sampled = value, |tag| tags.push(*tag));
        }
        assert_eq!(tags, ["start", "middle", "end"]);
        assert_eq!(sampled, 10.0);
    }
}
