use game_engine::{
    Aabb2, CharacterController2d, CharacterInput2d, CharacterState2d, CharacterTerrain2d, Vec2,
};

const HZ: u64 = 60;

#[test]
fn main() {
    let controller = CharacterController2d::default();
    let slope = [(Vec2::new(-1.0, -0.5), Vec2::ZERO)];
    let platform = Aabb2::new(Vec2::new(-0.2, -0.1), Vec2::new(0.9, 0.0)).unwrap();
    let ladder = [Aabb2::new(Vec2::new(0.2, -0.5), Vec2::new(0.5, 0.0)).unwrap()];
    let terrain = CharacterTerrain2d {
        slopes: &slope,
        platform_motion: Some((platform, 0.1)),
        ladders: &ladder,
        ..Default::default()
    };

    let mut walker = CharacterState2d {
        x: -0.5,
        y: controller.standing_half_height - 0.25,
        grounded: true,
        on_slope: true,
        ..Default::default()
    };
    for _ in 0..HZ {
        controller.step(
            &mut walker,
            CharacterInput2d {
                horizontal: 1,
                ..Default::default()
            },
            &terrain,
            HZ,
        );
        if walker.on_platform {
            break;
        }
    }
    assert!(walker.grounded && walker.on_platform);
    assert!((walker.y - controller.standing_half_height).abs() < 1e-6);
    println!("Slope to moving platform at tick {}", walker.scene_tick);

    walker.vx = 0.0;
    let before = walker.x;
    controller.step(&mut walker, CharacterInput2d::default(), &terrain, HZ);
    assert!(walker.x > before && walker.on_platform);
    println!("Platform carried the rider");

    let mut climber = CharacterState2d {
        x: 0.35,
        y: -0.42,
        ..Default::default()
    };
    for _ in 0..HZ {
        controller.step(
            &mut climber,
            CharacterInput2d {
                vertical: 1,
                ..Default::default()
            },
            &terrain,
            HZ,
        );
    }
    assert!(climber.climbing);
    assert!((climber.y - controller.standing_half_height).abs() < 1e-6);
    println!("Ladder reached platform from below");
}
