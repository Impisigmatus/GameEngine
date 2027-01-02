use std::time::Duration;

use game_engine::{ActionTimeline, Easing, Tween};

#[test]
fn main() {
    let ms = Duration::from_millis;
    let mut timeline = ActionTimeline::sequence([
        ActionTimeline::delay(ms(100)),
        ActionTimeline::parallel([
            ActionTimeline::tween(
                "position",
                Tween::new(0.0_f32, 10.0, ms(200), Easing::EaseIn),
            ),
            ActionTimeline::tween("opacity", Tween::new(0.0, 1.0, ms(100), Easing::Linear)),
        ]),
        ActionTimeline::event("ready"),
    ]);

    let mut samples = Vec::new();
    let mut events = Vec::new();
    timeline.advance(
        ms(200),
        |tag, value| samples.push((*tag, value)),
        |tag| events.push(*tag),
    );
    assert_eq!(samples, [("position", 2.5), ("opacity", 1.0)]);
    assert!(events.is_empty());
    timeline.advance(
        ms(100),
        |tag, value| samples.push((*tag, value)),
        |tag| events.push(*tag),
    );
    assert_eq!(samples.last(), Some(&("position", 10.0)));
    assert_eq!(events, ["ready"]);
    assert!(timeline.finished());
    println!("The opacity completed first. Both tweens finished before the ready event.");
}
