//! The pelvis follows the route. Each foot is planted in world space until
//! its swing begins, independent of which body sprite represents the heading.

use std::f32::consts::TAU;

use game_engine::{AssetId, Entity, Quat, Sprite, SpriteFrame, Transform, Vec2, Vec3, World};

const DIRECTIONS: u32 = 32;
const POSTURES: u32 = 18;
const TILE: u32 = 288;
const BODY_REGISTRATION: &[u8; (DIRECTIONS * POSTURES * 12) as usize] =
    include_bytes!("../resources/cat-rig-body.bin");
const BODY_SIZE: f32 = 2.60;
const SIN_CAMERA: f32 = 0.573_576_45;
const COS_CAMERA: f32 = 0.819_152_06;

// The Blender camera shows 9.2 model units across the 2.60-unit
// sprite. The mesh origin lies at 65.625% of the canvas height.
const MODEL_SCALE: f32 = BODY_SIZE / 9.2;
const GROUND_TO_CENTER: f32 = BODY_SIZE * 5.0 / 32.0;
const PELVIS: [Vec2; 4] = [
    Vec2::new(1.27, -0.46),
    Vec2::new(1.27, 0.46),
    Vec2::new(-1.41, -0.36),
    Vec2::new(-1.41, 0.36),
];
const PAWS: [Vec2; 4] = [
    Vec2::new(1.45, -0.36),
    Vec2::new(1.45, 0.36),
    Vec2::new(-1.38, -0.36),
    Vec2::new(-1.38, 0.36),
];

#[derive(Clone, Copy)]
enum Animal {
    Cat,
    Dog,
}

const DOG_SCALE: f32 = 3.10 / 9.2;
const DOG_BODY_SIZE: f32 = 9.2 * DOG_SCALE;
const DOG_POSTURES: u32 = 5;
const DOG_POSES: [(f32, f32, f32); DOG_POSTURES as usize] = [
    (0.0, 0.0, 1.0),
    (0.03, -0.04, 1.0),
    (-0.04, 0.03, 1.025),
    (-0.10, 0.06, 0.98),
    (-0.30, 0.10, 0.96),
];

impl Animal {
    fn stride(self, gait: f32) -> f32 {
        match self {
            Self::Cat => stride(gait),
            Self::Dog => 0.51 + 0.39 * gait.max(0.0),
        }
    }

    fn rest(self, pose: Pose, i: usize) -> Foot {
        if matches!(self, Self::Cat) {
            return Foot::rest(pose, i);
        }
        let side = if i.is_multiple_of(2) { -1.0 } else { 1.0 };
        let x = if i < 2 { 1.49 } else { -1.79 };
        let ground = project_ground(
            Vec2::from_angle(azimuth(pose.heading)).rotate(Vec2::new(x, side * 0.36) * DOG_SCALE),
        );
        Foot {
            ground,
            lift: 0.0,
            heading: pose.heading,
        }
    }

    fn socket(self, i: usize, pose: Pose, phase: f32, bob: f32) -> Vec3 {
        if matches!(self, Self::Cat) {
            return socket(i, pose, phase, bob);
        }
        let side = if i.is_multiple_of(2) { -1.0 } else { 1.0 };
        let (x, y, z) = if i < 2 {
            (1.43, 0.42, 2.38)
        } else {
            (-1.52, 0.38, 2.34)
        };
        let (height, pitch, stretch) = DOG_POSES[dog_posture(pose, phase) as usize];
        let (sin, cos) = pitch.sin_cos();
        let x = x * stretch;
        let floor = Vec2::new(x * cos + z * sin, side * y);
        Vec2::from_angle(azimuth(pose.heading))
            .rotate(floor * DOG_SCALE)
            .extend((z * cos - x * sin + height) * DOG_SCALE + bob)
    }

    fn lengths(self, i: usize) -> [f32; 2] {
        match (self, i < 2) {
            (Self::Cat, true) => FORE,
            (Self::Cat, false) => HIND,
            (Self::Dog, true) => [0.36, 0.56],
            (Self::Dog, false) => [0.62, 0.28],
        }
    }

    fn pad_height(self) -> f32 {
        match self {
            Self::Cat => PAD_HEIGHT,
            Self::Dog => 0.15 * DOG_SCALE,
        }
    }

    fn reach_limit(self, pose: Pose) -> f32 {
        match self {
            Self::Cat => 0.36 + 0.10 * pose.crouch(),
            Self::Dog => 0.30,
        }
    }
}

fn dog_posture(pose: Pose, phase: f32) -> u32 {
    if pose.standing < 0.55 {
        4
    } else if pose.standing < 0.90 {
        3
    } else if pose.gait > 0.2 && (phase * TAU).cos() > 0.0 {
        2
    } else if pose.gait < -0.15 {
        1
    } else {
        0
    }
}

#[derive(Clone, Copy, Default)]
pub struct Pose {
    pub heading: f32,
    pub standing: f32,
    pub gait: f32,
}

impl Pose {
    fn interpolate(self, to: Self, alpha: f32) -> Self {
        Self {
            heading: self.heading + crate::cat::angle_delta(self.heading, to.heading) * alpha,
            standing: self.standing + (to.standing - self.standing) * alpha,
            gait: self.gait + (to.gait - self.gait) * alpha,
        }
    }

    fn crouch(self) -> f32 {
        (-self.gait).max(0.0) * self.standing
    }

    fn sit(self) -> f32 {
        1.0 - self.standing
    }
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn azimuth(heading: f32) -> f32 {
    let dir = Vec2::from_angle(heading);
    (dir.y / SIN_CAMERA).atan2(dir.x)
}

fn project_ground(point: Vec2) -> Vec2 {
    point * Vec2::new(1.0, SIN_CAMERA)
}

fn unproject(point: Vec2) -> Vec2 {
    point / Vec2::new(1.0, SIN_CAMERA)
}

fn resting_foot(pose: Pose, foot: usize) -> Vec2 {
    project_ground(Vec2::from_angle(azimuth(pose.heading)).rotate(PAWS[foot] * MODEL_SCALE))
}

fn stride(gait: f32) -> f32 {
    if gait < 0.0 {
        0.58 + 0.07 * gait
    } else {
        0.58 + (0.98 - 0.58) * gait
    }
}

fn contact_duration(gait: f32) -> f32 {
    0.56 - 0.20 * gait
}

// Walking places each hind foot a quarter cycle before the forefoot
// on the same side. At speed the diagonal pairs trot together.
fn offset(i: usize, gait: f32) -> f32 {
    let walk = [0.0, 0.5, 0.25, 0.75];
    let trot = [0.0, 0.5, 0.50, 1.00];
    walk[i] + (trot[i] - walk[i]) * gait.max(0.0)
}

#[derive(Clone, Copy, Debug)]
struct Foot {
    ground: Vec2,
    lift: f32,
    heading: f32,
}

impl Foot {
    fn rest(pose: Pose, i: usize) -> Self {
        Self {
            ground: resting_foot(pose, i),
            lift: 0.0,
            heading: pose.heading,
        }
    }

    fn swing(self, to: Self, t: f32, height: f32) -> Self {
        let mix = smooth(t);
        Self {
            ground: self.ground.lerp(to.ground, mix),
            lift: self.lift * (1.0 - mix) + 4.0 * height * mix * (1.0 - mix),
            heading: self.heading + crate::cat::angle_delta(self.heading, to.heading) * mix,
        }
    }
}

#[derive(Clone, Copy)]
struct Swing {
    from: Foot,
    to: Foot,
    begin: f32,
    height: f32,
}

#[derive(Clone, Copy)]
struct Cycle {
    phase: f32,
    step: f32,
    pad: Foot,
    swing: Option<Swing>,
}

impl Cycle {
    fn begin_tick(&mut self, was_active: bool, last_shift: Vec2, desired: f32, contact: f32) {
        if !was_active {
            // At rest no foot has a forward lead yet.
            self.phase = desired.clamp(contact * 0.5, (1.0 + contact) * 0.5);
            self.swing = None;
            return;
        }
        self.phase += self.step;
        if self.phase >= 1.0 {
            self.phase = self.phase.fract();
            self.swing = None;
        } else if let Some(swing) = &mut self.swing {
            // Both endpoints are world anchors expressed relative to the
            // root at the beginning of the current physics tick.
            swing.from.ground -= last_shift;
            swing.to.ground -= last_shift;
        }
    }

