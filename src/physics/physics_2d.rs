use std::time::Duration;

use crate::{Entity, Mat4, Transform, Vec2, World, WorldTransform};

/// An axis-aligned rectangle in world coordinates with positive area.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb2 {
    min: Vec2,
    max: Vec2,
}

impl Aabb2 {
    pub fn new(min: Vec2, max: Vec2) -> Option<Self> {
        (min.is_finite() && max.is_finite() && min.cmplt(max).all()).then_some(Self { min, max })
    }

    pub fn min(self) -> Vec2 {
        self.min
    }

    pub fn max(self) -> Vec2 {
        self.max
    }

    /// Returns true for overlap with positive area. Touching edges do not overlap.
    pub fn overlaps(self, other: Self) -> bool {
        self.min.cmplt(other.max).all() && self.max.cmpgt(other.min).all()
    }
}

/// A centered box with positive local half-extents.
#[derive(Clone, Copy, Debug)]
pub struct Collider2d {
    pub(super) half_extents: Vec2,
}

impl Collider2d {
    pub fn new(half_extents: Vec2) -> Option<Self> {
        (half_extents.is_finite() && half_extents.cmpgt(Vec2::ZERO).all())
            .then_some(Self { half_extents })
    }

    /// Bounds for a local transform. Rotation is ignored.
    pub fn bounds(self, transform: &Transform) -> Option<Aabb2> {
        Self::bounds_at(
            transform.position.truncate(),
            self.half_extents * transform.scale.truncate().abs(),
        )
    }

    fn bounds_at(center: Vec2, half_extents: Vec2) -> Option<Aabb2> {
        Aabb2::new(center - half_extents, center + half_extents)
    }
}

/// A static or dynamic body with linear velocity and acceleration.
#[derive(Clone, Copy, Debug)]
pub struct RigidBody2d {
    pub(super) dynamic: bool,
    pub velocity: Vec2,
    pub acceleration: Vec2,
}

impl RigidBody2d {
    pub fn static_body() -> Self {
        Self {
            dynamic: false,
            velocity: Vec2::ZERO,
            acceleration: Vec2::ZERO,
        }
    }

    pub fn dynamic() -> Self {
        Self {
            dynamic: true,
            ..Self::static_body()
        }
    }
}

/// The closest collider intersected by a ray.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayHit2d {
    pub entity: Entity,
    pub point: Vec2,
    /// Zero if the ray starts inside or on the collider.
    pub normal: Vec2,
    pub distance: f32,
}

/// Fixed-step box physics. Dynamic bodies collide only with static bodies.
/// There is no friction, bounce, or angular simulation.
#[derive(Clone, Copy, Debug)]
pub struct Physics2d {
    pub gravity: Vec2,
}

impl Default for Physics2d {
    fn default() -> Self {
        Self {
            gravity: Vec2::new(0.0, -9.81),
        }
    }
}

impl Physics2d {
    /// Integrate one step. Entities need a transform, collider, and rigid body.
    /// Invalid or degenerate body geometry is skipped.
    /// Static scene bodies use the axis-aligned enclosure of their composed
    /// transform. Publish scene transforms before stepping. Dynamic bodies use
    /// their local transform and should be simulated in world space.
    pub fn step(&self, world: &mut World, dt: Duration) {
        if dt.is_zero() {
            return;
        }

        let mut statics = Vec::new();
        let mut dynamics = Vec::new();
        for (entity, body) in world.query::<RigidBody2d>() {
            let (Some(transform), Some(collider)) = (
                world.get::<Transform>(entity),
                world.get::<Collider2d>(entity),
            ) else {
                continue;
            };
            if body.dynamic {
                if collider.bounds(transform).is_some() {
                    dynamics.push((entity, *body, *transform, *collider));
                }
            } else if let Some(bounds) = static_bounds(world, entity, *collider, transform) {
                statics.push((entity, bounds));
            }
        }
        statics.sort_unstable_by_key(|&(entity, _)| entity);
        dynamics.sort_unstable_by_key(|&(entity, ..)| entity);

        for (entity, body, transform, collider) in dynamics {
            let dt = dt.as_secs_f32();
            let velocity = body.velocity + (body.acceleration + self.gravity) * dt;
            let position = transform.position.truncate();
            let half = collider.half_extents * transform.scale.truncate().abs();
            let Some((position, velocity)) = advance(position, half, velocity, dt, &statics) else {
                continue;
            };
            let transform = world
                .get_mut::<Transform>(entity)
                .expect("body still exists");
            transform.position = position.extend(transform.position.z);
            world
                .get_mut::<RigidBody2d>(entity)
                .expect("body still exists")
                .velocity = velocity;
        }
    }

