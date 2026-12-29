use game_engine::{
    Context, Engine, EngineError, Game, OrthographicCamera, Renderer, TextRun, UiButton, UiEvent,
    UiFrame, UiId, UiItem, UiRect, UiState, Vec2, World,
};

struct ButtonDemo {
    renderer: Option<Renderer>,
    world: World,
    pointer: UiState,
    clicks: u32,
}

impl Game for ButtonDemo {
    fn start(&mut self, ctx: &mut Context) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("Tokio runtime");
        match runtime.block_on(Renderer::new(ctx.window())) {
            Ok(renderer) => self.renderer = Some(renderer),
            Err(error) => ctx.request_exit_with_error(error.into()),
        }
    }

    fn render(&mut self, ctx: &mut Context) {
        let Some(renderer) = &mut self.renderer else {
            return;
        };
        let label = format!("CLICKS: {}", self.clicks);
        let frame = UiFrame {
            items: vec![UiItem::Button(UiButton {
                id: UiId(1),
                rect: UiRect {
                    position: Vec2::new(24.0, 24.0),
                    size: Vec2::new(180.0, 52.0),
                },
                label: TextRun {
                    text: &label,
                    position: Vec2::new(40.0, 42.0),
                    scale: 2.0,
                    color: [1.0; 4],
                },
                normal: [0.10, 0.18, 0.32, 1.0],
                hovered: [0.14, 0.26, 0.43, 1.0],
                pressed: [0.07, 0.11, 0.22, 1.0],
            })],
        };
        let response = self.pointer.update(ctx.input(), &frame);
        if response.event == Some(UiEvent::Clicked(UiId(1))) {
            self.clicks += 1;
        }
        let camera = OrthographicCamera {
            position: Vec2::ZERO,
            height: 2.0,
        };
        if let Err(error) = renderer.render_sprites_with_ui(
            [0.025, 0.035, 0.055, 1.0],
            &self.world,
            &camera,
            &[],
            &frame,
            response,
        ) {
            ctx.request_exit_with_error(error.into());
        }
    }
}

fn main() -> Result<(), EngineError> {
    Engine::new()
        .with_title("UI button")
        .with_size(640, 360)
        .run(ButtonDemo {
            renderer: None,
            world: World::new(),
            pointer: UiState::default(),
            clicks: 0,
        })
}