    fn fit_swing(&mut self, socket: Vec2, travel: Vec2, limit: f32, step: f32) {
        let Some(swing) = self.swing else { return };
        let from = unproject(swing.from.ground);
        let path = unproject(swing.to.ground) - from;
        let arm = socket - from;
        if (arm - path).dot(travel) > 0.0 {
            // A pivot can end halfway through a swing. Finish planting
            // promptly when translation overtakes its fixed destination.
            self.step = self.step.max((1.0 - self.phase).min(2.5 * step));
            return;
        }
        let length = path.length();
        if length < 0.0001 || travel == Vec2::ZERO {
            return;
        }

        // Intersect the fixed path with the disk the shoulder can reach.
        // Adjust the speed of the swing while keeping its endpoints.
        let axis = path / length;
        let along = arm.dot(axis);
        let lateral = arm - axis * along;
        let t = (self.phase + self.step - swing.begin) / (1.0 - swing.begin);
        let lift = 4.0 * swing.height * smooth(t) * (1.0 - smooth(t));
        let reach = limit + lift;
        let radius = (reach * reach - lateral.length_squared()).max(0.0).sqrt();
        let planned = smooth(t) * length;
        let reachable = planned
            .clamp(along - radius, along + radius)
            .clamp(0.0, length);
        if (reachable - planned).abs() > 0.0001 {
            // Invert smoothstep to recover the corresponding phase.
            let fraction = reachable / length;
            let t = 0.5 - ((1.0 - 2.0 * fraction).asin() / 3.0).sin();
            let end = swing.begin + (1.0 - swing.begin) * t;
            self.step = (end - self.phase).clamp(0.3 * step, 2.0 * step);
        }
    }

    fn sample(self, alpha: f32) -> Foot {
        let Some(swing) = self.swing else {
            return self.pad;
        };
        let t = (self.phase + self.step * alpha - swing.begin) / (1.0 - swing.begin);
        swing.from.swing(swing.to, t, swing.height)
    }
}

#[derive(Clone, Copy)]
pub struct RoutePreview<'a> {
    pub position: Vec2,
    pub points: &'a std::collections::VecDeque<Vec2>,
    pub coast_to: Option<Vec2>,
}

impl<'a> RoutePreview<'a> {
    fn upcoming(self) -> impl Iterator<Item = Vec2> + 'a {
        let count = if self.coast_to.is_some() {
            0
        } else {
            self.points.len()
        };
        self.coast_to
            .into_iter()
            .chain(self.points.iter().copied().take(count))
    }
}

pub struct Motion {
    animal: Animal,
    before: Pose,
    after: Pose,
    previous_sector: u32,
    sector: u32,
    cycles: [Cycle; 4],
    phase: f32,
    step: f32,
    previous_step: f32,
    shift: Vec2,
    active: bool,
    curvature: f32,
    destination: Option<Vec2>,
    retarget_time: f32,
    turn_budget: f32,
    gait_handoff: f32,
    settle: f32,
    previous_settle: f32,
    settle_from: [Foot; 4],
}

impl Default for Motion {
    fn default() -> Self {
        Self::new(Animal::Cat, Pose::default())
    }
}

impl Motion {
    pub fn dog(heading: f32) -> Self {
        Self::new(
            Animal::Dog,
            Pose {
                heading,
                standing: 1.0,
                gait: 0.0,
            },
        )
    }

    fn new(animal: Animal, pose: Pose) -> Self {
        let pads = std::array::from_fn(|foot| animal.rest(pose, foot));
        Self {
            animal,
            before: pose,
            after: pose,
            previous_sector: stable_sector(pose.heading, 0),
            sector: stable_sector(pose.heading, 0),
            cycles: pads.map(|pad| Cycle {
                phase: 0.0,
                step: 0.0,
                pad,
                swing: None,
            }),
            phase: 0.0,
            step: 0.0,
            previous_step: 0.0,
            shift: Vec2::ZERO,
            active: false,
            curvature: 0.0,
            destination: None,
            retarget_time: 0.0,
            turn_budget: 0.0,
            gait_handoff: 0.0,
            settle: 1.0,
            previous_settle: 1.0,
            settle_from: pads,
        }
    }
}

impl Motion {
    #[cfg(test)]
    pub fn advance(&mut self, next: Pose, displacement: Vec2, seconds: f32) {
        self.advance_on_route(
            next,
            displacement,
            seconds,
            RoutePreview {
                position: Vec2::ZERO,
                points: &Default::default(),
                coast_to: None,
            },
        );
    }