    /// Cast a ray in world units against all valid colliders, including those
    /// with no rigid body. Distance is independent of direction magnitude.
    /// Static and collider-only scene entities use their published world
    /// transforms. Dynamic bodies use the same local bounds as the simulation.
    pub fn raycast(
        &self,
        world: &World,
        origin: Vec2,
        direction: Vec2,
        max_distance: f32,
    ) -> Option<RayHit2d> {
        if !origin.is_finite()
            || !direction.is_finite()
            || !max_distance.is_finite()
            || max_distance < 0.0
        {
            return None;
        }
        let magnitude = direction.abs().max_element();
        if magnitude == 0.0 {
            return None;
        }
        let direction = (direction / magnitude).normalize();
        world
            .query::<Collider2d>()
            .filter_map(|(entity, collider)| {
                let transform = world.get::<Transform>(entity)?;
                let bounds = if world
                    .get::<RigidBody2d>(entity)
                    .is_some_and(|body| body.dynamic)
                {
                    collider.bounds(transform)?
                } else {
                    static_bounds(world, entity, *collider, transform)?
                };
                let (distance, normal) = intersect_ray(bounds, origin, direction, max_distance)?;
                let point = origin + direction * distance;
                point.is_finite().then_some(RayHit2d {
                    entity,
                    point,
                    normal,
                    distance,
                })
            })
            .min_by(|a, b| {
                a.distance
                    .total_cmp(&b.distance)
                    .then(a.entity.cmp(&b.entity))
            })
    }
}

fn static_bounds(
    world: &World,
    entity: Entity,
    collider: Collider2d,
    transform: &Transform,
) -> Option<Aabb2> {
    let Some(WorldTransform(matrix)) = world.get::<WorldTransform>(entity) else {
        return collider.bounds(transform);
    };
    enclosure(collider, *matrix)
}

pub(super) fn enclosure(collider: Collider2d, matrix: Mat4) -> Option<Aabb2> {
    let mut min = Vec2::splat(f32::INFINITY);
    let mut max = Vec2::splat(f32::NEG_INFINITY);
    for sign in [
        Vec2::ONE,
        -Vec2::ONE,
        Vec2::new(1.0, -1.0),
        Vec2::new(-1.0, 1.0),
    ] {
        let corner = matrix
            .transform_point3((collider.half_extents * sign).extend(0.0))
            .truncate();
        if !corner.is_finite() {
            return None;
        }
        min = min.min(corner);
        max = max.max(corner);
    }
    Aabb2::new(min, max)
}

