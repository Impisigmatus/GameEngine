use game_engine::{Context, Engine, EngineError, Game, InputButton, KeyCode};

#[derive(Default)]
struct InputDemo {
    fullscreen: bool,
    presses: u32,
}

impl Game for InputDemo {
    fn update(&mut self, ctx: &mut Context) {
        // Count press edges so holding Space does not repeat the action.
        if ctx.input().action("count").pressed {
            self.presses += 1;
            ctx.window()
                .set_title(&format!("Space presses: {}", self.presses));
        }
        if ctx.input().action("fullscreen").pressed {
            self.fullscreen = !self.fullscreen;
            ctx.set_fullscreen(self.fullscreen);
        }
        if ctx.input().action("exit").pressed {
            ctx.request_exit();
        }
    }
}

fn main() -> Result<(), EngineError> {
    Engine::new()
        .with_title("Space presses: 0")
        .with_size(640, 360)
        .with_action_binding("count", InputButton::Key(KeyCode::Space))
        .with_action_binding("fullscreen", InputButton::Key(KeyCode::F11))
        .with_action_binding("exit", InputButton::Key(KeyCode::Escape))
        .run(InputDemo::default())
}
