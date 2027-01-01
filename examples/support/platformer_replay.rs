use game_engine::{Aabb2, Vec2};

pub const TICKS: u64 = 3000;
const CHECKPOINT_INTERVAL: u64 = 60;
const CHECKPOINTS: usize = (TICKS / CHECKPOINT_INTERVAL) as usize;

pub struct Case {
    pub scenario: u32,
    pub hz: u64,
    pub seed: u32,
    records: Vec<Checkpoint>,
}

struct Checkpoint {
    tick: u64,
    motion: [f64; 4],
    flags: u32,
    respawn_epoch: u64,
}

pub const FLOOR: [f32; 4] = [-1.0, -0.85, 1.0, -0.75];
pub const PLAYER_HALF_EXTENT: f32 = 0.14;
pub const CROUCHED_HALF_HEIGHT: f32 = 0.075;
pub const RESPAWN_Y: f64 = -1.05;

pub fn bounds([min_x, min_y, max_x, max_y]: [f32; 4]) -> Aabb2 {
    Aabb2::new(Vec2::new(min_x, min_y), Vec2::new(max_x, max_y)).unwrap()
}

pub struct Geometry {
    pub obstacle: Option<Aabb2>,
    pub slope: Option<(Vec2, Vec2)>,
    pub platform: Option<(Aabb2, f32)>,
}

pub fn geometry(scenario: u32) -> Geometry {
    Geometry {
        obstacle: (scenario == 3).then(|| bounds([-0.2, -0.54, 0.2, -0.52])),
        slope: (scenario == 1).then(|| (Vec2::new(-0.5, -0.5), Vec2::new(0.5, -0.3))),
        platform: (scenario == 2).then(|| (bounds([-0.2, 0.06, 0.2, 0.1]), 0.1)),
    }
}

pub fn initial(scenario: u32) -> (f64, f64) {
    if scenario == 2 {
        (0.0, 0.4)
    } else {
        (-0.6, -0.2)
    }
}

pub struct Input {
    seed: u32,
    pub horizontal: i32,
    pub crouch: bool,
    pub jump_sequence: u64,
}

impl Input {
    pub fn new(seed: u32) -> Self {
        Self {
            seed,
            horizontal: 0,
            crouch: false,
            jump_sequence: 0,
        }
    }

    pub fn advance(&mut self, tick: u64, hz: u64) {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        if tick % (hz / 5) == 1 {
            self.horizontal = (self.seed % 3) as i32 - 1;
            self.crouch = self.seed >> 8 & 3 == 0;
        }
        if self.seed >> 16 & 31 == 0 {
            self.jump_sequence += 1;
        }
    }
}

pub fn cases() -> Vec<Case> {
    let rows: Vec<_> = include_str!("../proto/prediction-long.tsv")
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| line.split_whitespace().collect::<Vec<_>>())
        .collect();
    assert_eq!(rows.len(), 8 * CHECKPOINTS);
    rows.as_chunks::<CHECKPOINTS>()
        .0
        .iter()
        .map(|records| {
            let scenario = records[0][0].parse().unwrap();
            let hz = records[0][1].parse().unwrap();
            let seed = records[0][2].parse().unwrap();
            let records = records
                .iter()
                .map(|row| {
                    assert_eq!(row[0].parse::<u32>().unwrap(), scenario);
                    assert_eq!(row[1].parse::<u64>().unwrap(), hz);
                    assert_eq!(row[2].parse::<u32>().unwrap(), seed);
                    Checkpoint {
                        tick: row[3].parse().unwrap(),
                        motion: std::array::from_fn(|i| row[i + 4].parse().unwrap()),
                        flags: row[8].parse().unwrap(),
                        respawn_epoch: row[9].parse().unwrap(),
                    }
                })
                .collect();
            Case {
                scenario,
                hz,
                seed,
                records,
            }
        })
        .collect()
}

impl Case {
    pub fn assert_checkpoint(&self, tick: u64, motion: [f64; 4], flags: [bool; 4], epoch: u64) {
        if !tick.is_multiple_of(CHECKPOINT_INTERVAL) {
            return;
        }
        let checkpoint = &self.records[(tick / CHECKPOINT_INTERVAL - 1) as usize];
        assert_eq!(checkpoint.tick, tick);
        let location = || format!("scenario {} at {} Hz, tick {tick}", self.scenario, self.hz);
        for (index, (actual, expected)) in motion.into_iter().zip(checkpoint.motion).enumerate() {
            assert!(
                (actual - expected).abs() <= 1e-6,
                "{} field {index}: {actual} vs {expected}",
                location()
            );
        }
        let packed = flags
            .into_iter()
            .enumerate()
            .fold(0, |result, (index, flag)| result | u32::from(flag) << index);
        assert_eq!(packed, checkpoint.flags, "{}: flags", location());
        assert_eq!(
            epoch,
            checkpoint.respawn_epoch,
            "{}: respawn epoch",
            location()
        );
    }
}
