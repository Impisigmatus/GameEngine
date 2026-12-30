#[path = "../support/embedded_assets.rs"]
mod embedded_assets;

#[path = "../sprites-atlas/window.rs"]
mod window;

use game_engine::{
    AnimationClip, AnimationEvent, AnimationPlayback, AnimationStateMachine, Animator, AssetStore,
    Camera2d, InputButton, KeyCode, Sprite, SpriteFrame, TextRun, Transform, Vec2, World,
};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
enum State {
    Idle,
    Burst,
}

struct Demo {
    world: World,
    entity: game_engine::Entity,
    idle: AnimationClip,
    burst: AnimationClip,
    animation: AnimationStateMachine<State>,
    events: Vec<AnimationEvent>,
    marker_count: u64,
}

fn frame(index: u32) -> SpriteFrame {
    SpriteFrame {
        x: index * 16,
        y: 0,
        width: 16,
        height: 16,
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    window::run(
        "Sprite animation",
        |renderer| {
            let directory = embedded_assets::EmbeddedAssets::new(&[(
                "terrain.png",
                include_bytes!("../sprites-atlas/assets/terrain.png"),
            )])?;
            let mut assets = AssetStore::new(directory.path());
            let texture = assets.load("terrain.png")?;
            renderer.load_sprite_texture(&assets, texture)?;
            let idle = AnimationClip::new(
                AnimationPlayback::Loop,
                [(frame(0), Duration::from_secs(1))],
            )?;
            let burst = AnimationClip::new(
                AnimationPlayback::Once,
                (1..4).map(|index| (frame(index), Duration::from_millis(300))),
            )?
            .with_markers([(1, 1)])?;
            let mut world = World::new();
            let entity = world.spawn();
            world.insert(entity, Transform::default())?;
            world.insert(
                entity,
                Sprite {
                    texture,
                    size: Vec2::splat(0.8),
                    layer: 0,
                },
            )?;
            let animation = AnimationStateMachine::new(State::Idle, idle.clone());
            world.insert(entity, animation.animator().clone())?;
            Ok(Demo {
                world,
                entity,
                idle,
                burst,
                animation,
                events: Vec::new(),
                marker_count: 0,
            })
        },
        |renderer, demo, ctx| {
            let finished = demo.animation.animator().finished()
                && demo.animation.transition(State::Idle, demo.idle.clone());
            let activated = ctx.input().button(InputButton::Key(KeyCode::Space)).pressed
                && demo.animation.transition(State::Burst, demo.burst.clone());
            let switch = finished || activated;
            let elapsed = if switch {
                Duration::ZERO
            } else {
                ctx.frame_time()
            };
            demo.events.clear();
            demo.animation
                .animator_mut()
                .advance_with_events(elapsed, 8, &mut demo.events);
            demo.marker_count = demo.marker_count.saturating_add(demo.events.len() as u64);
            *demo
                .world
                .get_mut::<Animator>(demo.entity)
                .expect("animated sprite") = demo.animation.animator().clone();
            let text = format!(
                "SPACE: PLAY ANIMATION  FRAME MARKERS: {}",
                demo.marker_count
            );
            renderer.render_sprites_with_text(
                [0.03, 0.04, 0.06, 1.0],
                &demo.world,
                Camera2d::default().projection(),
                &[TextRun {
                    text: &text,
                    position: Vec2::new(12.0, 12.0),
                    scale: 2.0,
                    color: [1.0; 4],
                }],
            )
        },
    )
}
