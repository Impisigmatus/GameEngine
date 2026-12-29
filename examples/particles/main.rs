#[path = "../sprites-atlas/window.rs"]
mod window;

use game_engine::{Camera2d, ParticleBurst2d, ParticleSystem2d, UiFrame, UiResponse, Vec2, World};
use std::time::Duration;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    window::run(
        "Particles",
        |_| Ok((World::new(), ParticleSystem2d::new(64, 42))),
        |renderer, (world, particles), ctx| {
            particles.update(ctx.frame_time());
            if particles.is_empty() {
                particles.emit(
                    Vec2::ZERO,
                    ParticleBurst2d {
                        count: 32,
                        lifetime: Duration::from_secs(2),
                        velocity: Vec2::Y * 0.4,
                        spread: Vec2::splat(0.5),
                        acceleration: -Vec2::Y * 0.2,
                        size: [0.05, 0.02],
                        start_color: [1.0, 0.6, 0.15, 1.0],
                        end_color: [1.0, 0.3, 0.05, 0.0],
                    },
                );
            }
            renderer.render_tilemap_with_particles(
                [0.03, 0.04, 0.06, 1.0],
                (world, None),
                Camera2d::default().projection(),
                &[],
                (&UiFrame::default(), UiResponse::default()),
                particles,
            )
        },
    )
}
