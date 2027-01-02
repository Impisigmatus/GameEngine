use std::{collections::VecDeque, time::Duration};

use game_engine::{
    Noise2d, PerceptionMemory, PerceptionState, PerceptionThresholds, Vec2, VisionCone2d,
    VisionObservation, approach_ground_speed, move_top_down,
};

use crate::level::{ARRIVAL_DISTANCE, CAT_HALF_EXTENT, Level, route_speed_limit};

const BRAKING: f32 = 5.6 / 0.15;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Outbound,
    Returning,
    Escaped,
    Caught,
}

#[derive(Clone, Copy)]
pub struct InputFrame {
    pub movement: Vec2,
    pub gait: Gait,
    pub throw: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Gait {
    Sneak,
    #[default]
    Walk,
    Run,
}

impl Gait {
    pub fn from_held(control: bool, shift: bool) -> Self {
        match (control, shift) {
            (true, _) => Self::Sneak,
            (false, true) => Self::Run,
            _ => Self::Walk,
        }
    }

    fn acceleration(self) -> f32 {
        self.speed()
            / match self {
                Self::Sneak | Self::Walk => 0.20,
                Self::Run => 0.275,
            }
    }

    fn effective(self, previous: Self, actual_speed: f32) -> Self {
        let run_threshold = if previous == Self::Run { 3.95 } else { 4.10 };
        if actual_speed > run_threshold {
            Self::Run
        } else if self == Self::Sneak && actual_speed <= Self::Sneak.speed() * 1.05 {
            Self::Sneak
        } else {
            Self::Walk
        }
    }

    pub fn speed(self) -> f32 {
        match self {
            Self::Sneak => 2.0,
            Self::Walk => 3.8,
            Self::Run => 5.6,
        }
    }

    pub fn range(self) -> f32 {
        match self {
            Self::Sneak => 3.0,
            Self::Walk => 5.5,
            Self::Run => 7.5,
        }
    }
}

pub struct Guard {
    pub motion: crate::dog::DogMotion,
    pub position: Vec2,
    pub previous_position: Vec2,
    pub facing: Vec2,
    pub stunned: u64,
    pub memory: PerceptionMemory,
    investigate: Option<(Vec2, u64)>,
    waypoint: usize,
}

pub struct Mission {
    pub cat: crate::cat::CatMotion,
    pub player_speed: f32,
    pub level: Level,
    pub phase: Phase,
    pub player: Vec2,
    pub previous_player: Vec2,
    pub gait: Gait,
    pub guard: Guard,
    pub nut: Option<Vec2>,
    pub noise: Option<(Vec2, u64)>,
    pub tick: u64,
    pub facing: Vec2,
    replan_after_coast: Option<Vec2>,
    route_destination: Option<Vec2>,
}

impl Mission {
    pub fn new(continuing: bool) -> Self {
        let level = Level::terminal();
        let phase = if continuing {
            Phase::Returning
        } else {
            Phase::Outbound
        };
        let player = if continuing {
            level.journal
        } else {
            level.train
        };
        let guard = Guard {
            motion: Default::default(),
            position: level.patrol[usize::from(continuing)],
            previous_position: level.patrol[usize::from(continuing)],
            waypoint: 0,
            facing: Vec2::X,
            stunned: 0,
            memory: PerceptionMemory::default(),
            investigate: None,
        };
        Self {
            cat: Default::default(),
            replan_after_coast: None,
            route_destination: None,
            player_speed: 0.0,
            nut: Some(level.nut),
            level,
            phase,
            player,
            previous_player: player,
            gait: Gait::Walk,
            guard,
            facing: Vec2::X,
            noise: None,
            tick: 0,
        }
    }

