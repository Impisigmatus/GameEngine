use game_engine::{
    DebugLine2d, GridSight2d, Noise2d, PerceptionMemory, PerceptionState, PerceptionThresholds,
    Vec2, VisionCone2d, VisionObservation, grid_sight_2d,
};

use crate::{
    chunks::{ChunkView, MapLayout},
    level::TILE,
    network::protocol::{Awareness, Npc, PerceivedPoint},
};

const RANGE: f32 = 1.5;
const HALF_ANGLE: f32 = std::f32::consts::FRAC_PI_3;
const HEARING: f32 = 0.9;
const HEARD_TICKS: u64 = 12;
const RAY_CELLS: usize = 32;
const THRESHOLDS: PerceptionThresholds = PerceptionThresholds {
    confirm_observations: 2,
    lose_observations: 3,
    remember_ticks: 50,
};

pub(crate) const SIGHT_BUDGET: usize = 32;

#[derive(Default)]
pub(crate) struct Footsteps(f32);

impl Footsteps {
    pub(crate) fn update(&mut self, before: Vec2, after: Vec2) -> Option<Noise2d> {
        self.0 += before.distance(after);
        if self.0 < 0.16 {
            return None;
        }
        self.0 %= 0.16;
        Some(Noise2d {
            position: after,
            radius: HEARING,
        })
    }
}

pub(crate) struct Sense {
    motion: Vec2,
    listening: Option<(u64, Vec2)>,
    pub(crate) memory: PerceptionMemory,
    heard: Option<(u64, Vec2)>,
}

impl Default for Sense {
    fn default() -> Self {
        Self {
            motion: Vec2::X,
            listening: None,
            memory: PerceptionMemory::default(),
            heard: None,
        }
    }
}

impl Sense {
    fn direction(&self) -> Vec2 {
        self.listening
            .map_or(self.motion, |(_, direction)| direction)
    }

    pub(crate) fn moved(&mut self, delta: Vec2) {
        if let Some(direction) = delta.try_normalize() {
            self.motion = direction;
        }
    }

    pub(crate) fn update(
        &mut self,
        tick: u64,
        origin: Vec2,
        target: Vec2,
        noise: Option<Noise2d>,
        chunks: &ChunkView,
        budget: &mut usize,
    ) {
        let active = chunks.is_active(origin);
        if self.heard.is_some_and(|(at, _)| tick - at >= HEARD_TICKS) || !active {
            self.heard = None;
        }
        if self
            .listening
            .is_some_and(|(at, _)| tick - at >= HEARD_TICKS)
            || !active
        {
            self.listening = None;
        }
        if active && let Some(sound) = noise.filter(|sound| sound.audible_at(origin)) {
            self.heard = Some((tick, sound.position));
            if self.memory.state() != PerceptionState::Detected
                && let Some(direction) = (sound.position - origin).try_normalize()
            {
                self.listening = Some((tick, direction));
            }
        }
        let cone = VisionCone2d::new(RANGE, 2.0 * HALF_ANGLE).unwrap();
        let observation = if !active || !cone.contains(origin, self.direction(), target) {
            VisionObservation::Occluded
        } else if *budget == 0 {
            VisionObservation::Skipped
        } else {
            *budget -= 1;
            match trace(chunks, origin, target) {
                GridSight2d::Clear => VisionObservation::Seen(target),
                GridSight2d::Blocked(_) => VisionObservation::Occluded,
                GridSight2d::Unknown => VisionObservation::Skipped,
            }
        };
        self.memory.update(tick, observation, THRESHOLDS);
    }

    pub(crate) fn snapshot(&self, id: u64, position: Vec2, waiting: bool, resting: bool) -> Npc {
        let point = |p: Vec2| PerceivedPoint { x: p.x, y: p.y };
        let awareness = match self.memory.state() {
            PerceptionState::Idle => Awareness::Idle,
            PerceptionState::Suspicious => Awareness::Suspicious,
            PerceptionState::Detected => Awareness::Detected,
            PerceptionState::Lost => Awareness::Lost,
        };
        Npc {
            id,
            x: position.x,
            y: position.y,
            waiting,
            resting,
            facing_x: self.direction().x,
            facing_y: self.direction().y,
            awareness: awareness.into(),
            last_known: self.memory.last_known().map(point),
            heard_at: self.heard.map(|(_, p)| point(p)),
        }
    }
}

fn trace(chunks: &ChunkView, origin: Vec2, target: Vec2) -> GridSight2d {
    let grid = |p: Vec2| (p - chunks.layout.origin()) * Vec2::new(1.0, -1.0) / TILE;
    grid_sight_2d(grid(origin), grid(target), RAY_CELLS, |x, y| {
        let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y)) else {
            return true;
        };
        chunks.tile_at(x, y) != Some(1)
    })
}

pub(crate) fn valid(npc: &Npc, layout: MapLayout) -> bool {
    let facing = Vec2::new(npc.facing_x, npc.facing_y);
    layout.cell_at(Vec2::new(npc.x, npc.y)).is_some()
        && (0.99..=1.01).contains(&facing.length_squared())
        && Awareness::try_from(npc.awareness).is_ok_and(|state| {
            matches!(state, Awareness::Detected | Awareness::Lost) || npc.last_known.is_none()
        })
        && [&npc.last_known, &npc.heard_at]
            .into_iter()
            .flatten()
            .all(|point| layout.cell_at(Vec2::new(point.x, point.y)).is_some())
}

pub(crate) fn debug_lines(
    chunks: &ChunkView,
    npc: &Npc,
    origin: Vec2,
    lines: &mut Vec<DebugLine2d>,
) {
    let facing = Vec2::new(npc.facing_x, npc.facing_y);
    let color = match npc.awareness() {
        Awareness::Detected => [1.0, 0.27, 0.24],
        Awareness::Lost => [0.8, 0.45, 1.0],
        Awareness::Suspicious => [1.0, 0.7, 0.25],
        Awareness::Idle => [0.3, 0.8, 0.5],
    };
    let mut previous: Option<Vec2> = None;
    for index in 0..=12 {
        let angle = (index as f32 / 6.0 - 1.0) * HALF_ANGLE;
        let target = origin + Vec2::from_angle(angle).rotate(facing) * RANGE;
        let fraction = match trace(chunks, origin, target) {
            GridSight2d::Clear => 1.0,
            GridSight2d::Blocked(at) => at,
            GridSight2d::Unknown => 0.0,
        };
        let end = origin.lerp(target, fraction);
        if matches!(index, 0 | 6 | 12) {
            lines.push(DebugLine2d {
                start: origin,
                end,
                color,
            });
        }
        if let Some(start) = previous {
            // Trace each neighboring edge as well so the outline visibly stops at walls.
            if trace(chunks, start.lerp(origin, 0.0001), end.lerp(origin, 0.0001))
                == GridSight2d::Clear
            {
                lines.push(DebugLine2d { start, end, color });
            }
        }
        previous = Some(end);
    }
    for (point, color) in [
        (&npc.last_known, [1.0, 0.32, 0.4]),
        (&npc.heard_at, [0.95, 0.85, 0.25]),
    ] {
        if let Some(point) = point {
            let p = Vec2::new(point.x, point.y);
            if chunks.is_active(p) {
                for axis in [Vec2::X, Vec2::Y] {
                    lines.push(DebugLine2d {
                        start: p - axis * 0.065,
                        end: p + axis * 0.065,
                        color,
                    });
                }
            }
        }
    }
}
