use std::{collections::VecDeque, time::Duration};

use crate::{OrthographicCamera, Vec2};

#[derive(Clone, Copy, Debug, Default)]
struct Fade {
    duration: Duration,
    remaining: Duration,
}

impl Fade {
    fn new(duration: Duration) -> Self {
        Self {
            duration,
            remaining: duration,
        }
    }

    fn advance(&mut self, elapsed: Duration) {
        self.remaining = self.remaining.saturating_sub(elapsed);
    }

    fn strength(self) -> f32 {
        if self.remaining.is_zero() {
            0.0
        } else {
            (self.remaining.as_secs_f64() / self.duration.as_secs_f64()) as f32
        }
    }
}

/// A reproducible shake in world units. Apply it only to the render projection.
#[derive(Clone, Copy, Debug)]
pub struct CameraShake2d {
    seed: u64,
    amplitude: f32,
    fade: Fade,
}

impl CameraShake2d {
    pub fn new(seed: u64) -> Self {
        Self {
            seed,
            amplitude: 0.0,
            fade: Fade::default(),
        }
    }

    /// Replace the current shake. Zero duration or invalid amplitude clears it.
    pub fn trigger(&mut self, amplitude: f32, duration: Duration) {
        if amplitude.is_finite() && amplitude > 0.0 {
            self.amplitude = amplitude;
            self.fade = Fade::new(duration);
        } else {
            self.clear();
        }
    }

    pub fn advance(&mut self, elapsed: Duration) {
        self.fade.advance(elapsed);
    }

    pub fn offset(&self) -> Vec2 {
        let strength = self.fade.strength();
        if strength == 0.0 {
            return Vec2::ZERO;
        }
        let elapsed = self.fade.duration - self.fade.remaining;
        let phase = elapsed.as_nanos() / 16_000_000;
        let blend = (elapsed.as_nanos() % 16_000_000) as f32 / 16_000_000.0;
        shake_sample(self.seed, phase as u64).lerp(
            shake_sample(self.seed, (phase as u64).wrapping_add(1)),
            blend,
        ) * (self.amplitude * strength)
    }

    /// Return a modified copy, keeping the simulation camera unchanged.
    pub fn projection(&self, camera: &OrthographicCamera) -> OrthographicCamera {
        OrthographicCamera {
            position: camera.position + self.offset(),
            ..*camera
        }
    }

    pub fn clear(&mut self) {
        self.fade = Fade::default();
    }
}

