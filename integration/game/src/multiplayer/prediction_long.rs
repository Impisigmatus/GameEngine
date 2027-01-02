#[path = "../../../support/platformer_replay.rs"]
mod replay;

use super::*;
use crate::multiplayer::network::{
    protocol::{Scene, StaticCollider2d},
    test_tilemap,
};

fn initial(scenario: u32) -> PredictionState {
    let (x, y) = replay::initial(scenario);
    PredictionState {
        x,
        y,
        ..Default::default()
    }
}

#[test]
fn long_prediction_matches_go_checkpoints() {
    for case in replay::cases() {
        let [min_x, min_y, max_x, max_y] = replay::FLOOR;
        let floor = StaticCollider2d {
            min_x,
            min_y,
            max_x,
            max_y,
        };
        let mut scene = SceneGeometry::from_scene(&Scene {
            id: 1,
            player_half_extent: replay::PLAYER_HALF_EXTENT,
            crouched_half_height: replay::CROUCHED_HALF_HEIGHT,
            exit: Some(floor),
            static_colliders: vec![floor],
            tilemap: Some(test_tilemap()),
            ..Default::default()
        })
        .unwrap();
        let geometry = replay::geometry(case.scenario);
        scene.slopes.extend(geometry.slope);
        scene.colliders.extend(geometry.obstacle);
        scene.platform_motion = geometry.platform;
        let mut state = initial(case.scenario);
        let mut input = replay::Input::new(case.seed);
        for tick in 1..=replay::TICKS {
            input.advance(tick, case.hz);
            let command = InputCommand {
                horizontal: input.horizontal,
                crouch: input.crouch,
                jump_sequence: input.jump_sequence,
                ..Default::default()
            };
            step_character(&mut state, &command, &scene, case.hz, false);
            if state.y < replay::RESPAWN_Y {
                state = PredictionState {
                    respawn_epoch: state.respawn_epoch + 1,
                    acknowledged_jump: state.acknowledged_jump,
                    scene_tick: state.scene_tick,
                    ..initial(case.scenario)
                };
            }
            case.assert_checkpoint(
                tick,
                [state.x, state.y, state.vx, state.vy],
                [
                    state.grounded,
                    state.crouched,
                    state.on_slope,
                    state.on_platform,
                ],
                state.respawn_epoch,
            );
        }
    }
}
