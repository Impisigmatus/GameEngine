use game_engine::{Collider2d, Entity, Physics2d, RigidBody2d, Transform, Vec2, World};
use std::time::Duration;

fn body(world: &mut World, position: Vec2, half: Vec2, mass: RigidBody2d) -> Entity {
    let entity = world.spawn();
    world
        .insert(
            entity,
            Transform {
                position: position.extend(0.0),
                ..Transform::default()
            },
        )
        .unwrap();
    world
        .insert(entity, Collider2d::new(half).unwrap())
        .unwrap();
    world.insert(entity, mass).unwrap();
    entity
}

#[test]
fn main() {
    let mut world = World::new();
    let floor = body(
        &mut world,
        Vec2::new(0.0, -0.25),
        Vec2::new(2.0, 0.25),
        RigidBody2d::static_body(),
    );
    let player = body(
        &mut world,
        Vec2::Y,
        Vec2::splat(0.2),
        RigidBody2d::dynamic(),
    );
    let physics = Physics2d::default();
    for _ in 0..120 {
        physics.step(&mut world, Duration::from_secs_f32(1.0 / 60.0));
    }
    let y = world.get::<Transform>(player).unwrap().position.y;
    assert!((y - 0.2).abs() < 1e-5);
    let hit = physics
        .raycast(&world, Vec2::new(1.0, 1.0), -Vec2::Y, 2.0)
        .unwrap();
    assert_eq!(hit.entity, floor);
    println!("Player rests on floor at y={y:.2}");
}
