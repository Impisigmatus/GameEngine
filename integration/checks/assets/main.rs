#[path = "../../support/embedded_assets.rs"]
mod embedded_assets;

use std::{
    thread,
    time::{Duration, Instant},
};

use game_engine::{AssetEvent, AssetStore};

#[test]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let directory =
        embedded_assets::EmbeddedAssets::new(&[("message.txt", include_bytes!("message.txt"))])?;
    let mut store = AssetStore::new(directory.path());
    let request = store.request_load("message.txt")?;
    let deadline = Instant::now() + Duration::from_secs(5);

    while Instant::now() < deadline {
        for event in store.poll_events() {
            match event {
                AssetEvent::Loaded {
                    request: completed,
                    id,
                } if completed == request => {
                    let bytes = store.get(id).expect("loaded asset");
                    let message = std::str::from_utf8(&bytes)?;
                    assert_eq!(
                        message.trim_end_matches(['\r', '\n']),
                        "Hello from the asset worker!"
                    );
                    print!("{message}");
                    return Ok(());
                }
                AssetEvent::LoadFailed {
                    request: failed,
                    error,
                } if failed == request => {
                    return Err(error.into());
                }
                _ => {}
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    Err("asset worker did not finish in time".into())
}
