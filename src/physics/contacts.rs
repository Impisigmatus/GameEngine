use std::{collections::BTreeSet, time::Duration};

use glam::DVec2;

use crate::{
    Aabb2, Collider2d, Entity, Mat4, Physics2d, RigidBody2d, Transform, Vec2, World,
    WorldTransform, world::scene::SceneParent,
};

use super::{
    physics_2d::{advance, enclosure},
    shapes::{CollisionFilter2d, Geometry, Sensor2d, ShapeCollider2d},
};

/// An overlap transition for one sensor. When two sensors overlap, each
/// participating sensor receives its own event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriggerEvent2d {
    Entered { sensor: Entity, other: Entity },
    Exited { sensor: Entity, other: Entity },
}

/// Opt-in fixed-step physics with shape colliders, filters, and sensors.
/// Keep one state per world, or reset the state when replacing the world.
#[derive(Default)]
pub struct PhysicsState2d {
    overlaps: BTreeSet<(Entity, Entity)>,
    events: Vec<TriggerEvent2d>,
}

impl PhysicsState2d {
    /// Integrate dynamic roots against static colliders, then compare sensor
    /// overlaps at the final positions. A zero timestep detects overlap changes
    /// without moving bodies. Sensors do not block and do not report crossings
    /// whose entry and exit both occurred between steps.
    ///
    /// Each body needs a transform and either a box or a shape collider. A
    /// ShapeCollider2d takes precedence over a Collider2d on the same entity.
    /// Colliders without a rigid body are stationary. Dynamic children and
    /// invalid shapes are skipped. Dynamic roots use world XY for velocity,
    /// acceleration, and gravity. Their own attached colliders do not block or
    /// trigger them. Other attached colliders use the start-of-step geometry
    /// for blocking and the final composed geometry for sensor overlaps.
    ///
    /// Scene composition must have been published by SceneInstance. Update
    /// scene transforms again before rendering post-physics positions. Events
    /// are sorted by sensor and counterpart. Removing either participant emits
    /// an exit on the next step.
    pub fn step(
        &mut self,
        physics: &Physics2d,
        world: &mut World,
        dt: Duration,
    ) -> &[TriggerEvent2d] {
        let fixtures = fixtures(world);
        if !dt.is_zero() {
            integrate(physics, world, &fixtures, dt.as_secs_f32());
        }
        let snapshots;
        let fixtures = if dt.is_zero() {
            &fixtures
        } else {
            snapshots = self::fixtures(world);
            &snapshots
        };
        let mut current = BTreeSet::new();
        for (index, first) in fixtures.iter().enumerate() {
            for second in &fixtures[index + 1..] {
                if (first.sensor || second.sensor)
                    && first.can_contact(second)
                    && first.overlaps(second)
                {
                    if first.sensor {
                        current.insert((first.entity, second.entity));
                    }
                    if second.sensor {
                        current.insert((second.entity, first.entity));
                    }
                }
            }
        }
        self.events.clear();
        for &(sensor, other) in current.symmetric_difference(&self.overlaps) {
            self.events.push(if current.contains(&(sensor, other)) {
                TriggerEvent2d::Entered { sensor, other }
            } else {
                TriggerEvent2d::Exited { sensor, other }
            });
        }
        self.overlaps = current;
        &self.events
    }
}

enum Collider {
    Box(Aabb2, Vec2),
    Shape(Geometry),
}

impl Collider {
    fn geometry(&self) -> Geometry {
        match self {
            Self::Box(bounds, _) => Geometry::from_bounds(*bounds),
            Self::Shape(geometry) => geometry.clone(),
        }
    }
}

struct Fixture {
    entity: Entity,
    collider: Collider,
    body: RigidBody2d,
    sensor: bool,
    filter: CollisionFilter2d,
    moving_root: Option<Entity>,
}

impl Fixture {
    fn can_contact(&self, other: &Self) -> bool {
        (self.moving_root.is_none() || self.moving_root != other.moving_root)
            && self.filter.allows(other.filter)
    }

