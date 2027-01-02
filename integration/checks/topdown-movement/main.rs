use game_engine::{Aabb2, Vec2, move_top_down};
use std::time::Duration;

#[test]
fn main() {
    let bounds = Aabb2::new(-Vec2::splat(2.0), Vec2::splat(2.0)).unwrap();
    let wall = Aabb2::new(Vec2::new(0.4, -1.0), Vec2::new(0.6, 1.0)).unwrap();
    let position = move_top_down(
        Vec2::ZERO,
        Vec2::splat(0.1),
        Vec2::ONE,
        1.0,
        Duration::from_secs(1),
        bounds,
        &[wall],
    );
    assert!((position.x - 0.3).abs() < 1e-6);
    assert!((position.y - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
    println!("Slide ends at {position}");
}
