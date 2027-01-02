use crate::{Aabb2, Vec2};

const CONTACT_TOLERANCE: f64 = 1e-6;

/// Input sampled once per fixed simulation tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CharacterInput2d {
    pub horizontal: i32,
    pub vertical: i32,
    pub jump_pressed: bool,
    pub crouch: bool,
}

/// Serializable-by-caller state for fixed-step simulation and rollback.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CharacterState2d {
    pub x: f64,
    pub y: f64,
    pub vx: f64,
    pub vy: f64,
    pub grounded: bool,
    pub on_slope: bool,
    pub on_platform: bool,
    pub crouched: bool,
    pub climbing: bool,
    pub coyote_left: u32,
    pub jump_buffer_left: u32,
    pub scene_tick: u64,
}

/// The statics sampled by a character. Slope endpoints must be ordered left
/// to right. The one-way platform travels from its origin by the supplied
/// horizontal distance and back over four seconds; zero travel is stationary.
#[derive(Clone, Copy, Debug, Default)]
pub struct CharacterTerrain2d<'a> {
    pub colliders: &'a [Aabb2],
    pub slopes: &'a [(Vec2, Vec2)],
    pub platform_motion: Option<(Aabb2, f32)>,
    pub ladders: &'a [Aabb2],
}

/// Fixed-step kinematic AABB character controller. Distances are world units
/// and velocities use world units per second, with positive Y pointing up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CharacterController2d {
    pub half_width: f64,
    pub standing_half_height: f64,
    pub crouched_half_height: f64,
    pub speed: f64,
    pub crouch_speed: f64,
    pub climb_speed: f64,
    pub acceleration: f64,
    pub ground_braking: f64,
    pub gravity: f64,
    pub jump_speed: f64,
    pub coyote_ticks: u32,
    pub jump_buffer_ticks: u32,
}

impl Default for CharacterController2d {
    fn default() -> Self {
        Self {
            half_width: 0.14,
            standing_half_height: 0.14,
            crouched_half_height: 0.075,
            speed: 1.15,
            crouch_speed: 0.58,
            climb_speed: 0.7,
            acceleration: 20.0,
            ground_braking: 28.0,
            gravity: 3.0,
            jump_speed: 2.1,
            coyote_ticks: 2,
            jump_buffer_ticks: 2,
        }
    }
}

