#[path = "../support/embedded_assets.rs"]
mod embedded_assets;

use std::{thread, time::Duration};

use game_engine::{AssetStore, AudioClip, AudioMixer, PlaybackSettings};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let directory =
        embedded_assets::EmbeddedAssets::new(&[("tone.wav", include_bytes!("tone.wav"))])?;
    let mut assets = AssetStore::new(directory.path());
    let id = assets.load("tone.wav")?;
    let clip = AudioClip::from_asset(&assets, id)?;
    let mut mixer = AudioMixer::new()?;
    mixer.set_master_volume(0.35)?;
    mixer.play(&clip, PlaybackSettings::default())?;
    println!("Playing a short WAV test tone");
    thread::sleep(Duration::from_millis(650));
    mixer.update();
    Ok(())
}
