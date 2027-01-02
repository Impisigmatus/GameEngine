use std::{collections::VecDeque, f32::consts::PI, time::Duration};

use game_engine::Vec2;

use crate::{
    level::CAT_TURN_RATE,
    mission::Gait,
    quadruped_rig::{Motion, Pose, RoutePreview},
};

const POSTURE_SECONDS: f32 = 0.36;
const REST_DELAY: f32 = 1.0;
const TURN_ON_ROUTE_LIMIT: f32 = 0.382_683_43;

pub fn angle_delta(from: f32, to: f32) -> f32 {
    (to - from + PI).rem_euclid(2.0 * PI) - PI
}

#[derive(Default)]
pub struct CatMotion {
    heading: f32,
    standing: f32,
    idle: f32,
    moving: bool,
    gait: f32,
    pub rig: Motion,
}

impl CatMotion {
    pub fn needs_stop_to_turn(&self, desired: Vec2) -> bool {
        self.moving
            && desired != Vec2::ZERO
            && Vec2::from_angle(self.heading).dot(desired.normalize()) < TURN_ON_ROUTE_LIMIT
    }

    pub fn advance(&mut self, movement: Vec2, dt: Duration) -> Vec2 {
        let seconds = dt.as_secs_f32();
        let was_moving = std::mem::replace(&mut self.moving, false);
        if movement == Vec2::ZERO {
            self.idle += seconds;
            if self.idle >= REST_DELAY {
                self.standing = (self.standing - seconds / POSTURE_SECONDS).max(0.0);
            }
            return Vec2::ZERO;
        }
        self.idle = 0.0;
        if self.standing < 1.0 {
            self.standing = (self.standing + seconds / POSTURE_SECONDS).min(1.0);
            return Vec2::ZERO;
        }
        let target = movement.y.atan2(movement.x);
        let turn = angle_delta(self.heading, target);
        let step = CAT_TURN_RATE * seconds;
        // A rounded route supplies its own continuous tangent. For large
        // changes or a fresh start, turn in place before moving.
        if !(was_moving && turn.abs() <= 0.55) && turn.abs() > step {
            self.heading += turn.clamp(-step, step);
            return Vec2::ZERO;
        }
        self.heading = target;
        self.moving = true;
        movement
    }

    pub fn travelled(&mut self, displacement: Vec2, gait: Gait, delta: Duration) {
        self.travelled_on_route(
            displacement,
            gait,
            delta,
            RoutePreview {
                position: Vec2::ZERO,
                points: &VecDeque::new(),
                coast_to: None,
            },
        );
    }

    pub fn travelled_on_route(
        &mut self,
        displacement: Vec2,
        gait: Gait,
        delta: Duration,
        route: RoutePreview<'_>,
    ) {
        if displacement != Vec2::ZERO {
            self.heading = displacement.y.atan2(displacement.x);
        }
        let target = if self.idle >= 0.22 {
            0.0
        } else {
            match gait {
                Gait::Sneak => -1.0,
                Gait::Walk => 0.0,
                Gait::Run => 1.0,
            }
        };
        let seconds = delta.as_secs_f32();
        let change = seconds / 0.16;
        self.gait += (target - self.gait).clamp(-change, change);
        self.rig.advance_on_route(
            Pose {
                heading: self.heading,
                standing: self.standing,
                gait: self.gait,
            },
            displacement,
            seconds,
            route,
        );
    }

    #[cfg(test)]
    pub(crate) fn heading(&self) -> f32 {
        self.heading
    }
}

pub fn walk_circle(sign: f32) -> (Vec2, VecDeque<Vec2>) {
    let center = Vec2::new(8.0, 8.5);
    let radius = 1.8;
    let points = (1..=64).map(|point| {
        let angle = sign * point as f32 * std::f32::consts::TAU / 32.0;
        center + Vec2::from_angle(angle) * radius
    });
    (center + Vec2::X * radius, points.collect())
}

pub fn showcase_target(tick: u64) -> Option<Vec2> {
    match tick {
        0 => Some(Vec2::new(4.5, 8.5)),
        54 => Some(Vec2::new(5.35, 9.35)),
        80 => Some(Vec2::new(5.35, 9.73)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mission::Mission;

    const TICK: Duration = Duration::from_nanos(16_666_667);

    #[test]
    fn both_circles_cover_all_directions_without_a_stop_midcourse() {
        for sign in [1.0, -1.0] {
            let (start, mut route) = walk_circle(sign);
            let mut mission = Mission::new(false);
            mission.player = start;
            mission.previous_player = start;
            let mut sectors = [false; 16];
            for _ in 0..900 {
                let previous = mission.player;
                mission.step_route(&mut route, Gait::Walk, false, TICK);
                if mission.player != previous {
                    let heading = mission.cat.heading().rem_euclid(2.0 * PI);
                    sectors[(heading * 16.0 / (2.0 * PI)) as usize % 16] = true;
                }
                if route.is_empty() {
                    break;
                }
            }
            assert!(route.is_empty());
            assert!(sectors.into_iter().all(|seen| seen));
            assert!(mission.player.distance(start) < 0.015);
        }
    }

    #[test]
    fn a_new_order_reverses_the_current_sit_without_jumping_to_a_stand() {
        let mut cat = CatMotion {
            standing: 0.45,
            ..Default::default()
        };
        assert_eq!(cat.advance(Vec2::X, TICK), Vec2::ZERO);
        assert!(cat.standing > 0.45 && cat.standing < 0.51);
        for _ in 0..25 {
            cat.advance(Vec2::X, TICK);
        }
        assert!(cat.moving);
    }

    #[test]
    fn actual_displacement_controls_the_heading() {
        let mut cat = CatMotion {
            standing: 1.0,
            ..Default::default()
        };
        assert_eq!(cat.advance(Vec2::X, TICK), Vec2::X);
        cat.travelled(Vec2::new(0.03, 0.01), Gait::Walk, TICK);
        assert!((cat.heading() - 0.01_f32.atan2(0.03)).abs() < 0.0001);
    }

    #[test]
    fn modifiers_blend_the_pose_over_several_ticks() {
        let mut cat = CatMotion {
            standing: 1.0,
            ..Default::default()
        };
        cat.travelled(Vec2::X * 0.05, Gait::Run, TICK);
        assert!((0.0..0.2).contains(&cat.gait));
        let running = cat.gait;
        cat.travelled(Vec2::X * 0.05, Gait::Sneak, TICK);
        assert!(cat.gait < running && cat.gait > -0.2);
        for _ in 0..12 {
            cat.travelled(Vec2::X * 0.03, Gait::Sneak, TICK);
        }
        assert_eq!(cat.gait, -1.0);
    }
}