impl CharacterController2d {
    /// Advance exactly one tick at the supplied fixed rate in Hz.
    ///
    /// Extents must be finite and positive, and movement parameters must be
    /// finite and nonnegative. A zero tick rate leaves the state unchanged.
    pub fn step(
        &self,
        state: &mut CharacterState2d,
        input: CharacterInput2d,
        scene: &CharacterTerrain2d<'_>,
        hz: u64,
    ) {
        if hz == 0 {
            return;
        }
        let dt = 1.0 / hz as f64;
        let width = self.half_width;
        let crouched_height = self.crouched_half_height;
        let standing_height = self.standing_half_height;
        let mut height = if state.crouched {
            crouched_height
        } else {
            standing_height
        };
        let previous_platform = platform_at(scene, state.scene_tick, hz);
        state.scene_tick = state.scene_tick.wrapping_add(1);
        let platform = platform_at(scene, state.scene_tick, hz);
        let obstacles = scene.colliders;
        if input.crouch != state.crouched {
            let new_height = if input.crouch {
                crouched_height
            } else {
                standing_height
            };
            let y = state.y + new_height - height;
            let blocked = obstacles
                .iter()
                .copied()
                .map(Bounds::from)
                .chain(platform)
                .any(|box_| {
                    state.x - width < box_.max_x - CONTACT_TOLERANCE
                        && state.x + width > box_.min_x + CONTACT_TOLERANCE
                        && y - new_height < box_.max_y - CONTACT_TOLERANCE
                        && y + new_height > box_.min_y + CONTACT_TOLERANCE
                });
            if input.crouch || !blocked {
                state.y = y;
                state.crouched = input.crouch;
                height = new_height;
            }
        }
        if state.on_platform
            && let (Some(previous), Some(current)) = (previous_platform, platform)
        {
            state.x = sweep(
                state.x,
                state.y,
                current.min_x - previous.min_x,
                obstacles,
                width,
                height,
                false,
            )
            .0;
        }
        let was_grounded = state.grounded;
        if state.grounded {
            state.coyote_left = self.coyote_ticks;
        }
        if input.jump_pressed {
            state.jump_buffer_left = self.jump_buffer_ticks;
        }
        let wants_jump = input.jump_pressed || state.jump_buffer_left > 0;
        let can_jump = state.grounded || state.coyote_left > 0 || state.climbing;
        let jumped = wants_jump && can_jump && !state.crouched;
        if jumped {
            state.vy = self.jump_speed;
            state.grounded = false;
            state.on_slope = false;
            state.climbing = false;
            state.coyote_left = 0;
            state.jump_buffer_left = 0;
        }
        let speed = if state.crouched {
            self.crouch_speed
        } else {
            self.speed
        };
        let horizontal = input.horizontal.clamp(-1, 1);
        let desired = f64::from(horizontal) * speed;
        let acceleration = if horizontal == 0 && state.grounded {
            self.ground_braking
        } else {
            self.acceleration
        };
        state.vx += (desired - state.vx).clamp(-acceleration * dt, acceleration * dt);
        let start_x = state.x;
        let (mut x, blocked_x) = sweep(
            state.x,
            state.y,
            state.vx * dt,
            obstacles,
            width,
            height,
            false,
        );
        if blocked_x {
            state.vx = 0.0;
        }

        let mut slope = slope_height(scene, x);
        let was_on_slope = state.on_slope;
        state.on_slope = false;
        let slope_support = slope.or_else(|| {
            let platform = platform?;
            let endpoint = slope_height_at_edge(scene, start_x, x)?;
            (x > platform.min_x - width
                && x < platform.max_x + width
                && (platform.max_y - endpoint).abs() <= CONTACT_TOLERANCE)
                .then_some(endpoint)
        });
        if let Some(y) = slope_support
            && was_on_slope
        {
            let expected = y + height;
            let (adjusted, stopped) = sweep(
                state.y,
                x,
                expected - state.y,
                obstacles,
                width,
                height,
                true,
            );
            if !stopped || (adjusted - expected).abs() < CONTACT_TOLERANCE {
                state.y = expected;
            } else {
                x = start_x;
                slope = slope_height(scene, x);
                state.vx = 0.0;
            }
            state.on_slope = slope.is_some();
        }
        state.x = x;

        let ladder = if !jumped && !state.crouched && (input.vertical != 0 || state.climbing) {
            scene
                .ladders
                .iter()
                .copied()
                .map(Bounds::from)
                .find(|ladder| {
                    (ladder.min_x..=ladder.max_x).contains(&state.x)
                        && (ladder.min_y - height..=ladder.max_y + height).contains(&state.y)
                })
        } else {
            None
        };
        state.climbing = ladder.is_some();
        if state.climbing {
            state.vy = f64::from(input.vertical.clamp(-1, 1)) * self.climb_speed;
        } else {
            state.vy -= self.gravity * dt;
        }
        let (mut y, blocked_y) = sweep(
            state.y,
            state.x,
            state.vy * dt,
            obstacles,
            width,
            height,
            true,
        );
        let mut reached_ladder_end = false;
        if let Some(ladder) = ladder {
            let clamped = y.clamp(ladder.min_y - height, ladder.max_y + height);
            reached_ladder_end = clamped != y;
            y = clamped;
        }
        state.grounded = blocked_y && state.vy < 0.0;
        state.on_platform = false;
        if state.vy < 0.0 {
            if let Some(slope_y) = slope
                && (state.on_slope || state.y - height >= slope_y - CONTACT_TOLERANCE)
                && y <= slope_y + height
            {
                y = slope_y + height;
                state.grounded = true;
                state.on_slope = true;
            }
            if let Some(platform) = platform
                && state.x > platform.min_x - width
                && state.x < platform.max_x + width
                && state.y - height >= platform.max_y - CONTACT_TOLERANCE
                && y <= platform.max_y + height
            {
                y = platform.max_y + height;
                state.grounded = true;
                state.on_slope = false;
                state.on_platform = true;
            }
        }
        state.y = y;
        if blocked_y || state.grounded || reached_ladder_end {
            state.vy = 0.0;
        }
        if !state.grounded && (!was_grounded || jumped) {
            state.coyote_left = state.coyote_left.saturating_sub(1);
        }
        if !input.jump_pressed && (was_grounded || !state.grounded) {
            state.jump_buffer_left = state.jump_buffer_left.saturating_sub(1);
        }
    }
}
#[derive(Clone, Copy)]
struct Bounds {
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
}

impl From<Aabb2> for Bounds {
    fn from(bounds: Aabb2) -> Self {
        Self {
            min_x: f64::from(bounds.min().x),
            min_y: f64::from(bounds.min().y),
            max_x: f64::from(bounds.max().x),
            max_y: f64::from(bounds.max().y),
        }
    }
}

fn platform_at(scene: &CharacterTerrain2d<'_>, tick: u64, hz: u64) -> Option<Bounds> {
    let (origin, travel) = scene.platform_motion?;
    let phase = (tick % (hz.saturating_mul(4))) as f64 / (2.0 * hz as f64);
    let delta = f64::from(travel) * (1.0 - (phase - 1.0).abs());
    let mut bounds = Bounds::from(origin);
    bounds.min_x += delta;
    bounds.max_x += delta;
    Some(bounds)
}

