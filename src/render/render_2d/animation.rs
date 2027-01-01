use std::{sync::Arc, time::Duration};

/// A frame's rectangle in source pixels, with its origin at the top left.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpriteFrame {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl SpriteFrame {
    #[cfg(feature = "desktop")]
    pub(crate) fn normalized_bounds(self, width: u32, height: u32) -> Option<[[f32; 2]; 2]> {
        let right = self.x.checked_add(self.width)?;
        let bottom = self.y.checked_add(self.height)?;
        if self.width == 0 || self.height == 0 || right > width || bottom > height {
            return None;
        }
        Some([
            [self.x as f32 / width as f32, self.y as f32 / height as f32],
            [right as f32 / width as f32, bottom as f32 / height as f32],
        ])
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AnimationPlayback {
    Loop,
    Once,
}

#[derive(Debug, thiserror::Error, Eq, PartialEq)]
pub enum AnimationError {
    #[error("an animation clip must have at least one frame")]
    Empty,
    #[error("frame dimensions and duration must be positive")]
    InvalidFrame,
    #[error("the animation duration exceeds the supported range")]
    DurationOverflow,
}

/// A marker whose frame index is outside the clip.
#[derive(Debug, thiserror::Error, Eq, PartialEq)]
#[error("animation marker references missing frame {frame}")]
pub struct AnimationMarkerError {
    pub frame: usize,
}

/// A named point on the animation timeline, using a game-defined numeric tag.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AnimationEvent {
    pub frame: usize,
    pub tag: u32,
}

/// Number of markers emitted or omitted in a single advance.
/// Omitted counts saturate at `u128::MAX`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AnimationEventBatch {
    pub emitted: usize,
    pub skipped: u128,
}

#[derive(Clone, Debug)]
struct Marker {
    at: u128,
    event: AnimationEvent,
}

#[derive(Clone, Debug)]
struct TimedFrame {
    rectangle: SpriteFrame,
    ends_at: Duration,
}

/// A reusable clip. Clones share an immutable frame table.
#[derive(Clone, Debug)]
pub struct AnimationClip {
    frames: Arc<[TimedFrame]>,
    markers: Arc<[Marker]>,
    duration: Duration,
    playback: AnimationPlayback,
}

impl AnimationClip {
    pub fn new(
        playback: AnimationPlayback,
        frames: impl IntoIterator<Item = (SpriteFrame, Duration)>,
    ) -> Result<Self, AnimationError> {
        let mut duration = Duration::ZERO;
        let mut timed = Vec::new();
        for (rectangle, frame_time) in frames {
            if rectangle.width == 0 || rectangle.height == 0 || frame_time.is_zero() {
                return Err(AnimationError::InvalidFrame);
            }
            duration = duration
                .checked_add(frame_time)
                .ok_or(AnimationError::DurationOverflow)?;
            timed.push(TimedFrame {
                rectangle,
                ends_at: duration,
            });
        }
        if timed.is_empty() {
            return Err(AnimationError::Empty);
        }
        Ok(Self {
            frames: timed.into(),
            markers: Arc::default(),
            duration,
            playback,
        })
    }
    /// Replace the marker table. Frame indices start at zero. Markers at the
    /// same frame are emitted in registration order.
    pub fn with_markers(
        mut self,
        markers: impl IntoIterator<Item = (usize, u32)>,
    ) -> Result<Self, AnimationMarkerError> {
        let mut table = Vec::new();
        for (frame, tag) in markers {
            if frame >= self.frames.len() {
                return Err(AnimationMarkerError { frame });
            }
            let at = if frame == 0 {
                0
            } else {
                self.frames[frame - 1].ends_at.as_nanos()
            };
            table.push(Marker {
                at,
                event: AnimationEvent { frame, tag },
            });
        }
        table.sort_by_key(|marker| marker.at);
        self.markers = table.into();
        Ok(self)
    }
}

/// Playback state for an animated sprite. Advance it from the game loop.
#[derive(Clone, Debug)]
pub struct Animator {
    clip: AnimationClip,
    elapsed_nanos: u128,
    entered: bool,
}

impl Animator {
    pub fn new(clip: AnimationClip) -> Self {
        Self {
            clip,
            elapsed_nanos: 0,
            entered: false,
        }
    }

    pub fn reset(&mut self) {
        self.elapsed_nanos = 0;
        self.entered = false;
    }

    pub fn finished(&self) -> bool {
        self.clip.playback == AnimationPlayback::Once
            && self.elapsed_nanos == self.clip.duration.as_nanos()
    }

