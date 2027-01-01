use std::time::Duration;

use crate::Vec2;

const MAX_BURST: usize = 64;
const MAX_PARTICLES: usize = 4096;

/// Parameters for a burst of particles moving away from a point.
#[derive(Clone, Copy, Debug)]
pub struct ParticleBurst2d {
    pub count: usize,
    pub lifetime: Duration,
    pub velocity: Vec2,
    pub spread: Vec2,
    pub acceleration: Vec2,
    pub size: [f32; 2],
    pub start_color: [f32; 4],
    pub end_color: [f32; 4],
}

struct Particle {
    position: Vec2,
    velocity: Vec2,
    age: Duration,
    burst: ParticleBurst2d,
}

/// A bounded CPU particle system. Positions and sizes are in world units.
pub struct ParticleSystem2d {
    particles: Vec<Particle>,
    capacity: usize,
    random: u32,
}

impl ParticleSystem2d {
    /// Reserve an explicit capacity without the default constructor's cap.
    /// Each emission is still limited to 64 particles.
    pub fn try_with_capacity(
        capacity: usize,
        seed: u32,
    ) -> Result<Self, std::collections::TryReserveError> {
        let mut particles = Vec::new();
        particles.try_reserve_exact(capacity)?;
        Ok(Self {
            particles,
            capacity,
            random: seed.max(1),
        })
    }

    /// Capacity is capped at 4096. A zero capacity disables the system.
    pub fn new(capacity: usize, seed: u32) -> Self {
        Self {
            particles: Vec::new(),
            capacity: capacity.min(MAX_PARTICLES),
            random: seed.max(1),
        }
    }

    /// Spawn up to 64 particles without evicting existing particles.
    pub fn emit(&mut self, position: Vec2, burst: ParticleBurst2d) {
        if burst.lifetime.is_zero()
            || !position.is_finite()
            || !burst.velocity.is_finite()
            || !burst.spread.is_finite()
            || !burst.acceleration.is_finite()
            || !burst
                .size
                .iter()
                .all(|size| size.is_finite() && *size >= 0.0)
            || !burst
                .start_color
                .into_iter()
                .chain(burst.end_color)
                .all(|value| (0.0..=1.0).contains(&value))
        {
            return;
        }
        let count = burst
            .count
            .min(MAX_BURST)
            .min(self.capacity - self.particles.len());
        for _ in 0..count {
            let variation = Vec2::new(self.signed_random(), self.signed_random());
            let velocity = burst.velocity + variation * burst.spread;
            if velocity.is_finite() {
                self.particles.push(Particle {
                    position,
                    velocity,
                    age: Duration::ZERO,
                    burst,
                });
            }
        }
    }

    /// Advance live particles and remove expired ones.
    pub fn update(&mut self, elapsed: Duration) {
        self.particles.retain_mut(|particle| {
            particle.age = particle.age.saturating_add(elapsed);
            if particle.age >= particle.burst.lifetime {
                return false;
            }
            let dt = elapsed.as_secs_f32();
            particle.position +=
                (particle.velocity + particle.burst.acceleration * (0.5 * dt)) * dt;
            particle.velocity += particle.burst.acceleration * dt;
            particle.position.is_finite() && particle.velocity.is_finite()
        });
    }

    pub fn is_empty(&self) -> bool {
        self.particles.is_empty()
    }

    /// Number of live particles.
    pub fn len(&self) -> usize {
        self.particles.len()
    }

    pub fn clear(&mut self) {
        self.particles.clear();
    }

    #[cfg(any(feature = "desktop", test))]
    pub(crate) fn quads(&self) -> impl Iterator<Item = (Vec2, f32, [f32; 4])> + '_ {
        self.particles.iter().map(|particle| {
            let blend = particle.age.as_secs_f32() / particle.burst.lifetime.as_secs_f32();
            let [start, end] = particle.burst.size;
            let size = start + (end - start) * blend;
            let color = std::array::from_fn(|index| {
                let start = particle.burst.start_color[index];
                let end = particle.burst.end_color[index];
                start + (end - start) * blend
            });
            (particle.position, size, color)
        })
    }

    fn signed_random(&mut self) -> f32 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 17;
        self.random ^= self.random << 5;
        (self.random >> 8) as f32 / 8_388_608.0 - 1.0
    }
}

impl Default for ParticleSystem2d {
    fn default() -> Self {
        Self::new(512, 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_bursts_and_interpolates_until_expiration() {
        let mut particles = ParticleSystem2d::new(70, 1);
        let burst = ParticleBurst2d {
            count: 100,
            lifetime: Duration::from_secs(2),
            velocity: Vec2::X,
            spread: Vec2::ZERO,
            acceleration: Vec2::ZERO,
            size: [1.0, 0.0],
            start_color: [1.0; 4],
            end_color: [0.0; 4],
        };
        particles.emit(Vec2::ZERO, burst);
        assert_eq!(particles.quads().count(), 64);
        particles.emit(Vec2::ZERO, burst);
        assert_eq!(particles.quads().count(), 70);
        particles.update(Duration::from_secs(1));
        assert_eq!(particles.quads().next(), Some((Vec2::X, 0.5, [0.5; 4])));
        particles.update(Duration::from_secs(1));
        assert_eq!(particles.quads().count(), 0);
        particles.emit(Vec2::ZERO, burst);
        particles.clear();
        assert_eq!(particles.quads().count(), 0);
    }
}