fn shake_sample(seed: u64, step: u64) -> Vec2 {
    let coordinate = |channel: u64| {
        let mut hash = seed.wrapping_add(
            step.wrapping_mul(2)
                .wrapping_add(channel)
                .wrapping_mul(0x9e3779b97f4a7c15),
        );
        hash = (hash ^ (hash >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        hash = (hash ^ (hash >> 27)).wrapping_mul(0x94d049bb133111eb);
        hash ^= hash >> 31;
        ((hash >> 40) as f32 / 8_388_608.0) - 1.0
    };
    Vec2::new(coordinate(1), coordinate(2)).clamp_length_max(1.0)
}

/// An ECS component that blends a sprite toward a linear RGB color,
/// preserving its original alpha. The caller advances it with visual time.
#[cfg(feature = "desktop")]
#[derive(Clone, Copy, Debug)]
pub struct SpriteFlash2d {
    color: [f32; 3],
    fade: Fade,
}

#[cfg(feature = "desktop")]
impl SpriteFlash2d {
    pub fn new(color: [f32; 3], duration: Duration) -> Self {
        Self {
            color: color.map(|channel| {
                if channel.is_finite() {
                    channel.clamp(0.0, 1.0)
                } else {
                    0.0
                }
            }),
            fade: Fade::new(duration),
        }
    }

    pub fn advance(&mut self, elapsed: Duration) {
        self.fade.advance(elapsed);
    }

    pub fn strength(&self) -> f32 {
        self.fade.strength()
    }

    pub fn clear(&mut self) {
        self.fade = Fade::default();
    }

    pub(super) fn vertex_value(&self) -> [f32; 4] {
        let [red, green, blue] = self.color;
        [red, green, blue, self.strength()]
    }
}

/// A history of world positions with linear fade-out. Samples expire by age
/// or on reaching the capacity, capped at 4096 entries.
pub struct Trail2d {
    lifetime: Duration,
    capacity: usize,
    samples: VecDeque<(Vec2, Fade)>,
}

impl Trail2d {
    pub fn new(capacity: usize, lifetime: Duration) -> Self {
        let capacity = capacity.min(4096);
        Self {
            lifetime,
            capacity,
            samples: VecDeque::with_capacity(capacity),
        }
    }

    /// Add a sample. Nonfinite coordinates and disabled trails are ignored.
    pub fn push(&mut self, position: Vec2) {
        if self.capacity == 0 || self.lifetime.is_zero() || !position.is_finite() {
            return;
        }
        if self.samples.len() == self.capacity {
            self.samples.pop_front();
        }
        self.samples.push_back((position, Fade::new(self.lifetime)));
    }

    pub fn advance(&mut self, elapsed: Duration) {
        self.samples.retain_mut(|(_, fade)| {
            fade.advance(elapsed);
            !fade.remaining.is_zero()
        });
    }

    /// Positions and opacities, from oldest to newest.
    pub fn samples(&self) -> impl Iterator<Item = (Vec2, f32)> + '_ {
        self.samples
            .iter()
            .map(|(position, fade)| (*position, fade.strength()))
    }

    pub fn clear(&mut self) {
        self.samples.clear();
    }
}

/// A local pause measured in fixed simulation ticks.
#[derive(Clone, Copy, Debug, Default)]
pub struct HitStop {
    remaining: u32,
}

impl HitStop {
    /// Pause for at least this many ticks. Overlapping pauses do not add up.
    pub fn trigger(&mut self, ticks: u32) {
        self.remaining = self.remaining.max(ticks);
    }

    /// Return whether to skip this tick of the affected local simulation.
    pub fn consume_fixed_tick(&mut self) -> bool {
        let paused = self.remaining != 0;
        self.remaining = self.remaining.saturating_sub(1);
        paused
    }

    pub fn clear(&mut self) {
        self.remaining = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shake_is_partition_invariant_and_does_not_move_base_camera() {
        let mut shake = CameraShake2d::new(73);
        shake.trigger(0.3, Duration::from_millis(100));
        let mut split = shake;
        shake.advance(Duration::from_millis(30));
        for _ in 0..3 {
            split.advance(Duration::from_millis(10));
        }
        assert_eq!(split.offset(), shake.offset());
        assert!(shake.offset().length() <= 0.21 + f32::EPSILON);
        let camera = OrthographicCamera {
            position: Vec2::ONE,
            height: 2.0,
        };
        assert_ne!(shake.projection(&camera), camera);
        assert_eq!(camera.position, Vec2::ONE);
        shake.advance(Duration::from_millis(70));
        assert_eq!(shake.projection(&camera), camera);
        split.clear();
        assert_eq!(split.offset(), Vec2::ZERO);
    }

    #[cfg(feature = "desktop")]
    #[test]
    fn flash_fades_and_can_be_cleared() {
        let mut flash = SpriteFlash2d::new([1.0, 0.4, 0.0], Duration::from_millis(200));
        flash.advance(Duration::from_millis(100));
        assert_eq!(flash.vertex_value(), [1.0, 0.4, 0.0, 0.5]);
        flash.clear();
        assert_eq!(flash.strength(), 0.0);
    }

    #[test]
    fn trail_is_bounded_and_expires_oldest_first() {
        let step = Duration::from_millis(50);
        let mut trail = Trail2d::new(2, step * 2);
        trail.push(Vec2::ZERO);
        trail.push(Vec2::X);
        trail.advance(step);
        trail.push(Vec2::Y);
        assert_eq!(
            trail.samples().collect::<Vec<_>>(),
            [(Vec2::X, 0.5), (Vec2::Y, 1.0)]
        );
        trail.advance(step);
        assert_eq!(trail.samples().collect::<Vec<_>>(), [(Vec2::Y, 0.5)]);
        trail.advance(step);
        assert_eq!(trail.samples().count(), 0);
    }

    #[test]
    fn hit_stop_consumes_exact_ticks_and_uses_longest_overlap() {
        let mut stop = HitStop::default();
        stop.trigger(3);
        assert!(stop.consume_fixed_tick());
        stop.trigger(1);
        assert!(stop.consume_fixed_tick());
        assert!(stop.consume_fixed_tick());
        assert!(!stop.consume_fixed_tick());
        stop.trigger(1);
        stop.clear();
        assert!(!stop.consume_fixed_tick());
    }
}
