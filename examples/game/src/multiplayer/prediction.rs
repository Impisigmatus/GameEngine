use std::collections::VecDeque;

use game_engine::{Aabb2, Vec2};

use crate::multiplayer::network::{
    SceneGeometry,
    protocol::{InputCommand, PlayerMotion, PredictionState},
};

const CONTACT_TOLERANCE: f64 = 1e-6;
const MAX_PENDING: usize = 12;

#[derive(Default)]
pub(crate) struct Prediction {
    state: Option<PredictionState>,
    pending: VecDeque<InputCommand>,
    correction: Vec2,
    pub(crate) last_correction: Option<(f32, bool)>,
}

impl Prediction {
    pub(crate) fn reconcile(&mut self, state: PredictionState, scene: &SceneGeometry) {
        self.reconcile_at_hz(state, scene, 20);
    }

    pub(crate) fn reconcile_at_hz(
        &mut self,
        state: PredictionState,
        scene: &SceneGeometry,
        hz: u64,
    ) {
        if self
            .state
            .is_some_and(|old| old.respawn_epoch != state.respawn_epoch)
        {
            *self = Self {
                state: Some(state),
                ..Self::default()
            };
            return;
        }
        let old_position = self.state.as_ref().map(position);
        self.pending
            .retain(|command| command.sequence > state.acknowledged_input);
        let mut state = state;
        for command in &self.pending {
            step_input_interval(&mut state, command, scene, hz);
        }
        let difference = old_position.map_or(Vec2::ZERO, |old| old - position(&state));
        let snapped = difference.length_squared() > 0.12_f32.powi(2);
        self.last_correction = old_position.map(|_| (difference.length(), snapped));
        self.correction = if !snapped {
            self.correction + difference
        } else {
            Vec2::ZERO
        };
        self.state = Some(state);
    }

    pub(crate) fn push(&mut self, command: InputCommand, scene: &SceneGeometry) {
        self.push_at_hz(command, scene, 20);
    }

    pub(crate) fn push_at_hz(&mut self, command: InputCommand, scene: &SceneGeometry, hz: u64) {
        if let Some(state) = &mut self.state
            && self.pending.len() < MAX_PENDING
        {
            let previous = position(state);
            step_input_interval(state, &command, scene, hz);
            // Keep the displayed position continuous across prediction ticks.
            self.correction += previous - position(state);
            self.pending.push_back(command);
        }
    }

    pub(crate) fn smooth(&mut self, elapsed: f32) {
        self.correction *= (-elapsed * 16.0).exp();
    }

    pub(crate) fn position(&self) -> Option<Vec2> {
        self.state
            .as_ref()
            .map(|state| position(state) + self.correction)
    }

    pub(crate) fn pose(&self) -> Option<(bool, PlayerMotion)> {
        let state = self.state.as_ref()?;
        let motion = if !state.grounded {
            if state.vy > 0.0 {
                PlayerMotion::Jump
            } else {
                PlayerMotion::Fall
            }
        } else if state.vx != 0.0 {
            PlayerMotion::Walk
        } else {
            PlayerMotion::Idle
        };
        Some((state.crouched, motion))
    }
}

