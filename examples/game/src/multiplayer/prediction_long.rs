use super::*;
use crate::multiplayer::network::{protocol::Scene, test_tilemap};
use game_engine::Aabb2;

fn initial(scenario: u32) -> PredictionState {
    let (x, y) = if scenario == 2 {
        (0.0, 0.4)
    } else {
        (-0.6, -0.2)
    };
    PredictionState {
        x,
        y,
        ..Default::default()
    }
}

#[test]
fn long_prediction_matches_go_checkpoints() {
    const TOLERANCE: f64 = 1e-6;
    let fixture = include_str!("../../../proto/prediction-long.tsv");
    let bounds = |min_x, min_y, max_x, max_y| {
        Aabb2::new(Vec2::new(min_x, min_y), Vec2::new(max_x, max_y)).unwrap()
    };
    let rows: Vec<_> = fixture
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| line.split_whitespace().collect::<Vec<_>>())
        .collect();
    assert_eq!(rows.len(), 400);
    for records in rows.as_chunks::<50>().0 {
        let scenario: u32 = records[0][0].parse().unwrap();
        let hz: u64 = records[0][1].parse().unwrap();
        let mut seed: u32 = records[0][2].parse().unwrap();
        let floor = crate::multiplayer::network::protocol::StaticCollider2d {
            min_x: -1.0,
            min_y: -0.85,
            max_x: 1.0,
            max_y: -0.75,
        };
        let mut scene = SceneGeometry::from_scene(&Scene {
            id: 1,
            player_half_extent: 0.14,
            crouched_half_height: 0.075,
            exit: Some(floor),
            static_colliders: vec![floor],
            tilemap: Some(test_tilemap()),
            ..Default::default()
        })
        .unwrap();
        match scenario {
            1 => scene.slopes = vec![(Vec2::new(-0.5, -0.5), Vec2::new(0.5, -0.3))],
            2 => scene.platform_motion = Some((bounds(-0.2, 0.06, 0.2, 0.1), 0.1)),
            3 => scene.colliders.push(bounds(-0.2, -0.54, 0.2, -0.52)),
            _ => {}
        }
        let mut state = initial(scenario);
        let mut input = InputCommand::default();
        for tick in 1..=3000 {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            if tick % (hz / 5) == 1 {
                input.horizontal = (seed % 3) as i32 - 1;
                input.crouch = seed >> 8 & 3 == 0;
            }
            if seed >> 16 & 31 == 0 {
                input.jump_sequence += 1;
            }
            step_character(&mut state, &input, &scene, hz, false);
            if state.y < -1.05 {
                state = PredictionState {
                    respawn_epoch: state.respawn_epoch + 1,
                    acknowledged_jump: state.acknowledged_jump,
                    scene_tick: state.scene_tick,
                    ..initial(scenario)
                };
            }
            if tick % 60 != 0 {
                continue;
            }
            let record = &records[(tick / 60 - 1) as usize];
            assert_eq!(record[3].parse::<u64>().unwrap(), tick);
            for (index, actual) in [state.x, state.y, state.vx, state.vy]
                .into_iter()
                .enumerate()
            {
                let expected = record[4 + index].parse::<f64>().unwrap();
                assert!(
                    (actual - expected).abs() <= TOLERANCE,
                    "scenario {scenario} at {hz}Hz, tick {tick}, input {input:?} field {index}: {actual} vs {expected}"
                );
            }
            let flags = u32::from(state.grounded)
                | u32::from(state.crouched) << 1
                | u32::from(state.on_slope) << 2
                | u32::from(state.on_platform) << 3;
            assert_eq!(
                flags,
                record[8].parse::<u32>().unwrap(),
                "scenario {scenario} at {hz}Hz tick {tick}"
            );
            assert_eq!(state.respawn_epoch, record[9].parse::<u64>().unwrap());
        }
    }
}
