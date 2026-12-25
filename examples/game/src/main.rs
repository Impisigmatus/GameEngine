mod example_game;

use game_engine::{Engine, EngineError, InputButton, KeyCode, MouseButton};
use winit::window::Theme;

use example_game::{
    CHANGE_COLOR, ExampleGame, MOVE_DOWN, MOVE_LEFT, MOVE_RIGHT, MOVE_UP, ROTATE_LEFT,
    ROTATE_RIGHT, SCALE_DOWN, SCALE_UP,
};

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
        .with_action_binding(MOVE_LEFT, InputButton::Key(KeyCode::ArrowLeft))
        .with_action_binding(MOVE_RIGHT, InputButton::Key(KeyCode::ArrowRight))
        .with_action_binding(MOVE_UP, InputButton::Key(KeyCode::ArrowUp))
        .with_action_binding(MOVE_DOWN, InputButton::Key(KeyCode::ArrowDown))
        .with_action_binding(ROTATE_LEFT, InputButton::Key(KeyCode::KeyQ))
        .with_action_binding(ROTATE_RIGHT, InputButton::Key(KeyCode::KeyE))
        .with_action_binding(SCALE_DOWN, InputButton::Key(KeyCode::KeyZ))
        .with_action_binding(SCALE_UP, InputButton::Key(KeyCode::KeyX))
        .run(ExampleGame::default())
}
