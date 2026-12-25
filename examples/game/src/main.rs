mod example_game;

use game_engine::{Engine, EngineError};
use winit::window::Theme;

use example_game::ExampleGame;

fn main() -> Result<(), EngineError> {
    tracing_subscriber::fmt()
        .with_max_level(tracing_subscriber::filter::LevelFilter::DEBUG)
        .init();
    Engine::new()
        .with_title("Example Game")
        .with_theme(Theme::Dark)
        .with_size(1280, 720)
        .run(ExampleGame::default())
}
