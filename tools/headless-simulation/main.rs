#[path = "../../integration/support/platformer_replay.rs"]
mod replay;

use std::{
    hint::black_box,
    time::{Duration, Instant},
};

use game_engine::{
    CharacterController2d, CharacterInput2d, CharacterState2d, CharacterTerrain2d, Schedule, World,
};

struct Player {
    input: replay::Input,
    state: CharacterState2d,
    acknowledged_jump: u64,
    respawn_epoch: u64,
}

fn initial(scenario: u32) -> CharacterState2d {
    let (x, y) = replay::initial(scenario);
    CharacterState2d {
        x,
        y,
        ..Default::default()
    }
}

fn simulation(scenario: u32, hz: u64, seeds: impl IntoIterator<Item = u32>) -> (World, Schedule) {
    let mut world = World::new();
    for seed in seeds {
        let player = world.spawn();
        world
            .insert(
                player,
                Player {
                    input: replay::Input::new(seed),
                    state: initial(scenario),
                    acknowledged_jump: 0,
                    respawn_epoch: 0,
                },
            )
            .unwrap();
    }
    let geometry = replay::geometry(scenario);
    let mut colliders = vec![replay::bounds(replay::FLOOR)];
    colliders.extend(geometry.obstacle);
    let controller = CharacterController2d {
        half_width: f64::from(replay::PLAYER_HALF_EXTENT),
        standing_half_height: f64::from(replay::PLAYER_HALF_EXTENT),
        crouched_half_height: f64::from(replay::CROUCHED_HALF_HEIGHT),
        coyote_ticks: 0,
        jump_buffer_ticks: 0,
        ..Default::default()
    };
    let mut schedule = Schedule::new();
    let mut tick = 0;
    schedule.add_system(move |world, _| {
        tick += 1;
        let terrain = CharacterTerrain2d {
            colliders: &colliders,
            slopes: geometry.slope.as_slice(),
            platform_motion: geometry.platform,
            ladders: &[],
        };
        for (_, player) in world.query_mut::<Player>() {
            player.input.advance(tick, hz);
            let jump_pressed = player.input.jump_sequence > player.acknowledged_jump;
            if jump_pressed {
                player.acknowledged_jump = player.input.jump_sequence;
            }
            controller.step(
                &mut player.state,
                CharacterInput2d {
                    horizontal: player.input.horizontal,
                    jump_pressed,
                    crouch: player.input.crouch,
                    ..Default::default()
                },
                &terrain,
                hz,
            );
            if player.state.y < replay::RESPAWN_Y {
                player.respawn_epoch += 1;
                player.state = CharacterState2d {
                    scene_tick: player.state.scene_tick,
                    ..initial(scenario)
                };
            }
        }
    });
    (world, schedule)
}

fn verify_replay() {
    for case in replay::cases() {
        let (mut world, mut schedule) = simulation(case.scenario, case.hz, [case.seed]);
        let step = Duration::from_secs_f64(1.0 / case.hz as f64);
        for tick in 1..=replay::TICKS {
            schedule.run(&mut world, step);
            let (_, player) = world.query::<Player>().next().unwrap();
            let state = player.state;
            case.assert_checkpoint(
                tick,
                [state.x, state.y, state.vx, state.vy],
                [
                    state.grounded,
                    state.crouched,
                    state.on_slope,
                    state.on_platform,
                ],
                player.respawn_epoch,
            );
        }
    }
    println!("Replay matches 400 checkpoints across eight scenarios at 20 and 60 Hz");
}

fn benchmark() {
    const STEPS: usize = 10_000;
    const HZ: u64 = 60;
    const PLAYERS: u32 = 16;
    let (mut world, mut schedule) = simulation(2, HZ, (1..=PLAYERS).map(|id| id * 3_923_889));
    let step = Duration::from_secs_f64(1.0 / HZ as f64);
    for _ in 0..1000 {
        schedule.run(&mut world, step);
    }
    let mut samples = Vec::with_capacity(STEPS);
    for _ in 0..STEPS {
        let started = Instant::now();
        schedule.run(black_box(&mut world), step);
        samples.push(started.elapsed());
    }
    samples.sort_unstable();
    let quantile =
        |percent: usize| samples[(STEPS * percent).div_ceil(100) - 1].as_secs_f64() * 1000.0;
    println!(
        "{PLAYERS} players at {HZ} Hz, {STEPS} ticks: p95 {:.4} ms, p99 {:.4} ms",
        quantile(95),
        quantile(99)
    );
}

fn main() -> Result<(), &'static str> {
    match std::env::args().nth(1).as_deref() {
        None => verify_replay(),
        Some("--bench") => benchmark(),
        _ => return Err("Usage: headless [--bench]"),
    }
    Ok(())
}