    /// Advances by any representable duration without iterating over missed frames.
    pub fn advance(&mut self, elapsed: Duration) {
        self.entered = true;
        let total = self.elapsed_nanos + elapsed.as_nanos();
        let duration = self.clip.duration.as_nanos();
        self.elapsed_nanos = match self.clip.playback {
            AnimationPlayback::Loop => total % duration,
            AnimationPlayback::Once => total.min(duration),
        };
    }

    /// Advance playback and append at most `max_events` markers to `out`.
    ///
    /// Frame zero is emitted on the first call after creation or reset
    /// (even with zero elapsed time), and on each loop wrap. Later calls emit
    /// frame entries in the interval (previous time, new time]. A plain
    /// [`Self::advance`] consumes entries without emitting them. Once clips
    /// never emit a wrap. Skipped markers are counted without iterating over
    /// them and are not carried forward.
    pub fn advance_with_events(
        &mut self,
        elapsed: Duration,
        max_events: usize,
        out: &mut Vec<AnimationEvent>,
    ) -> AnimationEventBatch {
        let start = self.elapsed_nanos;
        let end = start + elapsed.as_nanos();
        let entering = !self.entered;
        self.advance(elapsed);
        let markers = &self.clip.markers;
        if markers.is_empty() {
            return AnimationEventBatch::default();
        }

        let first = markers
            .partition_point(|marker| marker.at < start || (!entering && marker.at == start));
        let duration = self.clip.duration.as_nanos();
        let (loops, local_end) = match self.clip.playback {
            AnimationPlayback::Loop => (end / duration, end % duration),
            AnimationPlayback::Once => (0, end.min(duration)),
        };
        let last = markers.partition_point(|marker| marker.at <= local_end);
        let count = if loops == 0 {
            (last - first) as u128
        } else {
            (loops - 1)
                .saturating_mul(markers.len() as u128)
                .saturating_add((markers.len() - first) as u128)
                .saturating_add(last as u128)
        };
        let emitted = count.min(max_events as u128) as usize;
        out.extend(
            markers[first..]
                .iter()
                .chain(markers.iter().cycle())
                .take(emitted)
                .map(|marker| marker.event),
        );
        AnimationEventBatch {
            emitted,
            skipped: count - emitted as u128,
        }
    }

    pub fn frame(&self) -> SpriteFrame {
        let index = self
            .clip
            .frames
            .partition_point(|frame| frame.ends_at.as_nanos() <= self.elapsed_nanos);
        self.clip.frames[index.min(self.clip.frames.len() - 1)].rectangle
    }
}

/// Switch clips in response to game-defined state changes.
///
/// To draw with the existing sprite renderer, store this controller beside
/// the entity and publish its `Animator` as the sprite component, or use
/// [`Self::animator_mut`] and render its current frame directly.
pub struct AnimationStateMachine<S> {
    state: S,
    animator: Animator,
}

impl<S: PartialEq> AnimationStateMachine<S> {
    pub fn new(state: S, clip: AnimationClip) -> Self {
        Self {
            state,
            animator: Animator::new(clip),
        }
    }

    pub fn state(&self) -> &S {
        &self.state
    }

    pub fn animator(&self) -> &Animator {
        &self.animator
    }

    pub fn animator_mut(&mut self) -> &mut Animator {
        &mut self.animator
    }