    pub fn advance_on_route(
        &mut self,
        next: Pose,
        displacement: Vec2,
        seconds: f32,
        route: RoutePreview<'_>,
    ) {
        let destination = route.points.back().copied();
        if self.destination.is_some() && self.destination != destination && destination.is_some() {
            self.retarget_time = 0.40;
        } else {
            self.retarget_time = (self.retarget_time - seconds).max(0.0);
        }
        self.destination = destination;
        let previous = std::array::from_fn(|i| self.foot(i, 1.0));
        self.phase = (self.phase + self.step).fract();
        self.previous_step = self.step;
        self.before = self.after;
        self.after = next;
        self.previous_sector = self.sector;
        self.sector = stable_sector(next.heading, self.previous_sector);
        let last_shift = std::mem::replace(&mut self.shift, displacement);
        let was_active = self.active;
        let turn = crate::cat::angle_delta(azimuth(self.before.heading), azimuth(next.heading));
        self.active = displacement != Vec2::ZERO || turn.abs() > 0.0001;
        // Measure the stride on the game route. The camera foreshortens
        // the skeleton, but does not change cadence between N/S and E/W.
        let travel = unproject(displacement);
        // A polyline corner spends its turning distance over several
        // samples, instead of skipping through a swing in one tick.
        self.turn_budget = if displacement == Vec2::ZERO {
            0.0
        } else {
            0.45 * self.turn_budget + 0.55 * turn.abs()
        };
        self.step = if displacement == Vec2::ZERO {
            turn.abs() / 1.2
        } else {
            (displacement.length() + 0.42 * SIN_CAMERA * self.turn_budget)
                / self.animal.stride(next.gait)
        };
        if matches!(self.animal, Animal::Dog) {
            // The dog's in-place pivots should still contain several
            // simulation samples per lift window.
            self.step = self.step.min(0.20);
        }
        // Filter curvature over the travelled distance. Polygonal routes
        // alternate straight segments with a turn concentrated in one tick.
        self.curvature = if displacement == Vec2::ZERO || last_shift == Vec2::ZERO {
            0.0
        } else {
            let change = crate::cat::angle_delta(self.before.heading, next.heading);
            (self.curvature * 0.55 + change) / (0.55 + displacement.length())
        };
        if self.active && self.before.gait > 0.15 && next.gait <= 0.15 {
            self.gait_handoff = 0.25;
        } else {
            self.gait_handoff = (self.gait_handoff - seconds).max(0.0);
        }
        if !self.active {
            if was_active {
                self.settle_from = previous;
            }
            self.previous_settle = self.settle;
            self.settle = (self.settle + seconds / 0.22).min(1.0);
            return;
        }
        self.settle = 0.0;
        self.previous_settle = 0.0;
        let contact = contact_duration(next.gait);
        let walking = next.gait <= 0.15;
        let handing_off = walking && self.gait_handoff > 0.0;
        if walking && !was_active {
            self.phase = 0.40;
        }
        let limit = self.animal.reach_limit(next);
        let sockets: [Vec2; 4] = std::array::from_fn(|i| {
            self.animal
                .socket(i, next, self.phase + self.step, 0.0)
                .truncate()
                + travel
        });
        let mut cycles = self.cycles;
        for (i, cycle) in cycles.iter_mut().enumerate() {
            let desired = (self.phase + offset(i, next.gait)).fract();
            cycle.begin_tick(was_active, last_shift, desired, contact);
            if walking {
                if cycle.swing.is_none() {
                    cycle.phase = desired;
                }
                cycle.step = self.step;
            } else {
                let error = (desired - cycle.phase + 0.5).rem_euclid(1.0) - 0.5;
                cycle.step = self.step + error.clamp(-0.15 * self.step, 0.15 * self.step);
            }
            cycle.pad = previous[i];
            if !was_active && cycle.pad.lift > 0.0 {
                // A new order can arrive halfway through settling. Keep
                // the foot airborne in the scheduler until it has landed.
                cycle.phase = 1.0 - (2.0 * self.step).min(1.0 - contact);
                let mut touchdown = cycle.pad;
                touchdown.lift = 0.0;
                cycle.swing = Some(Swing {
                    from: cycle.pad,
                    to: touchdown,
                    begin: cycle.phase,
                    height: 0.0,
                });
            }
        }
        let extension: [f32; 4] = std::array::from_fn(|i| {
            let reach = unproject(previous[i].ground) - sockets[i];
            if reach.dot(travel) < 0.0 {
                reach.length()
            } else {
                0.0
            }
        });
        let walking_lifts: [bool; 4] = std::array::from_fn(|i| {
            let cycle = cycles[i];
            let j = i ^ 1;
            let partner = cycles[j];
            if partner.swing.is_some() {
                return false;
            }
            // The common phase can postpone a foot carried over from
            // the running cadence. Replant the more extended foot first.
            if handing_off && extension[i].max(extension[j]) > limit - 0.04 {
                return extension[i] > extension[j];
            }
            // If a large phase advance crosses both lift thresholds, the
            // foot furthest through its window takes priority.
            partner.phase + partner.step < contact || cycle.phase > partner.phase
        });
        for (i, pad) in previous.into_iter().enumerate() {
            let mut cycle = cycles[i];
            let socket = sockets[i];
            if cycle.swing.is_none() {
                if !walking && (extension[i] > limit || pad.lift > 0.0) {
                    cycle.phase = cycle.phase.max(contact);
                }
                let overdue = handing_off && extension[i] > limit - 0.04;
                let lift_allowed =
                    !walking || (walking_lifts[i] && (overdue || 1.0 - cycle.phase >= cycle.step));
                if lift_allowed && (overdue || cycle.phase + cycle.step >= contact) {
                    let begin = if overdue {
                        // Give the recovery swing its own full phase
                        // window instead of finishing the missed one.
                        cycle.phase = 1.0 - (3.5 * cycle.step).min(1.0 - contact);
                        cycle.phase
                    } else {
                        cycle.phase.max(contact)
                    };
                    let ticks = (1.0 - cycle.phase) / cycle.step;
                    cycle.swing = Some(Swing {
                        from: pad,
                        to: if walking && (!route.points.is_empty() || route.coast_to.is_some()) {
                            self.route_landing(i, 1.0 - cycle.phase - cycle.step, contact, route)
                        } else {
                            self.landing(i, ticks, contact, turn)
                        },
                        begin,
                        height: 0.085 + 0.05 * next.gait,
                    });
                }
            }
            if let Some(swing) = &mut cycle.swing
                && pad.lift > 0.0
                && self.retarget_time > 0.0
                && turn.abs() > 0.06
                && cycle.phase < 0.9
            {
                let ticks = ((1.0 - cycle.phase) / cycle.step).min(5.0);
                let landing = self.landing(i, ticks, contact * 0.5, turn);
                let old_offset = unproject(swing.to.ground - landing.ground);
                if old_offset.length() > limit
                    && old_offset.perp_dot(travel).abs() > 0.20 * travel.length()
                {
                    // Start a new airborne arc from the current pad when a
                    // sharp turn puts the old landing outside the new stride.
                    *swing = Swing {
                        from: pad,
                        to: landing,
                        begin: cycle.phase,
                        height: 0.025,
                    };
                }
            }
            cycle.fit_swing(socket, travel, limit, self.step);
            if walking && cycle.phase + self.step >= 1.0 {
                cycle.step = cycle.step.max(1.0 - cycle.phase);
            }
            self.cycles[i] = cycle;
        }
    }

    fn route_landing(
        &self,
        i: usize,
        remaining: f32,
        contact: f32,
        route: RoutePreview<'_>,
    ) -> Foot {
        let position = route.position;
        let predict = |mut budget: f32| {
            let mut cursor = position;
            let mut pose = self.after;
            for point in route.upcoming() {
                let delta = point - cursor;
                let length = delta.length();
                if length < 0.0001 {
                    continue;
                }
                let heading = delta.y.atan2(delta.x);
                let angle = crate::cat::angle_delta(azimuth(pose.heading), azimuth(heading));
                let turn_cost = if cursor == position && self.shift == Vec2::ZERO {
                    angle.abs() / 1.2
                } else {
                    0.42 * SIN_CAMERA * angle.abs() / self.animal.stride(pose.gait)
                };
                if budget < turn_cost {
                    let direction =
                        Vec2::from_angle(azimuth(pose.heading) + angle * budget / turn_cost);
                    pose.heading = (direction.y * SIN_CAMERA).atan2(direction.x);
                    break;
                }
                pose.heading = heading;
                budget -= turn_cost;
                let distance = budget * self.animal.stride(pose.gait);
                if distance < length {
                    cursor += delta * (distance / length);
                    break;
                }
                cursor = point;
                budget -= length / self.animal.stride(pose.gait);
            }
            let hip = self.animal.socket(i, pose, self.phase, 0.0).truncate();
            (
                cursor - position + self.shift + project_ground(hip),
                pose.heading,
            )
        };
        let (touch, heading) = predict(remaining.max(0.0));
        let (release, _) = predict((remaining + contact).max(0.0));
        Foot {
            ground: touch.lerp(release, 0.5),
            lift: 0.0,
            heading,
        }
    }

    fn landing(&self, i: usize, ticks: f32, contact: f32, turn: f32) -> Foot {
        // Aim at the middle of the next stance. On an arc the root
        // moves along the mean tangent and the shoulders also turn.
        let travel = unproject(self.shift);
        let lead = (travel / self.step * (contact * 0.5))
            .clamp_length_max(0.355 + 0.065 * self.after.crouch());
        let path = project_ground(travel * ticks + lead).clamp_length_max(1.05);
        let yaw = self.curvature * path.length();
        let heading = if self.shift == Vec2::ZERO {
            let pivot = turn * (ticks + contact * 0.5 / self.step);
            let dir = Vec2::from_angle(azimuth(self.before.heading) + pivot);
            (dir.y * SIN_CAMERA).atan2(dir.x)
        } else {
            self.after.heading + yaw
        };
        let mut to = self.animal.rest(
            Pose {
                heading,
                ..self.after
            },
            i,
        );
        if travel != Vec2::ZERO {
            let ideal = self
                .animal
                .socket(
                    i,
                    Pose {
                        heading,
                        ..self.after
                    },
                    self.phase,
                    0.0,
                )
                .truncate();
            to.ground = project_ground(ideal) + Vec2::from_angle(yaw * 0.5).rotate(path);
        }
        to
    }

