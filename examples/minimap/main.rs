#[path = "../sprites-atlas/window.rs"]
mod window;

use game_engine::{
    Aabb2, Camera2d, MinimapArea, MinimapMarker, MinimapView, UiFrame, UiRect, UiResponse, Vec2,
    World, logical_viewport,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    window::run(
        "Minimap",
        |_| Ok(World::new()),
        |renderer, world, ctx| {
            let input = ctx.input();
            let viewport = logical_viewport(input.window_size(), input.scale_factor());
            let mut frame = UiFrame::default();
            let bounds = Aabb2::new(-Vec2::ONE, Vec2::ONE).unwrap();
            let size = viewport * 0.5;
            let rect = UiRect {
                position: size * 0.5,
                size,
            };
            if let Some(view) = MinimapView::new(bounds, rect, Vec2::ZERO, 1.2) {
                view.draw(
                    &mut frame,
                    &[
                        MinimapArea {
                            bounds,
                            color: [0.08, 0.12, 0.18, 1.0],
                        },
                        MinimapArea {
                            bounds: Aabb2::new(Vec2::ZERO, Vec2::ONE).unwrap(),
                            color: [0.2, 0.3, 0.4, 1.0],
                        },
                    ],
                    &[MinimapMarker {
                        position: Vec2::ZERO,
                        heading: Some(Vec2::ONE),
                        color: [0.4, 1.0, 1.0, 1.0],
                        size: 8.0,
                        layer: 1,
                    }],
                );
            }
            renderer.render_sprites_with_ui(
                [0.03, 0.04, 0.06, 1.0],
                world,
                Camera2d::default().projection(),
                &[],
                &frame,
                UiResponse::default(),
            )
        },
    )
}
