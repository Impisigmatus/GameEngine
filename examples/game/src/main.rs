mod example_game;
mod network;

use game_engine::{Engine, InputButton, KeyCode, MouseButton};
use winit::window::Theme;

use network::NetworkClient;

use example_game::{
    CHANGE_COLOR, ExampleGame, MOVE_DOWN, MOVE_LEFT, MOVE_RIGHT, MOVE_UP, ROTATE_LEFT,
    ROTATE_RIGHT, SCALE_DOWN, SCALE_UP,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let server = match args.next().as_deref() {
        None => None,
        Some("--server") => {
            let address = args.next().ok_or("missing address after --server")?;
            if args.next().is_some() {
                return Err("usage: game [--server <ip:port>]".into());
            }
            Some(address.parse()?)
        }
        _ => return Err("usage: game [--server <ip:port>]".into()),
    };
    let (client, worker) = if let Some(address) = server {
        let (client, worker) = NetworkClient::start(address)?;
        (Some(client), Some(worker))
    } else {
        (None, None)
    };
    tracing_subscriber::fmt()
        .with_max_level(tracing_subscriber::filter::LevelFilter::DEBUG)
        .init();
    let result = Engine::new()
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
        .run(ExampleGame::new(client));
    if let Some(worker) = worker {
        worker.join().map_err(|_| "network worker panicked")?;
    }
    result?;
    Ok(())
}