    fn bob(&self, pose: Pose, phase: f32, alpha: f32) -> f32 {
        let speed = self.previous_step + (self.step - self.previous_step) * alpha;
        (phase * TAU * 2.0).cos() * speed.min(0.07) * pose.standing * 0.23
    }

    fn supported_bob(&self, pose: Pose, phase: f32, alpha: f32) -> f32 {
        let bob = self.bob(pose, phase, alpha);
        let support_weight = 1.0 - smooth((pose.gait - 0.15) / 0.20);
        if support_weight == 0.0 {
            return bob;
        }
        let mut compression: f32 = 0.0;
        for i in 0..4 {
            let foot = self.foot(i, alpha);
            let pad = unproject(foot.ground).extend(self.animal.pad_height() + foot.lift);
            let hip = self.animal.socket(i, pose, phase, bob);
            let lengths = self.animal.lengths(i);
            // Find the highest pelvis that leaves the chain within its
            // reach budget while keeping the pad at its sampled position.
            let reach = lengths[0] + lengths[1] + 0.04;
            let horizontal = (hip - pad).truncate().length_squared();
            let height = (reach * reach - horizontal).max(0.0).sqrt();
            compression = compression.max(hip.z - pad.z - height);
        }
        let limit = match self.animal {
            Animal::Cat => 0.14,
            Animal::Dog => 0.23,
        };
        bob - compression.clamp(0.0, limit) * support_weight
    }

    fn pose(&self, alpha: f32) -> Pose {
        self.before.interpolate(self.after, alpha)
    }

    fn foot(&self, i: usize, alpha: f32) -> Foot {
        if self.active {
            let mut foot = self.cycles[i].sample(alpha);
            foot.ground -= self.shift * alpha;
            return foot;
        }
        let time = self.previous_settle + alpha * (self.settle - self.previous_settle);
        let from = self.settle_from[i];
        let partner = self.settle_from[i ^ 1];
        // Finish an airborne foot before lifting its partner to settle.
        let first = if (from.lift > 0.0) != (partner.lift > 0.0) {
            from.lift > 0.0
        } else {
            matches!(i, 0 | 3)
        };
        let delay = if first { 0.0 } else { 0.50 };
        let to = self.animal.rest(self.pose(alpha), i);
        let height = 0.17 * from.ground.distance(to.ground).min(0.25);
        from.swing(to, (time - delay) / 0.50, height)
    }
}

fn tile(index: u32, columns: u32) -> SpriteFrame {
    SpriteFrame {
        x: index % columns * TILE,
        y: index / columns * TILE,
        width: TILE,
        height: TILE,
    }
}

fn stretch_key(pose: Pose, phase: f32) -> i32 {
    if pose.gait > 0.0 {
        ((phase * TAU).cos() * pose.gait * 2.0).round() as i32
    } else {
        0
    }
}

fn stable_sector(heading: f32, previous: u32) -> u32 {
    let step = TAU / DIRECTIONS as f32;
    let center = previous as f32 * step;
    // The tangent of a polygonal arc can lie on the exact boundary
    // between adjacent views. Do not toggle on floating-point noise.
    if crate::cat::angle_delta(center, heading).abs() <= step * 0.54 {
        previous
    } else {
        ((heading / step).round() as i32).rem_euclid(DIRECTIONS as i32) as u32
    }
}

fn body_index(pose: Pose, phase: f32, direction: u32) -> u32 {
    let stretch = stretch_key(pose, phase);
    let posture = if stretch != 0 && pose.standing == 1.0 {
        (15 + stretch) as u32
    } else {
        (6.0 * (pose.standing + pose.crouch())).round() as u32
    };
    direction * POSTURES + posture
}

fn body_registration(index: u32) -> (SpriteFrame, Vec2, Vec2) {
    registered_body(BODY_REGISTRATION, BODY_SIZE, index)
}

fn registered_body(registration: &[u8], world_size: f32, index: u32) -> (SpriteFrame, Vec2, Vec2) {
    // Six little-endian u16 values: atlas rectangle, then original tile origin.
    let entry = &registration[index as usize * 12..][..12];
    let [x, y, width, height, source_x, source_y] =
        std::array::from_fn(|i| u32::from(u16::from_le_bytes([entry[2 * i], entry[2 * i + 1]])));
    let pixels = Vec2::new(width as f32, height as f32);
    let center = Vec2::new(source_x as f32, source_y as f32) + pixels * 0.5;
    let offset = (center - Vec2::splat(TILE as f32 * 0.5)) * Vec2::new(1.0, -1.0);
    let scale = world_size / TILE as f32;
    (
        SpriteFrame {
            x,
            y,
            width,
            height,
        },
        offset * scale,
        pixels * scale,
    )
}

#[derive(Clone, Copy)]
struct Part {
    frame: SpriteFrame,
    position: Vec2,
    size: Vec2,
    angle: f32,
    flip_x: bool,
    order: i32,
}

// Each segment has two measured joints, in the pixel coordinates of
// the source tile. The wrist on a bent hind leg sits off its center line.
const SEGMENT_SPANS: [f32; 4] = [1.55, 1.48, 2.10, 1.54];
const SEGMENT_JOINTS: [(Vec2, Vec2); 4] = [
    (Vec2::new(134.0, 92.0), Vec2::new(146.0, 224.0)),
    (Vec2::new(132.0, 90.0), Vec2::new(148.0, 224.0)),
    (Vec2::new(138.0, 125.0), Vec2::new(103.0, 265.0)),
    (Vec2::new(122.0, 123.0), Vec2::new(173.0, 213.0)),
];

const DOG_SEGMENT_SPANS: [f32; 4] = [2.20, 2.35, 3.10, 1.65];
const DOG_SEGMENT_JOINTS: [(Vec2, Vec2); 4] = [
    (Vec2::new(147.93, 95.56), Vec2::new(133.53, 200.29)),
    (Vec2::new(131.74, 56.99), Vec2::new(152.58, 232.24)),
    (Vec2::new(144.00, 77.11), Vec2::new(103.12, 222.04)),
    (Vec2::new(130.04, 89.89), Vec2::new(159.71, 201.60)),
];

impl Part {
    fn animal_segment(
        animal: Animal,
        index: u32,
        start: Vec2,
        end: Vec2,
        order: i32,
        flip_x: bool,
    ) -> Self {
        let (spans, joints, scale) = match animal {
            Animal::Cat => (SEGMENT_SPANS, SEGMENT_JOINTS, MODEL_SCALE),
            Animal::Dog => (DOG_SEGMENT_SPANS, DOG_SEGMENT_JOINTS, DOG_SCALE),
        };
        let span = spans[index as usize];
        let (source_start, source_end) = joints[index as usize];
        let axis = end - start;
        let length = axis.length().max(f32::EPSILON);
        let source_axis = source_end - source_start;
        let pixels = TILE as f32;
        let horizontal_scale = (span * scale / pixels).min(0.85 * length / source_axis.x.abs());
        let signed_scale = horizontal_scale * if flip_x { -1.0 } else { 1.0 };
        let horizontal = source_axis.x * signed_scale;
        let vertical = (length * length - horizontal * horizontal).sqrt();
        let vertical_scale = vertical / source_axis.y;
        let angle = axis.y.atan2(axis.x) - (-vertical).atan2(horizontal);
        let source_offset =
            (source_start - Vec2::splat(pixels * 0.5)) * Vec2::new(signed_scale, -vertical_scale);
        Self {
            frame: tile(index, 5),
            position: start - Vec2::from_angle(angle).rotate(source_offset),
            size: Vec2::new(horizontal_scale, vertical_scale) * pixels,
            angle,
            flip_x,
            order,
        }
    }
}

