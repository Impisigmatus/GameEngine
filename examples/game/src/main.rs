mod audio;
mod game;
mod multiplayer;
mod scenes;
mod ui;

use game_engine::{Engine, InputButton, KeyCode, MouseButton};
use winit::window::Theme;

use multiplayer::network::NetworkClient;

use game::{
    CHANGE_COLOR, ExampleGame, MOVE_DOWN, MOVE_LEFT, MOVE_RIGHT, MOVE_UP, ROTATE_LEFT,
    ROTATE_RIGHT, SCALE_DOWN, SCALE_UP,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let mut server = None;
    let mut title = None;
    let mut audio_enabled = true;
    let mut particles_enabled = true;
    let mut lighting_enabled = true;
    let mut frame_stats = false;
    const USAGE: &str = "usage: game [--server <ip:port>] [--title <title>] [--no-audio] [--no-particles] [--no-lighting] [--frame-stats]";
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--server" if server.is_none() => {
                server = Some(args.next().ok_or(USAGE)?.parse()?);
            }
            "--title" if title.is_none() => title = Some(args.next().ok_or(USAGE)?),
            "--no-audio" => audio_enabled = false,
            "--no-particles" => particles_enabled = false,
            "--no-lighting" => lighting_enabled = false,
            "--frame-stats" => frame_stats = true,
            _ => return Err(USAGE.into()),
        }
    }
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
        .with_title(title.unwrap_or_else(|| "Example Game".into()))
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
        .run(ExampleGame::new(
            client,
            audio_enabled,
            particles_enabled,
            lighting_enabled,
            frame_stats,
        ));
    if let Some(worker) = worker {
        worker.join().map_err(|_| "network worker panicked")?;
    }
    result?;
    Ok(())
}
