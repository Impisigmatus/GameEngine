use game_engine::{Aabb2, Camera2d, PhysicalSize, Vec2};
use std::time::Duration;

#[test]
fn main() {
    let mut camera = Camera2d::default();
    let bounds = Aabb2::new(-Vec2::splat(2.0), Vec2::splat(2.0)).unwrap();
    let viewport = PhysicalSize::new(800, 600);
    let elapsed = Duration::from_secs(1);
    camera.update(Vec2::ZERO, Some(bounds), viewport, elapsed);
    let initial = camera.projection().height;
    camera.zoom(0.5);
    camera.update(Vec2::splat(20.0), Some(bounds), viewport, elapsed);
    let projection = camera.projection();
    assert!(projection.position.x > 0.0 && projection.position.x < bounds.max().x);
    assert_ne!(projection.height, initial);
    println!(
        "Camera center: {}, half height: {}",
        projection.position, projection.height
    );
}