fn sweep(
    center: f64,
    cross: f64,
    delta: f64,
    obstacles: &[Aabb2],
    width: f64,
    height: f64,
    vertical: bool,
) -> (f64, bool) {
    let mut target = center + delta;
    let mut blocked = false;
    for obstacle in obstacles.iter().copied().map(Bounds::from) {
        let (min, max, cross_min, cross_max, extent, cross_extent) = if vertical {
            (
                obstacle.min_y,
                obstacle.max_y,
                obstacle.min_x,
                obstacle.max_x,
                height,
                width,
            )
        } else {
            (
                obstacle.min_x,
                obstacle.max_x,
                obstacle.min_y,
                obstacle.max_y,
                width,
                height,
            )
        };
        if cross <= cross_min - cross_extent + CONTACT_TOLERANCE
            || cross >= cross_max + cross_extent - CONTACT_TOLERANCE
        {
            continue;
        }
        let (near, far) = (min - extent, max + extent);
        if delta > 0.0 && center <= near + CONTACT_TOLERANCE && target >= near {
            (target, blocked) = (near, true);
        }
        if delta < 0.0 && center >= far - CONTACT_TOLERANCE && target <= far {
            (target, blocked) = (far, true);
        }
    }
    (target, blocked)
}

fn slope_height(scene: &CharacterTerrain2d<'_>, x: f64) -> Option<f64> {
    scene.slopes.iter().find_map(|&(left, right)| {
        let (left_x, right_x) = (f64::from(left.x), f64::from(right.x));
        (left_x < right_x && (left_x..=right_x).contains(&x)).then(|| {
            f64::from(left.y)
                + (f64::from(right.y) - f64::from(left.y)) * (x - left_x) / (right_x - left_x)
        })
    })
}

fn slope_height_at_edge(scene: &CharacterTerrain2d<'_>, start: f64, end: f64) -> Option<f64> {
    scene.slopes.iter().find_map(|&(left, right)| {
        let (min, max) = (f64::from(left.x), f64::from(right.x));
        if min >= max || !(min..=max).contains(&start) {
            return None;
        }
        if end < min {
            Some(f64::from(left.y))
        } else if end > max {
            Some(f64::from(right.y))
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_shared_controller_cases() {
        for line in include_str!("../../integration/proto/character-controller.tsv").lines() {
            if line.starts_with('#') {
                continue;
            }
            let fields: Vec<_> = line.split_whitespace().collect();
            let number = |i: usize| fields[i].parse::<f64>().unwrap();
            let flag = |bit| fields[6].parse::<u32>().unwrap() & bit != 0;
            let mut state = CharacterState2d {
                x: number(2),
                y: number(3),
                vx: number(4),
                vy: number(5),
                grounded: flag(1),
                on_slope: flag(2),
                on_platform: flag(4),
                climbing: flag(8),
                crouched: flag(16),
                coyote_left: fields[7].parse().unwrap(),
                jump_buffer_left: fields[8].parse().unwrap(),
                ..Default::default()
            };
            let input = CharacterInput2d {
                horizontal: fields[9].parse().unwrap(),
                vertical: fields[10].parse().unwrap(),
                jump_pressed: fields[11] == "1",
                crouch: state.crouched,
            };
            let bounds = |min_x, min_y, max_x, max_y| {
                Aabb2::new(Vec2::new(min_x, min_y), Vec2::new(max_x, max_y)).unwrap()
            };
            let ladder = [bounds(-0.1, -1.0, 0.1, 1.0)];
            let floor = [bounds(-1.0, -0.5, 1.0, 0.0)];
            let slope = [(Vec2::new(-1.0, -0.5), Vec2::ZERO)];
            let terrain = match fields[1] {
                "empty" => CharacterTerrain2d::default(),
                "ladder" => CharacterTerrain2d {
                    ladders: &ladder,
                    ..Default::default()
                },
                "floor" => CharacterTerrain2d {
                    colliders: &floor,
                    ..Default::default()
                },
                "platform" => CharacterTerrain2d {
                    platform_motion: Some((bounds(-0.2, 0.4, 0.6, 0.5), 0.4)),
                    ..Default::default()
                },
                "seam" => CharacterTerrain2d {
                    slopes: &slope,
                    platform_motion: Some((bounds(-0.05, -0.1, 0.6, 0.0), 0.0)),
                    ..Default::default()
                },
                name => panic!("unknown terrain {name}"),
            };
            CharacterController2d::default().step(&mut state, input, &terrain, 20);
            for (index, actual) in [state.x, state.y, state.vx, state.vy]
                .into_iter()
                .enumerate()
            {
                let expected = number(12 + index);
                assert!(
                    (actual - expected).abs() <= 1e-6,
                    "{} column {index}: {actual} vs {expected}",
                    fields[0]
                );
            }
            let flags = u32::from(state.grounded)
                | u32::from(state.on_slope) << 1
                | u32::from(state.on_platform) << 2
                | u32::from(state.climbing) << 3
                | u32::from(state.crouched) << 4;
            assert_eq!(flags, fields[16].parse::<u32>().unwrap(), "{}", fields[0]);
            assert_eq!(
                state.coyote_left,
                fields[17].parse::<u32>().unwrap(),
                "{}",
                fields[0]
            );
            assert_eq!(
                state.jump_buffer_left,
                fields[18].parse::<u32>().unwrap(),
                "{}",
                fields[0]
            );
        }
    }
}