    fn overlaps(&self, other: &Self) -> bool {
        match (&self.collider, &other.collider) {
            (Collider::Box(a, _), Collider::Box(b, _)) => a.overlaps(*b),
            (Collider::Box(bounds, _), Collider::Shape(shape))
            | (Collider::Shape(shape), Collider::Box(bounds, _)) => {
                shape.overlaps(&Geometry::from_bounds(*bounds))
            }
            (Collider::Shape(a), Collider::Shape(b)) => a.overlaps(b),
        }
    }
}

fn fixtures(world: &World) -> Vec<Fixture> {
    let entities = world
        .query::<ShapeCollider2d>()
        .map(|(entity, _)| entity)
        .chain(world.query::<Collider2d>().filter_map(|(entity, _)| {
            world
                .get::<ShapeCollider2d>(entity)
                .is_none()
                .then_some(entity)
        }));
    let mut result: Vec<_> = entities
        .filter_map(|entity| {
            let transform = world.get::<Transform>(entity)?;
            let body = world
                .get::<RigidBody2d>(entity)
                .copied()
                .unwrap_or_else(RigidBody2d::static_body);
            let parent = scene_parent(world, entity);
            if body.dynamic && parent.is_some() {
                return None;
            }
            let (matrix, moving_root) = if body.dynamic {
                (transform.matrix(), Some(entity))
            } else {
                scene_geometry(world, entity, transform, parent)
            };
            let collider = if let Some(collider) = world.get::<ShapeCollider2d>(entity) {
                Collider::Shape(collider.geometry(matrix)?)
            } else {
                let box_collider = *world.get::<Collider2d>(entity)?;
                let half = box_collider.half_extents * transform.scale.truncate().abs();
                let bounds = if !body.dynamic
                    && (parent.is_some() || world.get::<WorldTransform>(entity).is_some())
                {
                    enclosure(box_collider, matrix)?
                } else {
                    box_collider.bounds(transform)?
                };
                Collider::Box(bounds, half)
            };
            Some(Fixture {
                entity,
                collider,
                body,
                sensor: world.get::<Sensor2d>(entity).is_some(),
                filter: world
                    .get::<CollisionFilter2d>(entity)
                    .copied()
                    .unwrap_or_default(),
                moving_root,
            })
        })
        .collect();
    result.sort_unstable_by_key(|fixture| fixture.entity);
    result
}

fn scene_parent(world: &World, entity: Entity) -> Option<Entity> {
    let parent = world.get::<SceneParent>(entity)?.0;
    world.get::<Transform>(parent)?;
    Some(parent)
}

fn scene_geometry(
    world: &World,
    entity: Entity,
    local: &Transform,
    parent: Option<Entity>,
) -> (Mat4, Option<Entity>) {
    if parent.is_none() {
        let matrix = world
            .get::<WorldTransform>(entity)
            .map_or_else(|| local.matrix(), |world| world.0);
        return (matrix, None);
    }
    let mut ancestors = Vec::new();
    let mut cursor = parent;
    let mut moving_root = None;
    while let Some(ancestor) = cursor {
        let transform = world.get::<Transform>(ancestor).expect("live parent");
        ancestors.push(transform.matrix());
        cursor = scene_parent(world, ancestor);
        if cursor.is_none()
            && world
                .get::<RigidBody2d>(ancestor)
                .is_some_and(|body| body.dynamic)
        {
            moving_root = Some(ancestor);
        }
    }
    let composed = ancestors
        .into_iter()
        .rev()
        .reduce(|first, second| first * second)
        .map_or_else(|| local.matrix(), |matrix| matrix * local.matrix());
    (composed, moving_root)
}