// Lengths in floor units, before foreshortening. The hind upper tile
// includes the knee, so the second pivot is the hock, not the knee.
const FORE: [f32; 2] = [0.26, 0.27];
const HIND: [f32; 2] = [0.32, 0.24];
const PAD_HEIGHT: f32 = 0.038;

fn socket(i: usize, pose: Pose, phase: f32, bob: f32) -> Vec3 {
    let rest = PELVIS[i];
    let stretch = stretch_key(pose, phase) as f32 * 0.020;
    let x = rest.x * (1.0 + stretch);
    let z = if i < 2 { 1.77 } else { 1.82 };
    let pitch = -0.25 * pose.sit() + 0.035 * pose.crouch();
    let (sin, cos) = pitch.sin_cos();
    let height = z * cos - x * sin - 0.46 * pose.sit() - 0.64 * pose.crouch();
    let floor = Vec2::new(x * cos + z * sin, rest.y);
    Vec2::from_angle(azimuth(pose.heading))
        .rotate(floor * MODEL_SCALE)
        .extend(height * MODEL_SCALE + bob)
}

fn project(point: Vec3) -> Vec2 {
    project_ground(point.truncate()) + Vec2::Y * point.z * COS_CAMERA
}

struct Leg {
    root: Vec3,
    joint: Vec3,
    pad: Vec3,
}

impl Leg {
    fn solve(socket: Vec3, pad: Vec3, forward: Vec3, [upper, lower]: [f32; 2]) -> Self {
        // The pad owns the world contact. At full extension the shoulder
        // slides under the torso instead of dragging the toes or scaling bones.
        let axis = (pad - socket).try_normalize().unwrap_or(-Vec3::Z);
        let reach = socket
            .distance(pad)
            .clamp((upper - lower).abs() + 0.0001, upper + lower - 0.0001);
        let root = pad - axis * reach;
        let along = (upper * upper - lower * lower + reach * reach) / (2.0 * reach);
        let radius = (upper * upper - along * along).max(0.0).sqrt();
        // Both the elbow and hock point back, including in the front view.
        let back = (axis * forward.dot(axis) - forward)
            .try_normalize()
            .unwrap_or(Vec3::Z);
        let joint = root + axis * along + back * radius;
        Self { root, joint, pad }
    }

    fn animal_parts(
        &self,
        animal: Animal,
        i: usize,
        player: Vec2,
        heading: f32,
        foot: Foot,
    ) -> [Part; 3] {
        let hip = player + project(self.root);
        let joint = player + project(self.joint);
        let pad = player + project(self.pad);
        let flip = heading.cos() < 0.0;
        let index = if i < 2 { 0 } else { 2 };
        // The single torso tile includes the muzzle and both eyes. Keep
        // even the nearest wrist behind it throughout a pivot.
        let order = if foot.ground.y < 0.0 { -1 } else { -2 };
        [
            Part::animal_segment(animal, index, hip, joint, order, flip),
            Part::animal_segment(animal, index + 1, joint, pad, order, flip),
            Part {
                frame: tile(4, 5),
                position: pad,
                size: Vec2::splat(match animal {
                    Animal::Cat => 0.96 * MODEL_SCALE,
                    Animal::Dog => 1.42 * DOG_SCALE,
                }),
                angle: foot.heading,
                flip_x: false,
                order,
            },
        ]
    }
}

pub struct Rig {
    body: AssetId,
    dog_registration: Option<Vec<u8>>,
    legs: AssetId,
    entities: [Entity; 13],
}

impl Rig {
    pub fn new(world: &mut World, body: AssetId, legs: AssetId) -> Self {
        Self {
            body,
            dog_registration: None,
            legs,
            entities: std::array::from_fn(|_| world.spawn()),
        }
    }