fn position(state: &PredictionState) -> Vec2 {
    Vec2::new(state.x as f32, state.y as f32)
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

fn platform_at(scene: &SceneGeometry, tick: u64, hz: u64) -> Option<Bounds> {
    let (origin, travel) = scene.platform_motion?;
    let phase = (tick % (4 * hz)) as f64 / (2 * hz) as f64;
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

fn slope_height(scene: &SceneGeometry, x: f64) -> Option<f64> {
    scene.slopes.iter().find_map(|&(left, right)| {
        let (left_x, right_x) = (f64::from(left.x), f64::from(right.x));
        (left_x..=right_x).contains(&x).then(|| {
            f64::from(left.y)
                + (f64::from(right.y) - f64::from(left.y)) * (x - left_x) / (right_x - left_x)
        })
    })
}

fn step_input_interval(
    state: &mut PredictionState,
    input: &InputCommand,
    scene: &SceneGeometry,
    hz: u64,
) {
    for _ in 0..hz / 20 {
        step_at_hz(state, input, scene, hz);
    }
}

fn step_at_hz(state: &mut PredictionState, input: &InputCommand, scene: &SceneGeometry, hz: u64) {
    let dt = 1.0 / hz as f64;
    let width = f64::from(scene.player_half_extent);
    let crouched_height = f64::from(scene.crouched_half_height);
    let mut height = if state.crouched {
        crouched_height
    } else {
        width
    };
    let previous_platform = platform_at(scene, state.scene_tick, hz);
    state.scene_tick = state.scene_tick.wrapping_add(1);
    let platform = platform_at(scene, state.scene_tick, hz);
    let obstacles = &scene.colliders;
    if input.crouch != state.crouched {
        let new_height = if input.crouch { crouched_height } else { width };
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
    if input.jump_sequence > state.acknowledged_jump {
        state.acknowledged_jump = input.jump_sequence;
        if state.grounded && !state.crouched {
            state.vy = 2.1;
            state.grounded = false;
            state.on_slope = false;
        }
    }
    let speed = if state.crouched { 0.58 } else { 1.15 };
    let desired = f64::from(input.horizontal) * speed;
    let acceleration = if input.horizontal == 0 && state.grounded {
        28.0
    } else {
        20.0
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
    if let Some(y) = slope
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
        state.on_slope = true;
    }
    state.x = x;

    state.vy -= 3.0 * dt;
    let (mut y, blocked_y) = sweep(
        state.y,
        state.x,
        state.vy * dt,
        obstacles,
        width,
        height,
        true,
    );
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
    if blocked_y || state.grounded {
        state.vy = 0.0;
    }
}

#[cfg(test)]
fn step(state: &mut PredictionState, input: &InputCommand, scene: &SceneGeometry) {
    step_at_hz(state, input, scene, 20);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::multiplayer::network::{protocol::Scene, test_tilemap};

    fn test_scene() -> SceneGeometry {
        let floor = crate::multiplayer::network::protocol::StaticCollider2d {
            min_x: -1.0,
            min_y: -0.85,
            max_x: 1.0,
            max_y: -0.75,
        };
        SceneGeometry::from_scene(&Scene {
            id: 1,
            player_half_extent: 0.14,
            crouched_half_height: 0.075,
            exit: Some(floor),
            static_colliders: vec![floor],
            tilemap: Some(test_tilemap()),
            ..Default::default()
        })
        .unwrap()
    }

    #[test]
    fn respawn_discards_pending_input_and_visual_correction() {
        let scene = test_scene();
        let initial = PredictionState {
            grounded: true,
            y: -0.61,
            ..Default::default()
        };
        let mut predicted = Prediction::default();
        predicted.reconcile(initial, &scene);
        predicted.push(
            InputCommand {
                sequence: 10,
                horizontal: 1,
                ..Default::default()
            },
            &scene,
        );
        assert_eq!(predicted.pending.len(), 1);
        assert_ne!(predicted.correction, Vec2::ZERO);

        let spawned = PredictionState {
            x: 0.6,
            y: 0.25,
            respawn_epoch: 1,
            ..Default::default()
        };
        predicted.reconcile(spawned, &scene);
        assert!(predicted.pending.is_empty());
        assert_eq!(predicted.correction, Vec2::ZERO);
        assert_eq!(predicted.position(), Some(position(&spawned)));
    }

    #[test]
    fn matching_server_state_does_not_snap_a_smoothed_position() {
        let scene = test_scene();
        let state = PredictionState {
            y: -0.61,
            grounded: true,
            ..Default::default()
        };
        let mut predicted = Prediction {
            state: Some(state),
            correction: Vec2::new(-0.15, 0.0),
            ..Prediction::default()
        };

        let displayed = predicted.position();
        predicted.reconcile(state, &scene);
        assert_eq!(predicted.position(), displayed);
    }

    #[test]
    fn reconciliation_replays_only_unacknowledged_commands() {
        let scene = test_scene();
        let initial = PredictionState {
            y: -0.61,
            grounded: true,
            ..Default::default()
        };
        let mut predicted = Prediction::default();
        predicted.reconcile(initial, &scene);
        let first = InputCommand {
            sequence: 1,
            horizontal: 1,
            ..Default::default()
        };
        let second = InputCommand {
            sequence: 2,
            horizontal: -1,
            ..Default::default()
        };
        predicted.push(first, &scene);
        predicted.push(second, &scene);

        let mut confirmed = initial;
        step(&mut confirmed, &first, &scene);
        confirmed.acknowledged_input = 1;
        let mut expected = confirmed;
        step(&mut expected, &second, &scene);
        predicted.reconcile(confirmed, &scene);
        assert_eq!(predicted.pending.len(), 1);
        assert_eq!(predicted.state.unwrap(), expected);

        confirmed.x += 1.0;
        confirmed.acknowledged_input = 2;
        predicted.reconcile(confirmed, &scene);
        assert!(predicted.pending.is_empty());
        assert_eq!(predicted.position(), Some(position(&confirmed)));
    }

    #[test]
    fn replay_matches_shared_go_physics_cases() {
        let cases = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../proto/prediction-cases.txt"
        ));
        for line in cases.lines().filter(|line| !line.starts_with('#')) {
            let fields: Vec<_> = line.split_whitespace().collect();
            let number = |i: usize| fields[i].parse::<f64>().unwrap();
            let flag = |i: usize| fields[i] == "1";
            let bounds = |min_x, min_y, max_x, max_y| {
                Aabb2::new(Vec2::new(min_x, min_y), Vec2::new(max_x, max_y)).unwrap()
            };
            let mut scene = test_scene();
            if fields[1] == "ceiling" {
                scene.colliders.push(bounds(-0.2, -0.54, 0.2, -0.52));
            } else if fields[1] == "slope" {
                scene.slopes = vec![(Vec2::new(-0.5, -0.5), Vec2::new(0.5, -0.3))];
            } else if fields[1] == "platform" {
                scene.platform_motion = Some((bounds(-0.2, 0.06, 0.2, 0.1), 0.1));
            }
            let mut state = PredictionState {
                x: number(2),
                y: number(3),
                vx: number(4),
                vy: number(5),
                grounded: flag(6),
                on_slope: flag(7),
                on_platform: flag(8),
                crouched: flag(9),
                ..Default::default()
            };
            step_at_hz(
                &mut state,
                &InputCommand {
                    horizontal: fields[10].parse().unwrap(),
                    jump_sequence: u64::from(flag(11)),
                    crouch: flag(12),
                    ..Default::default()
                },
                &scene,
                20,
            );
            let actual = [state.x, state.y, state.vx, state.vy];
            for (index, value) in actual.into_iter().enumerate() {
                assert!(
                    (value - number(13 + index)).abs() < 1e-6,
                    "{}: got {:?}",
                    fields[0],
                    actual
                );
            }
            assert_eq!(state.crouched, flag(17), "{}", fields[0]);
        }
    }
}

#[cfg(test)]
#[path = "prediction_long.rs"]
mod prediction_long;
