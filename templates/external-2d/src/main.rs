#[cfg(feature = "marker")]
mod network;

#[cfg(feature = "marker")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    network::run()
}

#[cfg(not(feature = "marker"))]
fn main() -> Result<(), game_engine::EngineError> {
    use game_engine::{Context, Engine, Game, InputButton, KeyCode, Renderer};

    #[derive(Default)]
    struct LocalGame(Option<Renderer>);

    impl Game for LocalGame {
        fn start(&mut self, ctx: &mut Context) {
            match pollster::block_on(Renderer::new(ctx.window())) {
                Ok(renderer) => self.0 = Some(renderer),
                Err(error) => ctx.request_exit_with_error(error.into()),
            }
        }

        fn update(&mut self, ctx: &mut Context) {
            if ctx.input().action("quit").pressed {
                ctx.request_exit();
            }
        }

        fn render(&mut self, ctx: &mut Context) {
            if let Some(renderer) = &mut self.0
                && let Err(error) = renderer.render([0.04, 0.06, 0.1, 1.0], None)
            {
                ctx.request_exit_with_error(error.into());
            }
        }
    }

    Engine::new()
        .with_title("External 2D (local)")
        .with_action_binding("quit", InputButton::Key(KeyCode::Escape))
        .run(LocalGame::default())
}
