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

#[derive(Clone, Debug)]
struct TimedFrame {
    rectangle: SpriteFrame,
    ends_at: Duration,
}

/// A reusable clip. Clones share an immutable frame table.
#[derive(Clone, Debug)]
pub struct AnimationClip {
    frames: Arc<[TimedFrame]>,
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
            duration,
            playback,
        })
    }
}

/// Playback state for an animated sprite. Advance it from the game loop.
#[derive(Clone, Debug)]
pub struct Animator {
    clip: AnimationClip,
    elapsed_nanos: u128,
}

impl Animator {
    pub fn new(clip: AnimationClip) -> Self {
        Self {
            clip,
            elapsed_nanos: 0,
        }
    }

    pub fn reset(&mut self) {
        self.elapsed_nanos = 0;
    }

    pub fn finished(&self) -> bool {
        self.clip.playback == AnimationPlayback::Once
            && self.elapsed_nanos == self.clip.duration.as_nanos()
    }

    /// Advances by any representable duration without iterating over missed frames.
    pub fn advance(&mut self, elapsed: Duration) {
        let total = self.elapsed_nanos + elapsed.as_nanos();
        let duration = self.clip.duration.as_nanos();
        self.elapsed_nanos = match self.clip.playback {
            AnimationPlayback::Loop => total % duration,
            AnimationPlayback::Once => total.min(duration),
        };
    }

    pub fn frame(&self) -> SpriteFrame {
        let index = self
            .clip
            .frames
            .partition_point(|frame| frame.ends_at.as_nanos() <= self.elapsed_nanos);
        self.clip.frames[index.min(self.clip.frames.len() - 1)].rectangle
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
