mod example_game;

use game_engine::{Engine, EngineError, InputButton, KeyCode, MouseButton};
use winit::window::Theme;

use example_game::{CHANGE_COLOR, ExampleGame};

fn main() -> Result<(), EngineError> {
    tracing_subscriber::fmt()
        .with_max_level(tracing_subscriber::filter::LevelFilter::DEBUG)
        .init();
    Engine::new()
        .with_title("Example Game")
        .with_theme(Theme::Dark)
        .with_size(1280, 720)
        .with_action_binding(CHANGE_COLOR, InputButton::Key(KeyCode::Space))
        .with_action_binding(CHANGE_COLOR, InputButton::Mouse(MouseButton::Left))
        .run(ExampleGame::default())
}
