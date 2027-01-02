use std::collections::VecDeque;

use game_engine::{
    CharacterController2d, CharacterInput2d, CharacterState2d, CharacterTerrain2d, Vec2,
};

use crate::multiplayer::network::{
    SceneGeometry,
    protocol::{InputCommand, PlayerMotion, PredictionState},
};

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

    pub(crate) fn practice_target(&self) -> Option<(f32, u32)> {
        self.state
            .as_ref()
            .map(|state| (state.target_offset, state.target_health))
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
    step_character(state, input, scene, hz, !scene.ladders.is_empty());
    super::combat::step_predicted(state, input, scene, hz);
}

fn step_character(
    state: &mut PredictionState,
    input: &InputCommand,
    scene: &SceneGeometry,
    hz: u64,
    movement_assist: bool,
) {
    let controller = CharacterController2d {
        half_width: f64::from(scene.player_half_extent),
        standing_half_height: f64::from(scene.player_half_extent),
        crouched_half_height: f64::from(scene.crouched_half_height),
        coyote_ticks: if movement_assist { 2 } else { 0 },
        jump_buffer_ticks: if movement_assist { 2 } else { 0 },
        ..Default::default()
    };
    let terrain = CharacterTerrain2d {
        colliders: &scene.colliders,
        slopes: &scene.slopes,
        platform_motion: scene.platform_motion,
        ladders: &scene.ladders,
    };
    let jump_pressed = input.jump_sequence > state.acknowledged_jump;
    if jump_pressed {
        state.acknowledged_jump = input.jump_sequence;
    }
    let mut character = CharacterState2d {
        x: state.x,
        y: state.y,
        vx: state.vx,
        vy: state.vy,
        grounded: state.grounded,
        on_slope: state.on_slope,
        on_platform: state.on_platform,
        crouched: state.crouched,
        scene_tick: state.scene_tick,
        coyote_left: state.coyote_ticks,
        jump_buffer_left: state.jump_buffer_ticks,
        climbing: state.climbing,
    };
    controller.step(
        &mut character,
        CharacterInput2d {
            horizontal: input.horizontal,
            vertical: input.vertical,
            jump_pressed,
            crouch: input.crouch,
        },
        &terrain,
        hz,
    );

    state.x = character.x;
    state.y = character.y;
    state.vx = character.vx;
    state.vy = character.vy;
    state.grounded = character.grounded;
    state.on_slope = character.on_slope;
    state.on_platform = character.on_platform;
    state.crouched = character.crouched;
    state.scene_tick = character.scene_tick;
    state.coyote_ticks = character.coyote_left;
    state.jump_buffer_ticks = character.jump_buffer_left;
    state.climbing = character.climbing;
}

#[cfg(test)]
fn step(state: &mut PredictionState, input: &InputCommand, scene: &SceneGeometry) {
    step_at_hz(state, input, scene, 20);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::multiplayer::network::{protocol::Scene, test_tilemap};
    use game_engine::Aabb2;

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
            step_character(
                &mut state,
                &InputCommand {
                    horizontal: fields[10].parse().unwrap(),
                    jump_sequence: u64::from(flag(11)),
                    crouch: flag(12),
                    ..Default::default()
                },
                &scene,
                20,
                false,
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
