use game_engine::{Quat, Transform, Vec3};

#[test]
fn main() {
    let transform = Transform {
        position: Vec3::new(4.0, 3.0, 0.0),
        rotation: Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
        scale: Vec3::splat(2.0),
    };
    let point = transform.matrix().transform_point3(Vec3::X);
    assert!(point.abs_diff_eq(Vec3::new(4.0, 5.0, 0.0), 0.0001));
    println!("Local (1, 0, 0) maps to world (4, 5, 0)");
}
