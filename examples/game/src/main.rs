mod audio;
mod game;
mod gpu_profile;
mod multiplayer;
mod scenes;
mod settings;
mod ui;

use game_engine::{Engine, InputButton, KeyCode, MouseButton};
use winit::window::Theme;

use multiplayer::network::{NetworkClient, ServerTls};

use game::{
    CHANGE_COLOR, ExampleGame, MOVE_DOWN, MOVE_LEFT, MOVE_RIGHT, MOVE_UP, ROTATE_LEFT,
    ROTATE_RIGHT, SCALE_DOWN, SCALE_UP,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let mut server = None;
    let mut title = None;
    let mut tls_ca = None;
    let mut tls_name = None;
    let mut audio_enabled = true;
    let mut particles_enabled = true;
    let mut lighting_enabled = true;
    let mut frame_stats = false;
    let mut gpu_profile = false;
    let mut settings_path = settings::GameSettings::default_path();
    const USAGE: &str = "usage: game [--server <ip:port>] [--tls-ca <pem-path>] [--tls-name <server-name>] [--title <title>] [--no-audio] [--no-particles] [--no-lighting] [--frame-stats] [--gpu-profile] [--settings <path>]";
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--server" if server.is_none() => {
                server = Some(args.next().ok_or(USAGE)?.parse()?);
            }
            "--tls-ca" if tls_ca.is_none() => tls_ca = Some(args.next().ok_or(USAGE)?),
            "--tls-name" if tls_name.is_none() => tls_name = Some(args.next().ok_or(USAGE)?),
            "--title" if title.is_none() => title = Some(args.next().ok_or(USAGE)?),
            "--no-audio" => audio_enabled = false,
            "--no-particles" => particles_enabled = false,
            "--no-lighting" => lighting_enabled = false,
            "--settings" => settings_path = args.next().ok_or(USAGE)?.into(),
            "--gpu-profile" => gpu_profile = true,
            "--frame-stats" => frame_stats = true,
            _ => return Err(USAGE.into()),
        }
    }
    if tls_name.is_some() && tls_ca.is_none() {
        return Err("--tls-name requires --tls-ca".into());
    }
    let tls = tls_ca
        .map(|ca| ServerTls::load(std::path::Path::new(&ca), tls_name))
        .transpose()?;
    let client = server
        .map(|address| NetworkClient::start_with_tls(address, tls.clone()))
        .transpose()?;
    tracing_subscriber::fmt()
        .with_max_level(tracing_subscriber::filter::LevelFilter::DEBUG)
        .init();
    if gpu_profile {
        return gpu_profile::run(lighting_enabled, particles_enabled);
    }
    let settings = settings::GameSettings::load(&settings_path)?;
    let result = ui::navigation::configure(Engine::new())
        .with_gamepad_enabled(cfg!(feature = "gamepad"))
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
        .run(
            ExampleGame::new(
                client,
                audio_enabled,
                particles_enabled,
                lighting_enabled,
                frame_stats,
            )
            .with_server_tls(tls)
            .with_settings(settings, settings_path),
        );
    result?;
    Ok(())
}