pub(super) fn advance(
    mut position: Vec2,
    half: Vec2,
    mut velocity: Vec2,
    dt: f32,
    statics: &[(Entity, Aabb2)],
) -> Option<(Vec2, Vec2)> {
    if !velocity.is_finite() || !(velocity * dt).is_finite() {
        return None;
    }
    // A few minimum translations resolve ordinary initial overlap. Wedged bodies
    // are left at the resulting position instead of looping indefinitely.
    for _ in 0..8 {
        let bounds = Collider2d::bounds_at(position, half)?;
        let correction = statics
            .iter()
            .filter(|(_, other)| bounds.overlaps(*other))
            .flat_map(|(_, other)| {
                let low = other.min - bounds.max;
                let high = other.max - bounds.min;
                [
                    (0, low.x, other.min.x),
                    (0, high.x, other.max.x),
                    (1, low.y, other.min.y),
                    (1, high.y, other.max.y),
                ]
            })
            .min_by(|a, b| a.1.abs().total_cmp(&b.1.abs()));
        let Some((axis, change, edge)) = correction else {
            break;
        };
        position[axis] = contact_center(edge, half[axis], change.is_sign_positive());
        if velocity[axis].is_sign_positive() != change.is_sign_positive() {
            velocity[axis] = 0.0;
        }
    }

    for axis in 0..2 {
        let bounds = Collider2d::bounds_at(position, half)?;
        let cross = 1 - axis;
        let desired = velocity[axis] * dt;
        let mut allowed = desired;
        let mut contact = None;
        for (_, wall) in statics {
            if bounds.min[cross] >= wall.max[cross] || bounds.max[cross] <= wall.min[cross] {
                continue;
            }
            if desired > 0.0 && bounds.max[axis] <= wall.min[axis] {
                let gap = wall.min[axis] - bounds.max[axis];
                if gap <= allowed {
                    allowed = gap;
                    contact = Some(wall.min[axis]);
                }
            } else if desired < 0.0 && bounds.min[axis] >= wall.max[axis] {
                let gap = wall.max[axis] - bounds.min[axis];
                if gap >= allowed {
                    allowed = gap;
                    contact = Some(wall.max[axis]);
                }
            }
        }
        if let Some(edge) = contact {
            position[axis] = contact_center(edge, half[axis], desired < 0.0);
            velocity[axis] = 0.0;
        } else {
            position[axis] += desired;
        }
    }
    Collider2d::bounds_at(position, half)?;
    Some((position, velocity))
}

// Round the center outward so an exactly touching body does not gain a tiny
// overlap that can block sliding along the next box on a tiled surface.
fn contact_center(edge: f32, half: f32, above: bool) -> f32 {
    let edge = f64::from(edge);
    let half = f64::from(half);
    let exact = if above { edge + half } else { edge - half };
    let rounded = exact as f32;
    if above && f64::from(rounded) < exact {
        rounded.next_up()
    } else if !above && f64::from(rounded) > exact {
        rounded.next_down()
    } else {
        rounded
    }
}