fn integrate(physics: &Physics2d, world: &mut World, fixtures: &[Fixture], dt: f32) {
    for moving in fixtures.iter().filter(|fixture| fixture.body.dynamic) {
        let start = world
            .get::<Transform>(moving.entity)
            .expect("dynamic body has transform")
            .position
            .truncate();
        let velocity = moving.body.velocity + (moving.body.acceleration + physics.gravity) * dt;
        if !velocity.is_finite() || !(velocity * dt).is_finite() {
            continue;
        }
        let stationary: Vec<_> = fixtures
            .iter()
            .filter(|fixture| {
                !moving.sensor
                    && !fixture.sensor
                    && !fixture.body.dynamic
                    && moving.can_contact(fixture)
            })
            .collect();
        let result = if let Collider::Box(_, half) = moving.collider
            && stationary
                .iter()
                .all(|fixture| matches!(fixture.collider, Collider::Box(..)))
        {
            let boxes: Vec<_> = stationary
                .iter()
                .filter_map(|fixture| match fixture.collider {
                    Collider::Box(bounds, _) => Some((fixture.entity, bounds)),
                    Collider::Shape(_) => None,
                })
                .collect();
            advance(start, half, velocity, dt, &boxes)
        } else {
            let shapes: Vec<_> = stationary
                .iter()
                .map(|fixture| fixture.collider.geometry())
                .collect();
            advance_shape(start, velocity, dt, moving.collider.geometry(), &shapes)
        };
        if let Some((position, velocity)) = result {
            let transform = world
                .get_mut::<Transform>(moving.entity)
                .expect("live dynamic body");
            transform.position = position.extend(transform.position.z);
            world
                .get_mut::<RigidBody2d>(moving.entity)
                .expect("live dynamic body")
                .velocity = velocity;
        }
    }
}

