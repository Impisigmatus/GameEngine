use game_engine::{Context, Engine, Game, InputButton, KeyCode, Renderer};

struct FirstGame {
    renderer: Option<Renderer>,
    runtime: tokio::runtime::Runtime,
    alternate_color: bool,
}

impl Game for FirstGame {
    fn start(&mut self, ctx: &mut Context) {
        match self.runtime.block_on(Renderer::new(ctx.window())) {
            Ok(renderer) => self.renderer = Some(renderer),
            Err(error) => ctx.request_exit_with_error(error.into()),
        }
    }

    fn update(&mut self, ctx: &mut Context) {
        if ctx.input().action("change-color").pressed {
            self.alternate_color = !self.alternate_color;
        }
        if ctx.input().action("quit").pressed {
            ctx.request_exit();
        }
    }

    fn render(&mut self, ctx: &mut Context) {
        let color = if self.alternate_color {
            [0.35, 0.08, 0.12, 1.0]
        } else {
            [0.04, 0.14, 0.25, 1.0]
        };
        if let Some(renderer) = &mut self.renderer
            && let Err(error) = renderer.render(color, None)
        {
            ctx.request_exit_with_error(error.into());
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let game = FirstGame {
        renderer: None,
        runtime,
        alternate_color: false,
    };

    Engine::new()
        .with_title("First Game")
        .with_size(640, 360)
        .with_action_binding("change-color", InputButton::Key(KeyCode::Space))
        .with_action_binding("quit", InputButton::Key(KeyCode::Escape))
        .run(game)?;
    Ok(())
}