    pub fn new_dog(
        world: &mut World,
        body: AssetId,
        legs: AssetId,
        registration: Vec<u8>,
    ) -> std::io::Result<Self> {
        if registration.len() != (DIRECTIONS * DOG_POSTURES * 12) as usize {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Invalid dog body atlas registration",
            ));
        }
        let mut rig = Self::new(world, body, legs);
        rig.dog_registration = Some(registration);
        Ok(rig)
    }

    pub fn draw(
        &self,
        world: &mut World,
        motion: &Motion,
        player: Vec2,
        alpha: f32,
        layer: i32,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let alpha = alpha.clamp(0.0, 1.0);
        let pose = motion.pose(alpha);
        let phase = motion.phase + motion.step * alpha;
        let bob = motion.supported_bob(pose, phase, alpha);
        let z = bob * COS_CAMERA;
        let direction = stable_sector(pose.heading, motion.previous_sector);
        let (frame, offset, size, ground_to_center) = match motion.animal {
            Animal::Cat => {
                let (frame, offset, size) = body_registration(body_index(pose, phase, direction));
                (frame, offset, size, GROUND_TO_CENTER)
            }
            Animal::Dog => {
                let registration = self.dog_registration.as_deref().ok_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "Missing dog body atlas registration",
                    )
                })?;
                let index = direction * DOG_POSTURES + dog_posture(pose, phase);
                let (frame, offset, size) = registered_body(registration, DOG_BODY_SIZE, index);
                (frame, offset, size, DOG_BODY_SIZE * 5.0 / 32.0)
            }
        };
        let body = Part {
            frame,
            position: player + Vec2::Y * (ground_to_center + z) + offset,
            size,
            angle: 0.0,
            flip_x: false,
            order: 0,
        };
        self.draw_part(world, self.entities[0], body, self.body, layer)?;
        let forward = Vec2::from_angle(azimuth(pose.heading)).extend(0.0);
        for i in 0..4 {
            let foot = motion.foot(i, alpha);
            let pad = unproject(foot.ground).extend(motion.animal.pad_height() + foot.lift);
            let lengths = motion.animal.lengths(i);
            let leg = Leg::solve(
                motion.animal.socket(i, pose, phase, bob),
                pad,
                forward,
                lengths,
            );
            for (j, part) in leg
                .animal_parts(motion.animal, i, player, pose.heading, foot)
                .into_iter()
                .enumerate()
            {
                self.draw_part(world, self.entities[1 + i * 3 + j], part, self.legs, layer)?;
            }
        }
        Ok(())
    }

    fn draw_part(
        &self,
        world: &mut World,
        entity: Entity,
        part: Part,
        texture: AssetId,
        layer: i32,
    ) -> Result<(), Box<dyn std::error::Error>> {
        world.insert(
            entity,
            Transform {
                position: part.position.extend(0.0),
                rotation: Quat::from_rotation_z(part.angle),
                scale: Vec2::new(if part.flip_x { -1.0 } else { 1.0 }, 1.0).extend(1.0),
            },
        )?;
        world.insert(
            entity,
            Sprite {
                texture,
                size: part.size,
                layer: layer + part.order,
            },
        )?;
        world.insert(entity, part.frame)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cat::walk_circle,
        mission::{Gait, Mission},
    };
    use std::{collections::BTreeSet, time::Duration};

    const TICK: Duration = Duration::from_nanos(16_666_667);
    const PIXELS_PER_CELL: f32 = 720.0 / 9.5;

    fn assert_chains(motion: &Motion, alpha: f32) {
        let pose = motion.pose(alpha);
        let phase = motion.phase + motion.step * alpha;
        let bob = motion.supported_bob(pose, phase, alpha);
        let forward = Vec2::from_angle(azimuth(pose.heading)).extend(0.0);
        for i in 0..4 {
            let foot = motion.foot(i, alpha);
            let pad = unproject(foot.ground).extend(motion.animal.pad_height() + foot.lift);
            let lengths = motion.animal.lengths(i);
            let socket = motion.animal.socket(i, pose, phase, bob);
            let leg = Leg::solve(socket, pad, forward, lengths);
            assert!((leg.root.distance(leg.joint) / lengths[0] - 1.0).abs() < 0.001);
            assert!((leg.joint.distance(leg.pad) / lengths[1] - 1.0).abs() < 0.001);
            assert!(
                leg.root.distance(socket) < 0.10,
                "detached leg {i}: {} gait {} phase {} alpha {alpha} cycles {:?}",
                leg.root.distance(socket),
                pose.gait,
                phase,
                motion.cycles.map(|c| (c.phase, c.step, c.swing.is_some()))
            );
            let axis = (leg.pad - leg.root).normalize();
            let bend = leg.joint - leg.root;
            assert!((bend - axis * axis.dot(bend)).dot(forward) < 0.0);
            let toe = leg.animal_parts(motion.animal, i, Vec2::ZERO, pose.heading, foot)[2];
            assert!(toe.position.distance(project(pad)) < 0.00001);
            assert_eq!(toe.angle, foot.heading);
        }
    }

    #[test]
    fn dog_patrol_keeps_opposite_paws_planted() {
        for direction in 0..8 {
            let heading = direction as f32 * TAU / 8.0;
            let mut motion = Motion::dog(heading);
            let mut position = Vec2::ZERO;
            let movement = Vec2::from_angle(heading) * (1.65 * TICK.as_secs_f32());
            let route = std::collections::VecDeque::from([movement * 600.0]);
            let mut contacts = [None; 4];
            for _ in 0..180 {
                position += movement;
                motion.advance_on_route(
                    Pose {
                        heading,
                        standing: 1.0,
                        gait: 0.0,
                    },
                    movement,
                    TICK.as_secs_f32(),
                    RoutePreview {
                        position,
                        points: &route,
                        coast_to: None,
                    },
                );
                for sample in 1..=16 {
                    let alpha = sample as f32 / 16.0;
                    let paws: [Foot; 4] = std::array::from_fn(|i| motion.foot(i, alpha));
                    assert!(paws[0].lift < 0.001 || paws[1].lift < 0.001);
                    assert!(paws[2].lift < 0.001 || paws[3].lift < 0.001);
                    for (i, foot) in paws.into_iter().enumerate() {
                        let ground = position - movement * (1.0 - alpha) + foot.ground;
                        if foot.lift < 0.00001 {
                            if let Some(anchor) = contacts[i] {
                                assert!(ground.distance(anchor) * PIXELS_PER_CELL < 2.0);
                            } else {
                                contacts[i] = Some(ground);
                            }
                        } else {
                            contacts[i] = None;
                        }
                    }
                    assert_chains(&motion, alpha);
                }
            }
        }
    }

    #[test]
    fn dog_turns_chases_and_recovers_from_a_stun() {
        for heading in [std::f32::consts::FRAC_PI_2, std::f32::consts::PI] {
            let mut dog = crate::dog::DogMotion::default();
            let facing = Vec2::from_angle(heading);
            let mut position = Vec2::ZERO;
            let route = std::collections::VecDeque::from([facing * 20.0]);
            for tick in 0..200 {
                let (state, speed, stunned) = match tick {
                    0..=19 => (game_engine::PerceptionState::Suspicious, 0.0, false),
                    20..=59 | 150..=199 => (game_engine::PerceptionState::Lost, 1.65, false),
                    60..=99 => (game_engine::PerceptionState::Detected, 6.2, false),
                    _ => (game_engine::PerceptionState::Detected, 0.0, true),
                };
                let movement = facing * (speed * TICK.as_secs_f32());
                position += movement;
                dog.advance(
                    movement,
                    dog.turn_toward(facing, TICK),
                    state,
                    stunned,
                    TICK,
                    RoutePreview {
                        position,
                        points: &route,
                        coast_to: None,
                    },
                );
                for sample in 1..=16 {
                    assert_chains(&dog.rig, sample as f32 / 16.0);
                }
                if tick == 140 {
                    assert_eq!(dog_posture(dog.rig.after, dog.rig.phase), 4);
                }
            }
        }
    }

    #[test]
    fn dog_patrol_turns_at_both_spawn_points_without_detaching_a_limb() {
        for continuing in [false, true] {
            let mut mission = Mission::new(continuing);
            let mut route = Default::default();
            let start = mission.guard.position;
            let mut travelled = 0.0;
            for tick in 0..1200 {
                mission.step_route(&mut route, Gait::Walk, false, TICK);
                travelled += mission
                    .guard
                    .position
                    .distance(mission.guard.previous_position);
                let rig = &mission.guard.motion.rig;
                let visible_facing = Vec2::from_angle(rig.after.heading);
                assert!(visible_facing.dot(mission.guard.facing) > 0.999);
                for frame in 1..=16 {
                    let alpha = frame as f32 / 16.0;
                    let paws: [Foot; 4] = std::array::from_fn(|i| rig.foot(i, alpha));
                    assert!(paws[0].lift < 0.001 || paws[1].lift < 0.001, "tick {tick}");
                    assert!(paws[2].lift < 0.001 || paws[3].lift < 0.001, "tick {tick}");
                    assert_chains(rig, alpha);
                }
            }
            assert!(travelled > 4.0, "stationary guard at {start:?}");
        }
    }

    #[test]
    fn cadence_follows_distance_and_support_matches_each_gait() {
        for heading in [0.0, std::f32::consts::FRAC_PI_2] {
            for (gait, mode) in [(-1.0, Gait::Sneak), (0.0, Gait::Walk), (1.0, Gait::Run)] {
                let mut motion = Motion::default();
                let mut support = [0; 5];
                let mut touches = [0; 4];
                let pose = Pose {
                    heading,
                    standing: 1.0,
                    gait,
                };
                let delta = Vec2::from_angle(heading) * (mode.speed() / 60.0);
                for tick in 0..420 {
                    motion.advance(pose, delta, TICK.as_secs_f32());
                    if tick < 120 {
                        continue;
                    }
                    let planted = (0..4).filter(|&i| motion.foot(i, 1.0).lift < 1e-5).count();
                    support[planted] += 1;
                    for (i, c) in motion.cycles.iter().enumerate() {
                        if c.phase + c.step >= 1.0 {
                            touches[i] += 1
                        }
                    }
                }
                let expected = 5.0 * mode.speed() / stride(gait);
                for count in touches {
                    assert!(
                        (count as f32 - expected).abs() <= 1.0,
                        "{mode:?} {heading}: {count}"
                    );
                }
                match mode {
                    Gait::Sneak => assert_eq!(support[3] + support[4], 300),
                    Gait::Walk => assert!(support[0] == 0 && support[2] > 150),
                    Gait::Run => assert!(support[0] > 0 && support[2] > 0),
                }
            }
        }
    }

    #[test]
    fn walking_and_sneaking_keep_support_in_each_pair() {
        for gait in [Gait::Walk, Gait::Sneak] {
            for scenario in 0..6 {
                let mut mission = Mission::new(false);
                let mut route = Default::default();
                if scenario < 2 {
                    let sign = if scenario == 0 { 1.0 } else { -1.0 };
                    let (start, circle) = walk_circle(sign);
                    mission.player = start;
                    mission.previous_player = start;
                    route = circle;
                } else if scenario == 2 {
                    let target = mission.player - 2.0 * Vec2::Y;
                    assert!(mission.replace_route(&mut route, target));
                } else {
                    assert!(mission.replace_route(&mut route, Vec2::new(8.5, 8.5)));
                    for _ in 0..[45, 47, 58][scenario - 3] {
                        mission.step_route(&mut route, gait, false, TICK);
                    }
                    let target = mission.player + Vec2::splat(134.0 * 9.5 / 1080.0);
                    assert!(mission.replace_route(&mut route, target));
                }
                let mut stopped = 0;
                for tick in 0..1000 {
                    mission.step_route(&mut route, gait, false, TICK);
                    let rig = &mission.cat.rig;
                    for frame in 1..=16 {
                        let alpha = frame as f32 / 16.0;
                        let airborne: [bool; 4] =
                            std::array::from_fn(|i| rig.foot(i, alpha).lift > 0.001);
                        assert!(
                            !(airborne[0] && airborne[1] || airborne[2] && airborne[3]),
                            "{gait:?} scenario {scenario} tick {tick} alpha {alpha}"
                        );
                        assert_chains(rig, alpha);
                    }
                    if route.is_empty() {
                        stopped += 1;
                        if stopped == 45 {
                            break;
                        }
                    }
                }
                assert!(route.is_empty());
            }
        }
    }

    #[test]
    fn restarting_during_settle_finishes_the_airborne_steps() {
        for restart_tick in 63..=68 {
            let mut mission = Mission::new(false);
            let mut route = Default::default();
            assert!(mission.replace_route(&mut route, Vec2::new(4.5, 8.5)));
            for _ in 0..restart_tick {
                mission.step_route(&mut route, Gait::Walk, false, TICK);
            }
            assert!(mission.replace_route(&mut route, mission.player + 2.0 * Vec2::X));
            for tick in 0..120 {
                mission.step_route(&mut route, Gait::Walk, false, TICK);
                let rig = &mission.cat.rig;
                for frame in 1..=16 {
                    let alpha = frame as f32 / 16.0;
                    let airborne: [bool; 4] =
                        std::array::from_fn(|i| rig.foot(i, alpha).lift > 0.001);
                    assert!(
                        !(airborne[0] && airborne[1] || airborne[2] && airborne[3]),
                        "restart at {restart_tick}, tick {tick}, alpha {alpha}"
                    );
                    assert_chains(rig, alpha);
                }
            }
        }
    }

    #[test]
    fn planted_and_swinging_legs_follow_the_braking_direction() {
        for offset in [-2.0 * Vec2::Y, -1.5 * Vec2::X] {
            let mut mission = Mission::new(false);
            let mut route = Default::default();
            assert!(mission.replace_route(&mut route, Vec2::new(8.5, 8.5)));
            for _ in 0..46 {
                mission.step_route(&mut route, Gait::Walk, false, TICK);
            }
            assert!(mission.replace_route(&mut route, mission.player + offset));
            for _ in 0..140 {
                mission.step_route(&mut route, Gait::Walk, false, TICK);
                for frame in 1..=16 {
                    assert_chains(&mission.cat.rig, frame as f32 / 16.0);
                }
            }
        }
    }

    #[test]
    fn switching_from_run_to_sneak_keeps_reach_and_foot_speed() {
        for sign in [1.0, -1.0] {
            for switch_tick in 95..=175 {
                let (start, mut route) = walk_circle(sign);
                let mut mission = Mission::new(false);
                mission.player = start;
                mission.previous_player = start;
                for tick in 0..switch_tick + 50 {
                    let gait = if tick < switch_tick {
                        Gait::Run
                    } else {
                        Gait::Sneak
                    };
                    let prior_feet: [Foot; 4] =
                        std::array::from_fn(|i| mission.cat.rig.foot(i, 1.0));
                    mission.step_route(&mut route, gait, false, TICK);
                    if tick < switch_tick {
                        continue;
                    }
                    let rig = &mission.cat.rig;
                    for (i, prior) in prior_feet.into_iter().enumerate() {
                        let current = rig.foot(i, 0.0);
                        assert!(prior.ground.distance(current.ground) < 0.00001);
                        assert!((prior.lift - current.lift).abs() < 0.00001);
                        if rig.after.gait <= 0.15
                            && let Some(swing) = rig.cycles[i].swing
                            && swing.begin == rig.cycles[i].phase
                        {
                            assert!(1.0 - swing.begin >= rig.step, "tick {tick}");
                        }
                    }
                    let sample = |i, alpha| {
                        let foot = rig.foot(i, alpha);
                        mission.previous_player.lerp(mission.player, alpha)
                            + foot.ground
                            + Vec2::Y * (foot.lift * COS_CAMERA)
                    };
                    for frame in 1..=16 {
                        let alpha = frame as f32 / 16.0;
                        for i in 0..4 {
                            let distance = sample(i, alpha).distance(sample(i, alpha - 1.0 / 16.0));
                            assert!(
                                distance < 0.035,
                                "circle {sign}, switch {switch_tick}, tick {tick}, foot {i}: {distance}"
                            );
                        }
                        assert_chains(rig, alpha);
                    }
                }
            }
        }
    }

    #[test]
    fn sharp_retarget_keeps_limbs_attached() {
        for (gait, approach_ticks, offset) in [(Gait::Walk, 45, 134.0), (Gait::Run, 35, 134.0)] {
            let mut mission = Mission::new(false);
            let mut route = Default::default();
            assert!(mission.replace_route(&mut route, Vec2::new(8.5, 8.5)));
            for _ in 0..approach_ticks {
                mission.step_route(&mut route, gait, false, TICK);
            }
            let target = mission.player + Vec2::splat(offset * 9.5 / 1080.0);
            assert!(mission.replace_route(&mut route, target));
            for _ in 0..120 {
                mission.step_route(&mut route, gait, false, TICK);
                for frame in 0..=8 {
                    assert_chains(&mission.cat.rig, frame as f32 / 8.0);
                }
            }
        }
    }

    #[test]
    fn east_to_south_keeps_every_limb_behind_the_face() {
        let mut world = World::new();
        let texture = game_engine::AssetStore::new("resources".into())
            .load("cat-rig-legs.png")
            .unwrap();
        let rig = Rig::new(&mut world, texture, texture);
        let mut mission = Mission::new(false);
        let mut route = Default::default();
        // Right click at (960,730) in the 1920x1080 player-centred view.
        let target = mission.player - Vec2::Y * (190.0 * 9.5 / 1080.0);
        assert!(mission.replace_route(&mut route, target));
        for _ in 0..180 {
            mission.step_route(&mut route, Gait::Walk, false, TICK);
            for j in 0..=8 {
                let alpha = j as f32 / 8.0;
                let player = mission.previous_player.lerp(mission.player, alpha);
                assert_chains(&mission.cat.rig, alpha);
                rig.draw(&mut world, &mission.cat.rig, player, alpha, 10)
                    .unwrap();
                let layer = |entity| world.get::<Sprite>(entity).unwrap().layer;
                for &limb in &rig.entities[1..] {
                    assert!(layer(limb) < layer(rig.entities[0]));
                }
            }
        }
        assert!(mission.player.distance(target) < 0.015);
    }

    #[test]
    fn changing_modifiers_on_a_curve_preserves_swing_targets_and_tick_continuity() {
        for sign in [1.0, -1.0] {
            let (start, mut route) = walk_circle(sign);
            let mut mission = Mission::new(false);
            mission.player = start;
            mission.previous_player = start;
            let mut fixed_targets = 0;
            for tick in 0..1000 {
                let previous = &mission.cat.rig;
                let feet: [Foot; 4] = std::array::from_fn(|i| previous.foot(i, 1.0));
                let cycles = previous.cycles;
                let shift = previous.shift;
                let mode = [Gait::Walk, Gait::Sneak, Gait::Run, Gait::Walk][(tick / 27) % 4];
                mission.step_route(&mut route, mode, false, TICK);
                let motion = &mission.cat.rig;
                for (i, foot) in feet.into_iter().enumerate() {
                    let next = motion.foot(i, 0.0);
                    assert!(foot.ground.distance(next.ground) < 0.00001);
                    assert!((foot.lift - next.lift).abs() < 0.00001);
                    assert!(crate::cat::angle_delta(foot.heading, next.heading).abs() < 0.00001);
                    let c = cycles[i];
                    if let Some(swing) = c.swing
                        && c.phase + c.step < 1.0
                        && motion.active
                    {
                        let to = motion.cycles[i].swing.unwrap().to;
                        assert!(to.ground.distance(swing.to.ground - shift) < 0.00001);
                        assert_eq!(to.heading, swing.to.heading);
                        fixed_targets += 1;
                    }
                }
                for j in 0..=8 {
                    assert_chains(motion, j as f32 / 8.0);
                }
                if route.is_empty() {
                    break;
                }
            }
            assert!(route.is_empty());
            assert!(fixed_targets > 100);
        }
    }

    #[test]
    fn planted_feet_hold_across_body_sectors_in_both_directions() {
        for sign in [1.0, -1.0] {
            for gait in [Gait::Walk, Gait::Sneak, Gait::Run] {
                let (start, mut route) = walk_circle(sign);
                let mut mission = Mission::new(false);
                mission.player = start;
                mission.previous_player = start;
                let mut anchors = [None; 4];
                let mut sectors = BTreeSet::new();
                let mut crossings = 0;
                let mut previous_frame = None;
                for _ in 0..1000 {
                    let before = mission.player;
                    mission.step_route(&mut route, gait, false, TICK);
                    let movement = mission.player - before;
                    let rig = &mission.cat.rig;
                    if movement != Vec2::ZERO {
                        for i in 0..=8 {
                            let alpha = i as f32 / 8.0;
                            assert_chains(rig, alpha);
                            let pose = rig.pose(alpha);
                            let sector = body_index(
                                pose,
                                0.0,
                                stable_sector(pose.heading, rig.previous_sector),
                            ) / POSTURES;
                            sectors.insert(sector);
                            let changed = previous_frame.replace(sector).is_some_and(|last| {
                                if last == sector {
                                    return false;
                                }
                                let next = if sign > 0.0 {
                                    (last + 1) % DIRECTIONS
                                } else {
                                    (last + DIRECTIONS - 1) % DIRECTIONS
                                };
                                assert_eq!(
                                    sector, next,
                                    "{gait:?} direction {sign}: {last} → {sector}"
                                );
                                true
                            });
                            for (foot, anchor) in anchors.iter_mut().enumerate() {
                                let cycle = rig.cycles[foot];
                                let phase = (cycle.phase + cycle.step * alpha).fract();
                                let pad = rig.foot(foot, alpha);
                                let world = before + movement * alpha + pad.ground;
                                let duration = cycle.swing.map_or(1.0, |s| s.begin);
                                if phase < duration - 0.005 {
                                    if changed && anchor.is_some() {
                                        crossings += 1;
                                    }
                                    let (pinned, heading) =
                                        anchor.get_or_insert((world, pad.heading));
                                    assert!(
                                        crate::cat::angle_delta(*heading, pad.heading).abs()
                                            < 0.00001
                                    );
                                    let slip = pinned.distance(world) * PIXELS_PER_CELL;
                                    assert!(
                                        slip < 2.0,
                                        "{gait:?} direction {sign} foot {foot}: {slip:.2}px"
                                    );
                                } else {
                                    *anchor = None;
                                }
                            }
                        }
                    } else {
                        anchors.fill(None);
                        previous_frame = None;
                    }
                    if route.is_empty() {
                        break;
                    }
                }
                assert!(route.is_empty(), "{gait:?} direction {sign}");
                assert!(sectors.len() >= 16);
                assert!(crossings >= 10);
            }
        }
    }

    #[test]
    fn running_and_sneaking_select_postures_from_one_sheet() {
        for heading in [0.0, TAU / 8.0, TAU / 2.0, TAU - 0.001] {
            let frame = |standing, gait, phase| {
                body_index(
                    Pose {
                        heading,
                        standing,
                        gait,
                    },
                    phase,
                    stable_sector(heading, 0),
                )
            };
            assert_ne!(frame(0.0, 0.0, 0.0), frame(1.0, 0.0, 0.0));
            assert_ne!(frame(1.0, -1.0, 0.0), frame(1.0, 0.0, 0.0));
            assert_ne!(frame(1.0, 1.0, 0.0), frame(1.0, 1.0, 0.5));
        }
    }

    #[test]
    fn segments_register_both_joints_even_when_mirrored() {
        let start = Vec2::new(2.0, 3.0);
        for (animal, joints) in [
            (Animal::Cat, SEGMENT_JOINTS),
            (Animal::Dog, DOG_SEGMENT_JOINTS),
        ] {
            for (index, (a, b)) in joints.into_iter().enumerate() {
                for flip in [false, true] {
                    for axis in [Vec2::new(-0.2, -0.5), Vec2::new(0.02, 0.01)] {
                        let part = Part::animal_segment(
                            animal,
                            index as u32,
                            start,
                            start + axis,
                            -1,
                            flip,
                        );
                        let project = |pixel| {
                            let local = (pixel / TILE as f32 - Vec2::splat(0.5))
                                * part.size
                                * Vec2::new(if flip { -1.0 } else { 1.0 }, -1.0);
                            part.position + Vec2::from_angle(part.angle).rotate(local)
                        };
                        assert!(project(a).distance(start) < 0.00001);
                        assert!(project(b).distance(start + axis) < 0.00001);
                    }
                }
            }
        }
    }

    #[test]
    fn both_sheets_have_every_rendered_tile() {
        assert_atlas("cat", DIRECTIONS * POSTURES, BODY_SIZE, BODY_REGISTRATION);
    }

    #[test]
    fn dog_sheets_have_every_rendered_tile() {
        let registration = std::fs::read("resources/dog-rig-body.bin").unwrap();
        assert_atlas(
            "dog",
            DIRECTIONS * DOG_POSTURES,
            DOG_BODY_SIZE,
            &registration,
        );
    }

    fn assert_atlas(name: &str, body_count: u32, body_size: f32, registration: &[u8]) {
        assert_eq!(registration.len(), (body_count * 12) as usize);
        let body = image::open(format!("resources/{name}-rig-body.png"))
            .unwrap()
            .into_rgba8();
        let legs = image::open(format!("resources/{name}-rig-legs.png"))
            .unwrap()
            .into_rgba8();
        assert!(body.width() <= 4096 && body.height() <= 4096);
        assert_eq!(legs.dimensions(), (5 * TILE, TILE));
        assert!(
            (u64::from(body.width()) * u64::from(body.height())
                + u64::from(legs.width()) * u64::from(legs.height()))
                * 4
                <= 64 * 1024 * 1024
        );
        for (atlas, count, packed) in [(&body, body_count, true), (&legs, 5, false)] {
            for index in 0..count {
                let frame = if packed {
                    let (frame, offset, size) = registered_body(registration, body_size, index);
                    assert!((offset.abs() + size * 0.5).max_element() <= body_size * 0.5 + 0.00001);
                    frame
                } else {
                    tile(index, 5)
                };
                assert!(frame.x + frame.width <= atlas.width());
                assert!(frame.y + frame.height <= atlas.height());
                let mut occupied = 0;
                for y in 0..frame.height {
                    for x in 0..frame.width {
                        if atlas.get_pixel(frame.x + x, frame.y + y)[3] > 128 {
                            occupied += 1;
                            assert!(
                                x > 0 && y > 0 && x + 1 < frame.width && y + 1 < frame.height,
                                "clipped tile {index}"
                            );
                        }
                    }
                }
                assert!(occupied > 20, "empty tile {index}");
            }
        }
    }
}
