use std::time::Duration;

use game_engine::{Schedule, Transform, Vec3, Velocity, World, movement_system};

#[test]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut world = World::new();
    let moving = world.spawn();
    world.insert(moving, Transform::default())?;
    world.insert(moving, Velocity(Vec3::new(2.0, 0.0, 0.0)))?;
    let stationary = world.spawn();
    world.insert(stationary, Transform::default())?;

    let mut schedule = Schedule::new();
    schedule.add_system(movement_system);
    // The movement system visits entities with both Transform and Velocity.
    schedule.run(&mut world, Duration::from_millis(500));

    assert_eq!(world.get::<Transform>(moving).unwrap().position, Vec3::X);
    assert_eq!(
        world.get::<Transform>(stationary).unwrap().position,
        Vec3::ZERO
    );
    println!("Only the entity with velocity moved");
    Ok(())
}
