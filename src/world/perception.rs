use glam::Vec2;

/// A 2D vision sector. Angles describe the full opening, in radians.
#[derive(Clone, Copy, Debug)]
pub struct VisionCone2d {
    range: f32,
    half_angle_cos: f32,
}

impl VisionCone2d {
    pub fn new(range: f32, angle_radians: f32) -> Option<Self> {
        (range.is_finite()
            && range > 0.0
            && angle_radians.is_finite()
            && angle_radians > 0.0
            && angle_radians <= std::f32::consts::TAU)
            .then(|| Self {
                range,
                half_angle_cos: (angle_radians * 0.5).cos(),
            })
    }

    pub fn contains(self, origin: Vec2, facing: Vec2, target: Vec2) -> bool {
        let delta = target - origin;
        let distance = delta.length();
        let direction = facing.try_normalize();
        direction.is_some_and(|direction| {
            distance <= self.range
                && (distance == 0.0
                    || direction.dot(delta / distance).clamp(-1.0, 1.0)
                        >= self.half_angle_cos - 1e-6)
        })
    }
}

/// A transient sound at a world position. The game decides when to emit it.
#[derive(Clone, Copy, Debug)]
pub struct Noise2d {
    pub position: Vec2,
    pub radius: f32,
}

impl Noise2d {
    pub fn audible_at(self, listener: Vec2) -> bool {
        self.radius.is_finite()
            && self.radius > 0.0
            && self.position.distance(listener) <= self.radius
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GridSight2d {
    Clear,
    /// Fraction along the segment where it entered a blocking cell.
    Blocked(f32),
    /// Invalid coordinates or exhausted traversal budget.
    Unknown,
}

/// Traverse a segment through unit cells, testing both sides of exact corners.
/// `blocked` should return true for walls and outside the loaded grid.
/// The budget counts calls to `blocked`, including the starting cell.
pub fn grid_sight_2d(
    start: Vec2,
    end: Vec2,
    mut budget: usize,
    mut blocked: impl FnMut(i32, i32) -> bool,
) -> GridSight2d {
    const LIMIT: f32 = 1_000_000.0;
    if !start.is_finite()
        || !end.is_finite()
        || start.abs().max_element() > LIMIT
        || end.abs().max_element() > LIMIT
    {
        return GridSight2d::Unknown;
    }
    let test = |x, y, fraction, budget: &mut usize, blocked: &mut dyn FnMut(i32, i32) -> bool| {
        if *budget == 0 {
            return Some(GridSight2d::Unknown);
        }
        *budget -= 1;
        blocked(x, y).then_some(GridSight2d::Blocked(fraction))
    };
    let (mut x, mut y) = (start.x.floor() as i32, start.y.floor() as i32);
    let (end_x, end_y) = (end.x.floor() as i32, end.y.floor() as i32);
    if let Some(result) = test(x, y, 0.0, &mut budget, &mut blocked) {
        return result;
    }
    let delta = end - start;
    let axis = |value: f32, cell: i32, delta: f32| {
        if delta > 0.0 {
            (1, (cell as f32 + 1.0 - value) / delta, 1.0 / delta)
        } else if delta < 0.0 {
            (-1, (value - cell as f32) / -delta, 1.0 / -delta)
        } else {
            (0, f32::INFINITY, f32::INFINITY)
        }
    };
    let (sx, mut tx, dx) = axis(start.x, x, delta.x);
    let (sy, mut ty, dy) = axis(start.y, y, delta.y);
    while x != end_x || y != end_y {
        let corner = x != end_x && y != end_y && (tx - ty).abs() <= 1e-6;
        let fraction = if corner {
            let at = tx.min(ty);
            if let Some(result) = test(x + sx, y, at, &mut budget, &mut blocked)
                .or_else(|| test(x, y + sy, at, &mut budget, &mut blocked))
            {
                return result;
            }
            x += sx;
            y += sy;
            tx += dx;
            ty += dy;
            at
        } else if y == end_y || (x != end_x && tx < ty) {
            x += sx;
            let at = tx;
            tx += dx;
            at
        } else {
            y += sy;
            let at = ty;
            ty += dy;
            at
        };
        if let Some(result) = test(x, y, fraction.clamp(0.0, 1.0), &mut budget, &mut blocked) {
            return result;
        }
    }
    GridSight2d::Clear
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PerceptionState {
    Idle,
    Suspicious,
    Detected,
    Lost,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VisionObservation {
    Seen(Vec2),
    Occluded,
    Skipped,
}

/// Counts actual observations. Skipped checks do not advance detection or loss.
#[derive(Clone, Copy, Debug)]
pub struct PerceptionThresholds {
    pub confirm_observations: u32,
    pub lose_observations: u32,
    pub remember_ticks: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct PerceptionMemory {
    state: PerceptionState,
    last_known: Option<Vec2>,
    lost_at: u64,
    hits: u32,
    misses: u32,
    last_tick: Option<u64>,
}

impl Default for PerceptionMemory {
    fn default() -> Self {
        Self {
            state: PerceptionState::Idle,
            last_known: None,
            lost_at: 0,
            hits: 0,
            misses: 0,
            last_tick: None,
        }
    }
}

impl PerceptionMemory {
    pub fn state(self) -> PerceptionState {
        self.state
    }

    /// The latest confirmed sample, available while detected or remembering.
    pub fn last_known(self) -> Option<Vec2> {
        self.last_known
    }

    /// Apply at most one observation per monotonic simulation tick.
    pub fn update(
        &mut self,
        tick: u64,
        observation: VisionObservation,
        thresholds: PerceptionThresholds,
    ) {
        if self.last_tick.is_some_and(|last| tick <= last) {
            return;
        }
        self.last_tick = Some(tick);
        if self.state == PerceptionState::Lost && tick - self.lost_at >= thresholds.remember_ticks {
            self.state = if self.hits == 0 {
                PerceptionState::Idle
            } else {
                PerceptionState::Suspicious
            };
            self.last_known = None;
        }
        match observation {
            VisionObservation::Seen(position) if position.is_finite() => {
                self.hits = self.hits.saturating_add(1);
                self.misses = 0;
                if self.state == PerceptionState::Detected
                    || self.hits >= thresholds.confirm_observations.max(1)
                {
                    self.state = PerceptionState::Detected;
                    self.last_known = Some(position);
                } else if self.state != PerceptionState::Lost {
                    self.state = PerceptionState::Suspicious;
                }
            }
            VisionObservation::Occluded => {
                self.hits = 0;
                if self.state == PerceptionState::Detected {
                    self.misses = self.misses.saturating_add(1);
                    if self.misses >= thresholds.lose_observations.max(1) {
                        self.state = PerceptionState::Lost;
                        self.lost_at = tick;
                    }
                } else if self.state == PerceptionState::Suspicious {
                    self.state = PerceptionState::Idle;
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[test]
    fn shared_sight_geometry() {
        #[derive(Deserialize)]
        struct Case {
            start: [f32; 2],
            end: [f32; 2],
            walls: Vec<[i32; 2]>,
            budget: usize,
            result: String,
        }
        let cases: Vec<Case> = serde_json::from_slice(include_bytes!(
            "../../integration/proto/perception-rays.json"
        ))
        .unwrap();
        for case in cases {
            let result = grid_sight_2d(case.start.into(), case.end.into(), case.budget, |x, y| {
                case.walls.contains(&[x, y])
            });
            let name = match result {
                GridSight2d::Clear => "clear",
                GridSight2d::Blocked(_) => "blocked",
                GridSight2d::Unknown => "unknown",
            };
            assert_eq!(name, case.result, "{:?} -> {:?}", case.start, case.end);
        }
    }

    #[test]
    fn shared_vision_sector_boundaries() {
        #[derive(Deserialize)]
        struct Case {
            target: [f32; 2],
            visible: bool,
        }
        let cases: Vec<Case> = serde_json::from_slice(include_bytes!(
            "../../integration/proto/perception-cones.json"
        ))
        .unwrap();
        let cone = VisionCone2d::new(1.5, 2.0 * std::f32::consts::FRAC_PI_3).unwrap();
        for case in cases {
            assert_eq!(
                cone.contains(Vec2::ZERO, Vec2::X, case.target.into()),
                case.visible,
                "target {:?}",
                case.target
            );
        }
    }

    #[test]
    fn field_of_view_and_sound_are_independent() {
        let cone = VisionCone2d::new(4.0, std::f32::consts::FRAC_PI_2).unwrap();
        assert!(cone.contains(Vec2::ZERO, Vec2::X, Vec2::X * 4.0));
        assert!(!cone.contains(Vec2::ZERO, Vec2::X, Vec2::X * 4.01));
        let full = VisionCone2d::new(5.0, std::f32::consts::TAU).unwrap();
        assert!(full.contains(Vec2::ZERO, Vec2::new(1.0, 4.0), Vec2::new(-1.0, -4.0)));
        assert!(!cone.contains(Vec2::ZERO, Vec2::X, Vec2::NEG_X));
        assert!(
            Noise2d {
                position: Vec2::NEG_X,
                radius: 1.0
            }
            .audible_at(Vec2::ZERO)
        );
    }

    #[test]
    fn memory_matches_shared_go_observations() {
        #[derive(Deserialize)]
        struct Sample {
            tick: u64,
            observation: String,
            point: Option<[f32; 2]>,
            state: String,
            known: Option<[f32; 2]>,
        }
        let samples: Vec<Sample> = serde_json::from_slice(include_bytes!(
            "../../integration/proto/perception-memory.json"
        ))
        .unwrap();
        let thresholds = PerceptionThresholds {
            confirm_observations: 2,
            lose_observations: 3,
            remember_ticks: 50,
        };
        let mut memory = PerceptionMemory::default();
        for sample in samples {
            let observation = match sample.observation.as_str() {
                "seen" => VisionObservation::Seen(sample.point.unwrap().into()),
                "occluded" => VisionObservation::Occluded,
                "skipped" => VisionObservation::Skipped,
                unknown => panic!("unknown observation {unknown}"),
            };
            memory.update(sample.tick, observation, thresholds);
            assert_eq!(format!("{:?}", memory.state()).to_lowercase(), sample.state);
            assert_eq!(memory.last_known(), sample.known.map(Vec2::from));
        }
    }

    #[test]
    fn memory_preserves_seen_sample_when_occluded_and_skipped() {
        let rules = PerceptionThresholds {
            confirm_observations: 2,
            lose_observations: 2,
            remember_ticks: 3,
        };
        let mut memory = PerceptionMemory::default();
        for (tick, observation, state) in [
            (
                1,
                VisionObservation::Seen(Vec2::X),
                PerceptionState::Suspicious,
            ),
            (2, VisionObservation::Skipped, PerceptionState::Suspicious),
            (
                3,
                VisionObservation::Seen(Vec2::Y),
                PerceptionState::Detected,
            ),
            (4, VisionObservation::Occluded, PerceptionState::Detected),
            (5, VisionObservation::Skipped, PerceptionState::Detected),
            (6, VisionObservation::Occluded, PerceptionState::Lost),
            (7, VisionObservation::Seen(Vec2::X), PerceptionState::Lost),
            (
                8,
                VisionObservation::Seen(Vec2::X),
                PerceptionState::Detected,
            ),
            (9, VisionObservation::Occluded, PerceptionState::Detected),
            (10, VisionObservation::Occluded, PerceptionState::Lost),
            (13, VisionObservation::Skipped, PerceptionState::Idle),
        ] {
            memory.update(tick, observation, rules);
            assert_eq!(memory.state(), state);
            if (3..=7).contains(&tick) {
                assert_eq!(memory.last_known(), Some(Vec2::Y));
            }
        }
        assert_eq!(memory.last_known(), None);
    }
}