    /// Start a new clip from its first frame when the state changes.
    /// A repeated state leaves the current playback untouched.
    pub fn transition(&mut self, state: S, clip: AnimationClip) -> bool {
        if self.state == state {
            return false;
        }
        self.state = state;
        self.animator = Animator::new(clip);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: SpriteFrame = SpriteFrame {
        x: 0,
        y: 0,
        width: 8,
        height: 8,
    };
    const SECOND: SpriteFrame = SpriteFrame { x: 8, ..FIRST };

    fn animator(playback: AnimationPlayback) -> Animator {
        Animator::new(
            AnimationClip::new(
                playback,
                [
                    (FIRST, Duration::from_millis(100)),
                    (SECOND, Duration::from_millis(200)),
                ],
            )
            .unwrap(),
        )
    }

    fn marked(playback: AnimationPlayback) -> AnimationClip {
        animator(playback)
            .clip
            .with_markers([(1, 21), (0, 10), (1, 22)])
            .unwrap()
    }

    fn tags(events: &[AnimationEvent]) -> Vec<u32> {
        events.iter().map(|event| event.tag).collect()
    }

    #[test]
    fn markers_keep_frame_order_at_exact_boundaries_and_loop_wraps() {
        let mut animator = Animator::new(marked(AnimationPlayback::Loop));
        let mut out = Vec::new();
        animator.advance_with_events(Duration::ZERO, 8, &mut out);
        animator.advance_with_events(Duration::ZERO, 8, &mut out);
        animator.advance_with_events(Duration::from_millis(100), 8, &mut out);
        assert_eq!(animator.frame(), SECOND);
        assert_eq!(tags(&out), [10, 21, 22]);
        out.clear();
        let batch = animator.advance_with_events(Duration::from_millis(600), 8, &mut out);
        assert_eq!(tags(&out), [10, 21, 22, 10, 21, 22]);
        assert_eq!(
            batch,
            AnimationEventBatch {
                emitted: 6,
                skipped: 0
            }
        );
        assert_eq!(animator.frame(), SECOND);
    }

    #[test]
    fn marker_limit_still_advances_to_the_correct_frame_for_large_steps() {
        let mut animator = Animator::new(marked(AnimationPlayback::Loop));
        let mut control = animator.clone();
        let mut out = Vec::new();
        let batch = animator.advance_with_events(Duration::MAX, 2, &mut out);
        control.advance(Duration::MAX);
        assert_eq!(animator.frame(), control.frame());
        assert_eq!(tags(&out), [10, 21]);
        let total = Duration::MAX.as_nanos();
        let expected = 3 * (total / 300_000_000)
            + if total % 300_000_000 >= 100_000_000 {
                3
            } else {
                1
            };
        assert_eq!(batch.skipped, expected - 2);
        assert_eq!(
            animator
                .advance_with_events(Duration::ZERO, 8, &mut out)
                .emitted,
            0
        );
    }

    #[test]
    fn once_and_reset_emit_entries_only_once_and_plain_advance_consumes_them() {
        let mut animator = Animator::new(marked(AnimationPlayback::Once));
        let mut out = Vec::new();
        animator.advance(Duration::from_millis(100));
        assert_eq!(
            animator
                .advance_with_events(Duration::MAX, 8, &mut out)
                .emitted,
            0
        );
        assert!(animator.finished());
        animator.reset();
        assert_eq!(
            animator
                .advance_with_events(Duration::MAX, 0, &mut out)
                .skipped,
            3
        );
        assert!(animator.finished());
        assert!(out.is_empty());
    }

    #[test]
    fn changing_state_restarts_without_old_events_and_reselecting_does_not_restart() {
        let looped = marked(AnimationPlayback::Loop);
        let once = marked(AnimationPlayback::Once);
        let mut machine = AnimationStateMachine::new("loop", looped.clone());
        machine.animator_mut().advance(Duration::from_millis(100));
        assert!(!machine.transition("loop", looped));
        assert_eq!(machine.animator().frame(), SECOND);
        assert!(machine.transition("once", once));
        assert_eq!(machine.state(), &"once");
        let mut out = Vec::new();
        machine
            .animator_mut()
            .advance_with_events(Duration::ZERO, 8, &mut out);
        assert_eq!(tags(&out), [10]);
        assert_eq!(machine.animator().frame(), FIRST);
    }

    #[test]
    fn markers_reject_missing_frames() {
        assert_eq!(
            marked(AnimationPlayback::Loop)
                .with_markers([(2, 0)])
                .unwrap_err(),
            AnimationMarkerError { frame: 2 },
        );
    }

    #[test]
    fn loop_respects_unequal_frame_durations_and_large_deltas() {
        let mut animator = animator(AnimationPlayback::Loop);
        animator.advance(Duration::from_millis(99));
        assert_eq!(animator.frame(), FIRST);
        animator.advance(Duration::from_millis(1));
        assert_eq!(animator.frame(), SECOND);
        animator.advance(Duration::from_millis(300_200));
        assert_eq!(animator.frame(), FIRST);
        assert!(!animator.finished());
    }

    #[test]
    fn one_shot_keeps_the_last_frame_until_reset() {
        let mut animator = animator(AnimationPlayback::Once);
        animator.advance(Duration::MAX);
        assert!(animator.finished());
        assert_eq!(animator.frame(), SECOND);
        animator.reset();
        assert!(!animator.finished());
        assert_eq!(animator.frame(), FIRST);
    }

    #[test]
    fn empty_zero_duration_and_overflowing_clips_are_rejected() {
        let make = |frames| AnimationClip::new(AnimationPlayback::Loop, frames);
        assert_eq!(make(vec![]).unwrap_err(), AnimationError::Empty);
        assert_eq!(
            make(vec![(FIRST, Duration::ZERO)]).unwrap_err(),
            AnimationError::InvalidFrame
        );
        assert_eq!(
            make(vec![
                (FIRST, Duration::MAX),
                (SECOND, Duration::from_nanos(1))
            ])
            .unwrap_err(),
            AnimationError::DurationOverflow,
        );
    }
}
