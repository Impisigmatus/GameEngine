use std::time::Duration;

use crate::{Aabb2, Vec2};

/// Advances a nonnegative ground speed toward a requested speed, with a
/// braking envelope for the remaining distance to a stop. Speeds are in world
/// units per second and acceleration rates in world units per second squared.
pub fn approach_ground_speed(
    current: f32,
    requested: f32,
    acceleration: f32,
    deceleration: f32,
    distance_to_stop: f32,
    delta: Duration,
) -> f32 {
    let target = requested
        .max(0.0)
        .min((2.0 * deceleration.max(0.0) * distance_to_stop.max(0.0)).sqrt());
    let seconds = delta.as_secs_f32();
    if current < target {
        (current.max(0.0) + acceleration.max(0.0) * seconds).min(target)
    } else {
        (current - deceleration.max(0.0) * seconds).max(target)
    }
}

/// Move an axis-aligned body from a nonpenetrating starting position.
///
/// Input magnitude is capped at one, so diagonals do not move faster. Each
/// axis sweeps independently against the nearest obstacle and world boundary,
/// allowing the body to slide when only one axis is blocked.
pub fn move_top_down(
    position: Vec2,
    half_size: Vec2,
    input: Vec2,
    speed: f32,
    delta: Duration,
    bounds: Aabb2,
    walls: &[Aabb2],
) -> Vec2 {
    let min = bounds.min() + half_size;
    let max = bounds.max() - half_size;
    let displacement = input.clamp_length_max(1.0) * (speed * delta.as_secs_f32());
    if !position.is_finite()
        || !half_size.is_finite()
        || !displacement.is_finite()
        || half_size.min_element() <= 0.0
        || !min.cmple(max).all()
        || !speed.is_finite()
        || speed < 0.0
    {
        return position;
    }
    let mut next = position;
    for axis in 0..2 {
        let cross = 1 - axis;
        let center = next[axis];
        let mut target = (center + displacement[axis]).clamp(min[axis], max[axis]);
        for wall in walls {
            let lo = wall.min() - half_size;
            let hi = wall.max() + half_size;
            // Keep edge contacts nonpenetrating when decimal tile coordinates round.
            const EPSILON: f32 = 1e-6;
            if next[cross] <= lo[cross] + EPSILON || next[cross] >= hi[cross] - EPSILON {
                continue;
            }
            if displacement[axis] > 0.0 && center <= lo[axis] + EPSILON {
                target = target.min(lo[axis]);
            }
            if displacement[axis] < 0.0 && center >= hi[axis] - EPSILON {
                target = target.max(hi[axis]);
            }
        }
        next[axis] = target;
    }
    next
}