    pub fn replace_route(&mut self, route: &mut VecDeque<Vec2>, target: Vec2) -> bool {
        let Some(mut path) = self.level.click_route(self.player, target) else {
            return false;
        };
        self.replan_after_coast = None;
        let old_direction = (self.player - self.previous_player).normalize_or_zero();
        let next = path[0];
        let desired = (next - self.player).normalize_or_zero();
        if self.player_speed > 0.2 && old_direction.dot(desired) < 0.98 {
            let braking_distance = self.player_speed * self.player_speed / (2.0 * BRAKING);
            let room = self.player.distance(next);
            // Give the curve a tangent approach as well as a braking
            // distance. Try a shorter lead if a wall cuts the approach.
            let lead = (braking_distance + 0.35).max(0.65).min(room * 0.5);
            let curve = [lead, lead * 0.8, lead * 0.65]
                .into_iter()
                .find_map(|distance| {
                    let corner = self.player + old_direction * distance;
                    self.level.corner_path(self.player, corner, next)
                });
            if let Some(curve) = curve {
                path.splice(..0, curve);
            } else {
                self.replan_after_coast = path.last().copied();
            }
        }
        *route = path.into();
        true
    }

    pub fn step_route(
        &mut self,
        route: &mut std::collections::VecDeque<Vec2>,
        gait: Gait,
        throw: bool,
        delta: Duration,
    ) -> bool {
        if matches!(self.phase, Phase::Escaped | Phase::Caught) {
            route.clear();
            self.cat.advance(Vec2::ZERO, delta);
            self.cat.travelled(Vec2::ZERO, self.gait, delta);
            self.previous_player = self.player;
            self.guard.previous_position = self.guard.position;
            return false;
        }
        let seconds = delta.as_secs_f32();
        while route.front().is_some_and(|point| {
            let finishing_slowly = route.len() == 1 && self.player_speed <= BRAKING * seconds;
            let tolerance = if finishing_slowly {
                ARRIVAL_DISTANCE
            } else {
                0.0001
            };
            point.distance(self.player) < tolerance
        }) {
            route.pop_front();
        }
        if route.is_empty() {
            self.replan_after_coast = None;
        }
        let desired = route
            .front()
            .map_or(Vec2::ZERO, |&point| point - self.player);
        let old_direction = (self.player - self.previous_player).normalize_or_zero();
        let turn_speed = approach_ground_speed(
            self.player_speed,
            0.0,
            gait.acceleration(),
            BRAKING,
            f32::INFINITY,
            delta,
        );
        let destination = route.back().copied();
        let new_order = self.route_destination != destination;
        self.route_destination = destination;
        let must_brake = self.replan_after_coast.is_some()
            || (new_order && self.cat.needs_stop_to_turn(desired));
        let coast = old_direction * turn_speed * seconds;
        let (step, reached) = if must_brake
            && coast.length_squared() > 1e-8
            && self
                .level
                .body_clear(self.player, self.player + coast, CAT_HALF_EXTENT)
        {
            if self.replan_after_coast.is_none() {
                self.replan_after_coast = route.back().copied();
            }
            (coast, 0)
        } else if let Some(target) = self.replan_after_coast.take() {
            *route = self
                .level
                .click_route(self.player, target)
                .unwrap_or_default()
                .into();
            (Vec2::ZERO, 0)
        } else {
            let limit = route_speed_limit(route, self.player, BRAKING, seconds);
            let speed = approach_ground_speed(
                self.player_speed,
                gait.speed().min(limit),
                gait.acceleration(),
                BRAKING,
                f32::INFINITY,
                delta,
            );
            self.level.route_step(route, self.player, speed * seconds)
        };
        let intent = step.normalize_or_zero();
        let step_speed = step.length() / seconds.max(f32::EPSILON);
        let direction = self.cat.advance(intent, delta).normalize_or_zero();
        let before = self.player;
        let collected = self.step_with_speed(
            InputFrame {
                movement: direction,
                gait,
                throw,
            },
            delta,
            step_speed,
            true,
        );
        let displacement = self.player - before;
        if direction != Vec2::ZERO {
            let blocked = displacement.distance_squared(step) > 1e-8;
            if blocked {
                if let Some(&target) = route.back() {
                    let recovered = self
                        .level
                        .click_route(self.player, target)
                        .unwrap_or_default();
                    if recovered.first() != route.front() || displacement.length_squared() > 1e-10 {
                        *route = recovered.into();
                    } else {
                        route.clear();
                    }
                }
            } else {
                route.drain(..reached);
            }
        }
        let coast_to = self.replan_after_coast.map(|_| {
            let stop_distance = self.player_speed * self.player_speed / (2.0 * BRAKING);
            self.player + displacement.normalize_or_zero() * stop_distance
        });
        self.cat.travelled_on_route(
            displacement,
            self.gait,
            delta,
            crate::quadruped_rig::RoutePreview {
                position: self.player,
                points: route,
                coast_to,
            },
        );
        collected
    }