fn advance_shape(
    start: Vec2,
    velocity: Vec2,
    dt: f32,
    mut moving: Geometry,
    stationary: &[Geometry],
) -> Option<(Vec2, Vec2)> {
    let mut remaining = f64::from(dt);
    let mut velocity = velocity.as_dvec2();
    let mut offset = DVec2::ZERO;
    // A few contacts suffice for ordinary sliding or initial penetration.
    // Leave the body at the last resolved position when cornered.
    for _ in 0..8 {
        let delta = velocity * remaining;
        let hit = stationary
            .iter()
            .filter_map(|shape| moving.cast(delta, shape))
            .min_by(|a, b| {
                a.fraction
                    .total_cmp(&b.fraction)
                    .then(a.depth.total_cmp(&b.depth))
            });
        let Some(hit) = hit else {
            offset += delta;
            moving.translate(delta);
            break;
        };
        let inward_speed = velocity.dot(hit.normal);
        let separation = 1e-8 * delta.length().max(hit.depth).min(1.0);
        let motion = delta * hit.fraction + hit.normal * (hit.depth + separation);
        offset += motion;
        moving.translate(motion);
        velocity -= hit.normal * inward_speed.min(0.0);
        remaining *= 1.0 - hit.fraction;
    }
    moving.bounds()?;
    let position = (start.as_dvec2() + offset).as_vec2();
    let velocity = velocity.as_vec2();
    (position.is_finite() && velocity.is_finite()).then_some((position, velocity))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Quat, SceneDocument, Shape2d, Vec3};

    fn add_circle(world: &mut World, at: Vec2, radius: f32) -> Entity {
        let entity = world.spawn();
        world
            .insert(
                entity,
                Transform {
                    position: at.extend(0.0),
                    ..Transform::default()
                },
            )
            .unwrap();
        world
            .insert(
                entity,
                ShapeCollider2d::new(Shape2d::circle(radius).unwrap()),
            )
            .unwrap();
        entity
    }

    #[test]
    fn filtered_triggers_emit_deterministic_transitions_and_departures() {
        let mut physics = PhysicsState2d::default();
        let mut world = World::new();
        let sensor = add_circle(&mut world, Vec2::ZERO, 1.0);
        let first = add_circle(&mut world, Vec2::ZERO, 0.3);
        let second = add_circle(&mut world, Vec2::X, 0.3);
        world.insert(sensor, Sensor2d).unwrap();
        world
            .insert(sensor, CollisionFilter2d { layer: 1, mask: 2 })
            .unwrap();
        world
            .insert(first, CollisionFilter2d { layer: 2, mask: 1 })
            .unwrap();

        let config = Physics2d::default();
        assert_eq!(
            physics.step(&config, &mut world, Duration::ZERO),
            [TriggerEvent2d::Entered {
                sensor,
                other: first
            }]
        );
        assert!(physics.step(&config, &mut world, Duration::ZERO).is_empty());
        assert!(world.despawn(first));
        world
            .insert(second, CollisionFilter2d { layer: 2, mask: 1 })
            .unwrap();
        assert_eq!(
            physics.step(&config, &mut world, Duration::ZERO),
            [
                TriggerEvent2d::Exited {
                    sensor,
                    other: first
                },
                TriggerEvent2d::Entered {
                    sensor,
                    other: second
                },
            ]
        );
    }

    #[test]
    fn fast_circle_hits_convex_floor_while_sensors_do_not_block() {
        let mut physics = PhysicsState2d::default();
        let config = Physics2d {
            gravity: Vec2::ZERO,
        };
        let mut world = World::new();
        let trigger = add_circle(&mut world, Vec2::ZERO, 3.0);
        world.insert(trigger, Sensor2d).unwrap();
        let circle = add_circle(&mut world, Vec2::new(0.0, 4.0), 0.25);
        let mut body = RigidBody2d::dynamic();
        body.velocity = Vec2::new(1.0, -100.0);
        world.insert(circle, body).unwrap();
        let floor = world.spawn();
        world.insert(floor, Transform::default()).unwrap();
        let outline = [
            Vec2::new(-10.0, -0.02),
            Vec2::new(10.0, -0.02),
            Vec2::new(10.0, 0.0),
            Vec2::new(-10.0, 0.0),
        ];
        world
            .insert(
                floor,
                ShapeCollider2d::new(Shape2d::convex_polygon(&outline).unwrap()),
            )
            .unwrap();

        let events = physics.step(&config, &mut world, Duration::from_millis(100));
        assert!(events.contains(&TriggerEvent2d::Entered {
            sensor: trigger,
            other: circle
        }));
        let position = world.get::<Transform>(circle).unwrap().position.truncate();
        assert!(
            position.abs_diff_eq(Vec2::new(0.1, 0.25), 1e-5),
            "{position:?}"
        );
        assert_eq!(world.get::<RigidBody2d>(circle).unwrap().velocity, Vec2::X);
    }

    #[test]
    fn hierarchy_skips_dynamic_children_and_updates_attached_sensor_after_motion() {
        let scene = SceneDocument::<u8>::from_json(
            br#"{"version":1,"nodes":[
                {"id":"root","data":0},
                {"id":"child","parent":"root","local":{"position":[1,0,0]},"data":1},
                {"id":"sensor","parent":"root","local":{"position":[2,0,0]},"data":2}
            ]}"#,
        )
        .unwrap();
        let (mut world, instance) = scene
            .instantiate(|components, &kind| {
                components
                    .insert(ShapeCollider2d::new(Shape2d::circle(0.25).unwrap()))
                    .unwrap();
                if kind < 2 {
                    let mut body = RigidBody2d::dynamic();
                    body.velocity = Vec2::X;
                    components.insert(body).unwrap();
                } else {
                    components.insert(Sensor2d).unwrap();
                }
            })
            .unwrap();
        let root = instance.entity("root").unwrap();
        let child = instance.entity("child").unwrap();
        let sensor = instance.entity("sensor").unwrap();
        let target = add_circle(&mut world, Vec2::Y * 3.0, 0.25);
        world.get_mut::<Transform>(root).unwrap().rotation =
            Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        world.get_mut::<RigidBody2d>(root).unwrap().velocity = Vec2::Y;
        instance.update_transforms(&mut world).unwrap();

        assert_eq!(
            PhysicsState2d::default().step(
                &Physics2d {
                    gravity: Vec2::ZERO
                },
                &mut world,
                Duration::from_secs(1),
            ),
            [TriggerEvent2d::Entered {
                sensor,
                other: target
            }]
        );
        assert_eq!(world.get::<Transform>(root).unwrap().position, Vec3::Y);
        assert_eq!(world.get::<Transform>(child).unwrap().position, Vec3::X);
    }
}