fn intersect_ray(
    bounds: Aabb2,
    origin: Vec2,
    direction: Vec2,
    max_distance: f32,
) -> Option<(f32, Vec2)> {
    let mut entry = 0.0;
    let mut exit = max_distance;
    let mut normal = Vec2::ZERO;
    for axis in 0..2 {
        if direction[axis] == 0.0 {
            if origin[axis] < bounds.min[axis] || origin[axis] > bounds.max[axis] {
                return None;
            }
            continue;
        }
        let a = (bounds.min[axis] - origin[axis]) / direction[axis];
        let b = (bounds.max[axis] - origin[axis]) / direction[axis];
        let near = a.min(b);
        if near > entry {
            entry = near;
            normal = Vec2::ZERO;
            normal[axis] = -direction[axis].signum();
        }
        exit = exit.min(a.max(b));
        if entry > exit {
            return None;
        }
    }
    Some((entry, normal))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Quat, Vec3};

    fn spawn(world: &mut World, center: Vec2, half: Vec2, body: RigidBody2d) -> Entity {
        let entity = world.spawn();
        world
            .insert(
                entity,
                Transform {
                    position: center.extend(0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(entity, Collider2d::new(half).unwrap())
            .unwrap();
        world.insert(entity, body).unwrap();
        entity
    }

    fn assert_near(actual: Vec2, expected: Vec2) {
        assert!(
            actual.abs_diff_eq(expected, 0.00001),
            "{actual:?} != {expected:?}"
        );
    }

    #[test]
    fn scaled_box_uses_absolute_xy_scale_and_ignores_rotation() {
        let collider = Collider2d::new(Vec2::new(1.0, 0.5)).unwrap();
        let bounds = collider
            .bounds(&Transform {
                position: Vec3::new(3.0, 4.0, 8.0),
                scale: Vec3::new(-2.0, 4.0, 1.0),
                rotation: Quat::from_rotation_z(1.0),
            })
            .unwrap();
        assert_eq!(bounds.min(), Vec2::new(1.0, 2.0));
        assert_eq!(bounds.max(), Vec2::new(5.0, 6.0));
        assert!(Aabb2::new(Vec2::ZERO, Vec2::Y).is_none());
        assert!(Collider2d::new(Vec2::NAN).is_none());
        assert!(!bounds.overlaps(Aabb2::new(Vec2::new(5.0, 2.0), Vec2::new(6.0, 3.0)).unwrap()));
    }

    #[test]
    fn static_child_uses_composed_bounds_for_rays_and_collisions() {
        let scene = crate::SceneDocument::<bool>::from_json(
            br#"{"version":1,"nodes":[
                {"id":"root","local":{"position":[4,-1,0],"scale":[2,3,1]},"data":false},
                {"id":"floor","parent":"root","local":{"position":[1,0,0]},"data":true}
            ]}"#,
        )
        .unwrap();
        let (mut world, instance) = scene
            .instantiate(|components, &floor| {
                if floor {
                    components.insert(RigidBody2d::static_body()).unwrap();
                    components
                        .insert(Collider2d::new(Vec2::new(0.5, 0.25)).unwrap())
                        .unwrap();
                }
            })
            .unwrap();
        let origin = Vec2::new(6.75, 2.0);
        let physics = Physics2d::default();
        let hit = physics.raycast(&world, origin, -Vec2::Y, 8.0).unwrap();
        assert_eq!(Some(hit.entity), instance.entity("floor"));
        assert_near(hit.point, Vec2::new(origin.x, -0.25));
        assert!(physics.raycast(&world, Vec2::Y, -Vec2::Y, 8.0).is_none());

        let id = spawn(
            &mut world,
            origin,
            Vec2::splat(0.25),
            RigidBody2d::dynamic(),
        );
        physics.step(&mut world, Duration::from_secs(1));
        assert_near(
            world.get::<Transform>(id).unwrap().position.truncate(),
            Vec2::new(origin.x, 0.0),
        );
        assert_eq!(world.get::<RigidBody2d>(id).unwrap().velocity, Vec2::ZERO);
    }

    #[test]
    fn fixed_step_integrates_acceleration_and_gravity_before_position() {
        let mut world = World::new();
        let mut body = RigidBody2d::dynamic();
        body.acceleration = Vec2::new(4.0, 1.0);
        let id = spawn(&mut world, Vec2::ZERO, Vec2::ONE, body);
        let physics = Physics2d {
            gravity: Vec2::new(0.0, -5.0),
        };
        physics.step(&mut world, Duration::from_millis(250));
        assert_near(
            world.get::<RigidBody2d>(id).unwrap().velocity,
            Vec2::new(1.0, -1.0),
        );
        assert_near(
            world.get::<Transform>(id).unwrap().position.truncate(),
            Vec2::new(0.25, -0.25),
        );
        physics.step(&mut world, Duration::ZERO);
        assert_near(
            world.get::<Transform>(id).unwrap().position.truncate(),
            Vec2::new(0.25, -0.25),
        );
    }

    #[test]
    fn fast_box_stops_at_thin_floor_and_keeps_sideways_velocity() {
        let mut world = World::new();
        spawn(
            &mut world,
            Vec2::ZERO,
            Vec2::new(10.0, 0.02),
            RigidBody2d::static_body(),
        );
        let mut body = RigidBody2d::dynamic();
        body.velocity = Vec2::new(2.0, -100.0);
        let id = spawn(&mut world, Vec2::new(0.0, 2.0), Vec2::splat(0.2), body);
        let physics = Physics2d::default();
        physics.step(&mut world, Duration::from_millis(100));
        assert_near(
            world.get::<Transform>(id).unwrap().position.truncate(),
            Vec2::new(0.2, 0.22),
        );
        assert_eq!(
            world.get::<RigidBody2d>(id).unwrap().velocity,
            Vec2::new(2.0, 0.0)
        );
        for _ in 0..10 {
            physics.step(&mut world, Duration::from_millis(100));
        }
        assert_near(
            world.get::<Transform>(id).unwrap().position.truncate(),
            Vec2::new(2.2, 0.22),
        );
    }

    #[test]
    fn rounding_at_floor_contact_does_not_block_motion_across_a_seam() {
        let mut world = World::new();
        for x in [0.0, 2.0] {
            spawn(
                &mut world,
                Vec2::new(x, 0.0),
                Vec2::new(1.0, 0.02),
                RigidBody2d::static_body(),
            );
        }
        let mut body = RigidBody2d::dynamic();
        body.velocity = Vec2::X;
        let id = spawn(&mut world, Vec2::new(0.75, 0.22), Vec2::splat(0.2), body);
        let physics = Physics2d::default();
        for _ in 0..5 {
            physics.step(&mut world, Duration::from_millis(100));
        }
        assert_near(
            world.get::<Transform>(id).unwrap().position.truncate(),
            Vec2::new(1.25, 0.22),
        );
        assert_eq!(world.get::<RigidBody2d>(id).unwrap().velocity, Vec2::X);
    }

    #[test]
    fn walls_stop_horizontal_motion_and_initial_overlap_is_separated() {
        let mut world = World::new();
        let wall = spawn(
            &mut world,
            Vec2::ZERO,
            Vec2::new(0.1, 4.0),
            RigidBody2d::static_body(),
        );
        let mut body = RigidBody2d::dynamic();
        body.velocity = Vec2::new(-30.0, 1.0);
        let id = spawn(&mut world, Vec2::new(2.0, 0.0), Vec2::splat(0.25), body);
        let physics = Physics2d {
            gravity: Vec2::ZERO,
        };
        physics.step(&mut world, Duration::from_secs(1));
        assert_near(
            world.get::<Transform>(id).unwrap().position.truncate(),
            Vec2::new(0.35, 1.0),
        );
        assert_eq!(world.get::<RigidBody2d>(id).unwrap().velocity, Vec2::Y);
        world.get_mut::<Transform>(id).unwrap().position.x = 0.2;
        physics.step(&mut world, Duration::from_secs(1));
        assert_near(
            world.get::<Transform>(id).unwrap().position.truncate(),
            Vec2::new(0.35, 2.0),
        );
        let bounds = |id| {
            world
                .get::<Collider2d>(id)
                .unwrap()
                .bounds(world.get::<Transform>(id).unwrap())
                .unwrap()
        };
        assert!(bounds(id).min().x >= bounds(wall).max().x - 0.00001);
    }

    #[test]
    fn raycast_prefers_nearest_then_entity_and_handles_inside_parallel_and_invalid() {
        let mut world = World::new();
        spawn(
            &mut world,
            Vec2::new(8.0, 0.0),
            Vec2::ONE,
            RigidBody2d::static_body(),
        );
        let first = spawn(
            &mut world,
            Vec2::new(3.0, 0.0),
            Vec2::ONE,
            RigidBody2d::static_body(),
        );
        spawn(
            &mut world,
            Vec2::new(3.0, 0.0),
            Vec2::ONE,
            RigidBody2d::dynamic(),
        );
        let physics = Physics2d::default();
        let hit = physics
            .raycast(&world, Vec2::ZERO, Vec2::X * 100.0, 2.0)
            .unwrap();
        assert_eq!(hit.entity, first);
        assert_eq!(hit.normal, Vec2::NEG_X);
        assert_eq!(hit.distance, 2.0);
        assert_eq!(hit.point, Vec2::new(2.0, 0.0));
        let inside = physics
            .raycast(&world, Vec2::new(3.0, 0.0), Vec2::Y, 0.0)
            .unwrap();
        assert_eq!(inside.distance, 0.0);
        assert_eq!(inside.normal, Vec2::ZERO);
        assert!(
            physics
                .raycast(&world, Vec2::Y * 2.0, Vec2::X, 20.0)
                .is_none()
        );
        assert!(
            physics
                .raycast(&world, Vec2::ZERO, Vec2::ZERO, 20.0)
                .is_none()
        );
        assert!(
            physics
                .raycast(&world, Vec2::ZERO, Vec2::NAN, 20.0)
                .is_none()
        );
        assert!(physics.raycast(&world, Vec2::ZERO, Vec2::X, -1.0).is_none());
        assert!(physics.raycast(&world, Vec2::ZERO, Vec2::X, 1.9).is_none());
    }
}