    #[cfg(test)]
    pub fn step(&mut self, input: InputFrame, delta: Duration) -> bool {
        self.step_with_speed(input, delta, input.gait.speed(), false)
    }

    fn step_with_speed(
        &mut self,
        input: InputFrame,
        delta: Duration,
        speed: f32,
        routed: bool,
    ) -> bool {
        self.previous_player = self.player;
        self.guard.previous_position = self.guard.position;
        if matches!(self.phase, Phase::Escaped | Phase::Caught) {
            return false;
        }
        self.tick += 1;
        if self.noise.is_some_and(|(_, until)| until <= self.tick) {
            self.noise = None;
        }
        if input.movement != Vec2::ZERO {
            self.facing = input.movement.normalize_or_zero();
        }
        self.player = move_top_down(
            self.player,
            Vec2::splat(0.23),
            input.movement,
            speed,
            delta,
            self.level.bounds,
            &self.level.walls,
        );
        self.player_speed =
            self.previous_player.distance(self.player) / delta.as_secs_f32().max(f32::EPSILON);
        self.gait = if routed {
            input.gait.effective(self.gait, self.player_speed)
        } else {
            input.gait
        };
        let mut sound = None;
        if self.level.tile(self.player.x as i32, self.player.y as i32) == b'+'
            && self.gait != Gait::Sneak
            && self.previous_player != self.player
            && self.tick.is_multiple_of(18)
        {
            sound = Some(self.player);
        }
        if input.throw && self.nut.is_none() {
            let landing = (1..=16)
                .map(|step| self.player + self.facing * (step as f32 * 0.25))
                .take_while(|&point| self.level.clear(self.player, point))
                .last()
                .unwrap_or(self.player);
            let impact = (1..=16)
                .map(|step| self.player + self.facing * (step as f32 * 0.25))
                .take_while(|&point| self.level.clear(self.player, point))
                .find(|&point| point.distance(self.guard.position) < 0.45);
            if let Some(position) = impact {
                self.guard.stunned = self.tick + 180;
                self.guard.memory = PerceptionMemory::default();
                self.guard.investigate = None;
                self.nut = Some(position);
            } else {
                self.nut = Some(landing);
                sound = Some(landing);
            }
        } else if self
            .nut
            .is_some_and(|point| point.distance(self.player) < 0.38)
        {
            self.nut = None;
        }
        if let Some(origin) = sound {
            self.noise = Some((origin, self.tick + 35));
            if (Noise2d {
                position: origin,
                radius: 7.0,
            })
            .audible_at(self.guard.position)
            {
                self.guard.investigate = Some((origin, self.tick + 220));
            }
        }
        let collected_journal =
            self.phase == Phase::Outbound && self.player.distance(self.level.journal) < 0.52;
        if collected_journal {
            self.phase = Phase::Returning;
            self.guard.waypoint = 1;
        } else if self.phase == Phase::Returning && self.player.distance(self.level.train) < 0.52 {
            self.phase = Phase::Escaped;
            return false;
        }
        if self.guard.stunned <= self.tick {
            self.update_guard(delta);
        } else {
            let guard = &mut self.guard;
            guard.motion.advance(
                Vec2::ZERO,
                guard.facing,
                guard.memory.state(),
                true,
                delta,
                crate::quadruped_rig::RoutePreview {
                    position: guard.position,
                    points: &Default::default(),
                    coast_to: None,
                },
            );
        }
        collected_journal
    }

    pub fn safe_zone_active(&self) -> bool {
        self.phase == Phase::Outbound
    }

    pub fn player_is_safe(&self) -> bool {
        self.safe_zone_active() && Level::in_safe_zone(self.player)
    }

