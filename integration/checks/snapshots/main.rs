use std::time::{Duration, Instant};

use game_engine::{SnapshotBuffer, Vec2};

#[test]
fn main() {
    let start = Instant::now();
    let tick = Duration::from_millis(50);
    let mut buffer = SnapshotBuffer::new(tick, tick * 2, 8);
    assert!(buffer.push(1, 100, start, Vec2::ZERO));
    // The second state arrives late, but its server tick still identifies its time.
    assert!(buffer.push(1, 102, start + tick * 3, Vec2::new(10.0, 0.0)));
    let pair = buffer.sample(start + tick * 4).expect("two states");
    let position = pair.previous.lerp(*pair.next, pair.blend);
    assert_eq!(position, Vec2::new(5.0, 0.0));

    // An epoch change retires every state from the previous world.
    assert!(buffer.push(2, 1, start + tick * 5, Vec2::Y));
    assert!(!buffer.push(1, 103, start + tick * 5, Vec2::X));
    assert_eq!(*buffer.sample(start + tick * 5).unwrap().next, Vec2::Y);
    println!("Interpolated x = {} and reset the old scene", position.x);
}