    fn update_guard(&mut self, delta: Duration) {
        let protected = self.safe_zone_active();
        let safe = self.player_is_safe();
        let guard = &mut self.guard;
        let cone = VisionCone2d::new(self.gait.range(), 1.65).unwrap();
        if safe {
            guard.memory = PerceptionMemory::default();
            guard.investigate = None;
        }
        let visible = !safe
            && cone.contains(guard.position, guard.facing, self.player)
            && self
                .level
                .guard_clear(guard.position, self.player, protected);
        guard.memory.update(
            self.tick,
            if visible {
                VisionObservation::Seen(self.player)
            } else {
                VisionObservation::Occluded
            },
            PerceptionThresholds {
                confirm_observations: 18,
                lose_observations: 12,
                remember_ticks: 100,
            },
        );
        if guard.investigate.is_some_and(|(point, until)| {
            self.tick >= until
                || point.distance(guard.position) < 0.3
                || (protected && Level::in_safe_zone(point))
        }) {
            guard.investigate = None;
        }
        if guard.position.distance(self.level.patrol[guard.waypoint]) < 0.15 {
            guard.waypoint ^= 1;
        }
        let target = guard
            .memory
            .last_known()
            .or(guard.investigate.map(|(point, _)| point))
            .unwrap_or(self.level.patrol[guard.waypoint]);
        let route = if self.level.guard_clear(guard.position, target, protected) {
            std::collections::VecDeque::from([target])
        } else {
            self.level
                .guard_route(guard.position, target, protected)
                .into()
        };
        let next = route.front().copied().unwrap_or(guard.position);
        let direction = (next - guard.position).normalize_or_zero();
        let aligned = if direction == Vec2::ZERO {
            false
        } else {
            guard.facing = guard.motion.turn_toward(direction, delta);
            guard.facing.dot(direction) > 0.75
        };
        let chasing = guard.memory.state() == PerceptionState::Detected;
        let speed = if chasing { 6.2 } else { 1.65 };
        let movement = if aligned {
            direction * (next.distance(guard.position) / (speed * delta.as_secs_f32())).min(1.0)
        } else {
            Vec2::ZERO
        };
        guard.position = move_top_down(
            guard.position,
            Vec2::splat(0.18),
            movement,
            speed,
            delta,
            self.level.bounds,
            if protected {
                &self.level.guard_walls
            } else {
                &self.level.walls
            },
        );
        guard.motion.advance(
            guard.position - guard.previous_position,
            guard.facing,
            guard.memory.state(),
            false,
            delta,
            crate::quadruped_rig::RoutePreview {
                position: guard.position,
                points: &route,
                coast_to: None,
            },
        );
        if !safe
            && guard.position.distance(self.player) < 0.45
            && self.level.clear(guard.position, self.player)
        {
            self.phase = Phase::Caught;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: Duration = Duration::from_millis(16);
    const STILL: InputFrame = InputFrame {
        movement: Vec2::ZERO,
        gait: Gait::Walk,
        throw: false,
    };

    #[test]
    fn two_apartment_routes_reach_the_fridge_and_escape() {
        for (name, points) in [
            (
                "north",
                [
                    Vec2::new(14.5, 15.5),
                    Vec2::new(24.5, 15.5),
                    Vec2::new(26.5, 12.5),
                ],
            ),
            (
                "south",
                [
                    Vec2::new(2.5, 4.5),
                    Vec2::new(23.5, 4.5),
                    Vec2::new(27.5, 6.5),
                ],
            ),
        ] {
            let mut mission = Mission::new(false);
            let mut route = VecDeque::new();
            for target in points
                .into_iter()
                .chain([mission.level.journal])
                .chain(points.into_iter().rev())
                .chain([mission.level.train])
            {
                assert!(
                    mission.replace_route(&mut route, target),
                    "{name}: {target:?}"
                );
                for _ in 0..1800 {
                    mission.step_route(
                        &mut route,
                        Gait::Sneak,
                        false,
                        Duration::from_nanos(16_666_667),
                    );
                    assert!(
                        mission.phase != Phase::Caught,
                        "{name}: {target:?} at {:?}, guard at {:?}",
                        mission.player,
                        mission.guard.position
                    );
                    if route.is_empty() || mission.phase == Phase::Escaped {
                        break;
                    }
                }
                assert!(
                    route.is_empty() || mission.phase == Phase::Escaped,
                    "{name}: {target:?}"
                );
            }
            assert!(mission.phase == Phase::Escaped, "{name}");
        }
    }

    #[test]
    fn cat_can_stun_an_alert_guard_and_retreat_to_the_safe_zone() {
        let dt = Duration::from_nanos(16_666_666);
        let mut mission = Mission::new(false);
        let mut route = VecDeque::new();
        assert!(mission.replace_route(&mut route, mission.level.nut));
        for _ in 0..1800 {
            mission.step_route(&mut route, Gait::Run, false, dt);
            if route.is_empty() {
                break;
            }
        }
        assert!(route.is_empty());
        assert!(mission.nut.is_none(), "the cat did not pick up the nut");
        assert!(mission.replace_route(&mut route, Vec2::new(20.5, 7.5)));
        for _ in 0..700 {
            let detected = mission.guard.memory.state() == PerceptionState::Detected;
            mission.step_route(
                &mut route,
                Gait::Walk,
                detected && mission.guard.stunned == 0,
                dt,
            );
            assert!(mission.phase != Phase::Caught);
            if mission.guard.stunned > mission.tick {
                break;
            }
        }
        assert!(mission.guard.stunned > mission.tick);
        assert!(mission.replace_route(&mut route, mission.level.train));
        for _ in 0..600 {
            mission.step_route(&mut route, Gait::Run, false, dt);
            if route.is_empty() {
                break;
            }
        }
        assert!(route.is_empty() && mission.player_is_safe());
        assert!(mission.phase != Phase::Caught);
    }

    #[test]
    fn start_zone_breaks_pursuit_and_blocks_guard_at_the_boundary() {
        let mut mission = Mission::new(false);
        mission.player = Vec2::new(14.85, 7.5);
        mission.guard.position = Vec2::new(15.22, 7.5);
        mission.guard.facing = -Vec2::X;
        mission.guard.investigate = Some((mission.player, 500));
        assert!(mission.player_is_safe());
        for _ in 0..180 {
            mission.step(STILL, STEP);
            assert!(mission.phase == Phase::Outbound);
            assert!(!Level::in_safe_zone(mission.guard.position));
            assert_ne!(mission.guard.memory.state(), PerceptionState::Detected);
        }
        assert!(mission.guard.investigate.is_none());

        mission.player = Vec2::new(15.5, 7.5);
        mission.guard.position = mission.player + Vec2::X * 0.25;
        assert!(!mission.player_is_safe());
        mission.step(STILL, STEP);
        assert!(mission.phase == Phase::Caught);
    }

    #[test]
    fn continuing_after_pickup_has_no_start_zone_protection() {
        let mut mission = Mission::new(true);
        mission.player = Vec2::new(7.5, 7.5);
        mission.guard.position = Vec2::new(7.8, 7.5);
        assert!(!mission.player_is_safe());
        mission.step(STILL, STEP);
        assert!(mission.phase == Phase::Caught);
    }

    #[test]
    fn journal_changes_objective_and_train_ends_mission() {
        let mut mission = Mission::new(false);
        mission.player = mission.level.journal;
        mission.step(STILL, STEP);
        assert!(mission.phase == Phase::Returning);
        mission.player = mission.level.train;
        mission.step(STILL, STEP);
        assert!(mission.phase == Phase::Escaped);
    }

    #[test]
    fn collecting_the_journal_is_reported_even_if_caught_on_the_same_tick() {
        let mut mission = Mission::new(false);
        mission.player = mission.level.journal;
        mission.guard.position = mission.player;
        assert!(mission.step(STILL, STEP));
        assert!(mission.phase == Phase::Caught);
        assert!(!mission.step(STILL, STEP));
    }

    #[test]
    fn thrown_nut_stuns_guard_on_clear_line() {
        let mut mission = Mission::new(false);
        mission.guard.position = mission.player + Vec2::X * 2.0;
        mission.nut = None;
        mission.step(
            InputFrame {
                throw: true,
                ..STILL
            },
            STEP,
        );
        assert!(mission.guard.stunned > mission.tick);
        assert!(mission.nut.is_some());
    }

    #[test]
    fn holding_modifiers_without_a_target_does_not_move_the_cat() {
        let mut mission = Mission::new(false);
        let start = mission.player;
        let mut route = Default::default();
        for gait in [Gait::from_held(true, true), Gait::from_held(false, true)] {
            mission.step_route(&mut route, gait, false, STEP);
            assert_eq!(mission.player, start);
            assert_eq!(mission.player_speed, 0.0);
        }
    }

    #[test]
    fn a_pass_through_waypoint_does_not_interrupt_running() {
        let mut mission = Mission::new(false);
        mission.guard.stunned = u64::MAX;
        let target = Vec2::new(9.0, 8.5);
        let mut route = [target].into();
        for _ in 0..52 {
            mission.step_route(&mut route, Gait::Run, false, STEP);
        }
        let speed = mission.player_speed;
        let waypoint = mission.player + Vec2::X * 0.02;
        route.push_front(waypoint);
        mission.step_route(&mut route, Gait::Run, false, STEP);
        assert!(mission.player.x > waypoint.x);
        assert!((mission.player_speed - speed).abs() < 0.01);
        assert_eq!(mission.gait, Gait::Run);
    }

    #[test]
    fn redirection_at_speed_follows_a_clear_arc_and_reaches_the_click() {
        for gait in [Gait::Sneak, Gait::Walk, Gait::Run] {
            let mut mission = Mission::new(false);
            mission.guard.stunned = u64::MAX;
            let mut route = [Vec2::new(10.0, 8.5)].into();
            for _ in 0..45 {
                mission.step_route(&mut route, gait, false, STEP);
            }
            let target = mission.player + Vec2::new(2.4, 1.0);
            assert!(mission.replace_route(&mut route, target));
            assert!(route.len() > 2, "{gait:?}");
            let mut heading = Vec2::X;
            for _ in 0..180 {
                let previous = mission.player;
                mission.step_route(&mut route, gait, false, STEP);
                let displacement = mission.player - previous;
                assert!(
                    mission
                        .level
                        .body_clear(previous, mission.player, CAT_HALF_EXTENT)
                );
                if displacement.length() > 0.005 {
                    let next = displacement.normalize();
                    let angle = heading.perp_dot(next).atan2(heading.dot(next)).abs();
                    assert!(angle <= 0.13, "{gait:?}: {angle}, {previous:?}, {route:?}");
                    heading = next;
                }
            }
            assert!(mission.player.distance(target) < ARRIVAL_DISTANCE);
        }
    }

    #[test]
    fn braking_into_the_doorway_turn_respects_the_fixed_step_limit() {
        let mut mission = Mission::new(false);
        mission.guard.stunned = u64::MAX;
        let target = Vec2::new(1.75, 4.5);
        let mut route = mission
            .level
            .click_route(mission.player, target)
            .unwrap()
            .into();
        for _ in 0..180 {
            let previous_speed = mission.player_speed;
            mission.step_route(&mut route, Gait::Walk, false, STEP);
            assert!(
                previous_speed - mission.player_speed <= BRAKING * STEP.as_secs_f32() + 0.03,
                "{previous_speed} -> {}, {:?}, {route:?}",
                mission.player_speed,
                mission.player
            );
        }
        assert!(mission.player.distance(target) < ARRIVAL_DISTANCE);
    }

    #[test]
    fn clear_diagonal_retarget_does_not_brake_to_a_stop() {
        let mut mission = Mission::new(false);
        mission.guard.stunned = u64::MAX;
        let mut route = [Vec2::new(9.0, 8.5)].into();
        for _ in 0..45 {
            mission.step_route(&mut route, Gait::Walk, false, STEP);
        }
        let target = mission.player + Vec2::new(1.5, -1.5);
        assert!(mission.replace_route(&mut route, target));
        assert!(route.len() > 2);
        for _ in 0..120 {
            if mission.player.distance(target) <= 0.15 {
                break;
            }
            mission.step_route(&mut route, Gait::Walk, false, STEP);
            assert!(mission.player_speed > 0.25);
        }
        for _ in 0..30 {
            mission.step_route(&mut route, Gait::Walk, false, STEP);
        }
        assert!(mission.player.distance(target) < ARRIVAL_DISTANCE);
    }

    #[test]
    fn a_reversal_brakes_before_turning_and_resumes_toward_the_new_click() {
        let mut mission = Mission::new(false);
        mission.guard.stunned = u64::MAX;
        let delta = Duration::from_secs_f32(1.0 / 60.0);
        let mut route = mission
            .level
            .click_route(mission.player, Vec2::new(9.0, 8.5))
            .unwrap()
            .into();
        for _ in 0..65 {
            mission.step_route(&mut route, Gait::Walk, false, delta);
        }
        let speed = mission.player_speed;
        let at_click = mission.player.x;
        route = mission
            .level
            .click_route(mission.player, Vec2::new(2.5, 8.5))
            .unwrap()
            .into();
        mission.step_route(&mut route, Gait::Walk, false, delta);
        assert!(mission.player.x > at_click);
        assert!(mission.player_speed < speed && mission.player_speed > 0.0);
        for _ in 0..180 {
            mission.step_route(&mut route, Gait::Walk, false, delta);
        }
        assert!(mission.player.distance(Vec2::new(2.5, 8.5)) < 0.015);
    }

    #[test]
    fn held_modifiers_change_effective_gait_without_replacing_the_route() {
        let mut mission = Mission::new(false);
        mission.guard.stunned = u64::MAX;
        let target = Vec2::new(10.0, 8.5);
        let mut route = mission
            .level
            .click_route(mission.player, target)
            .unwrap()
            .into();
        let delta = Duration::from_secs_f32(1.0 / 60.0);
        let mut observed = vec![Gait::Walk];
        let mut previous_speed = 0.0;
        for tick in 0..123 {
            let control = (40..62).contains(&tick) || (99..112).contains(&tick);
            let shift = (78..123).contains(&tick);
            mission.step_route(&mut route, Gait::from_held(control, shift), false, delta);
            assert_eq!(route.back(), Some(&target));
            assert!((mission.player_speed - previous_speed).abs() < 0.64);
            previous_speed = mission.player_speed;
            if observed.last() != Some(&mission.gait) {
                observed.push(mission.gait);
            }
        }
        // Accelerating from a crouch passes through walking speed before a run.
        assert!(
            observed
                == [
                    Gait::Walk,
                    Gait::Sneak,
                    Gait::Walk,
                    Gait::Run,
                    Gait::Walk,
                    Gait::Sneak,
                    Gait::Walk,
                    Gait::Run
                ],
            "unexpected gait sequence: {observed:?}"
        );
        for _ in 0..120 {
            mission.step_route(&mut route, Gait::from_held(false, false), false, delta);
        }
        assert!(mission.player.distance(target) < 0.015);
        assert!(mission.player_speed < 0.001);
        assert!(mission.gait == Gait::Walk);
    }

    #[test]
    fn pursuing_guard_gains_on_the_running_cat() {
        let mut mission = Mission::new(false);
        mission.player = Vec2::new(10.5, 3.5);
        mission.guard.position = Vec2::new(9.0, 3.5);
        mission.guard.facing = Vec2::X;
        mission.guard.memory.update(
            0,
            VisionObservation::Seen(mission.player),
            PerceptionThresholds {
                confirm_observations: 1,
                lose_observations: 12,
                remember_ticks: 100,
            },
        );
        let gap = mission.player.distance(mission.guard.position);
        for _ in 0..50 {
            mission.step(
                InputFrame {
                    movement: Vec2::X,
                    gait: Gait::Run,
                    throw: false,
                },
                STEP,
            );
        }
        assert!(mission.player.distance(mission.guard.position) < gap - 0.3);
    }

    #[test]
    fn wall_blocks_throw_and_guard_vision() {
        let mut mission = Mission::new(false);
        mission.player = Vec2::new(3.5, 11.5);
        mission.guard.position = Vec2::new(8.5, 11.5);
        mission.nut = None;
        mission.step(
            InputFrame {
                throw: true,
                ..STILL
            },
            STEP,
        );
        assert_eq!(mission.guard.stunned, 0);
        assert!(mission.nut.unwrap().x < 4.0);
    }
}
