#[path = "../support/embedded_assets.rs"]
mod embedded_assets;

use std::{
    error::Error,
    thread,
    time::{Duration, Instant},
};

use game_engine::{
    AssetStore, AudioBus, AudioClip, AudioMixer, AudioStream, SpatialAudio2D, VoiceOptions,
};
use glam::Vec2;

fn tick_for(mixer: &mut AudioMixer, duration: Duration) {
    let start = Instant::now();
    let mut previous = start;
    while previous.duration_since(start) < duration {
        thread::sleep(Duration::from_millis(10));
        let now = Instant::now();
        mixer.update_with_delta(now.duration_since(previous));
        previous = now;
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let directory = embedded_assets::EmbeddedAssets::new(&[
        ("scene-a.ogg", include_bytes!("scene-a.ogg")),
        ("scene-b.ogg", include_bytes!("scene-b.ogg")),
        ("tone.wav", include_bytes!("../audio/tone.wav")),
    ])?;
    let first = AudioStream::from_ogg_file(directory.path().join("scene-a.ogg"))?;
    let second = AudioStream::from_ogg_file(directory.path().join("scene-b.ogg"))?;
    let mut assets = AssetStore::new(directory.path());
    let effect_id = assets.load("tone.wav")?;
    let effect = AudioClip::from_asset(&assets, effect_id)?;

    let mut mixer = AudioMixer::new()?;
    mixer.set_master_volume(0.55)?;
    mixer.set_bus_volume(AudioBus::Music, 0.35)?;
    mixer.set_bus_volume(AudioBus::Ui, 0.55)?;
    mixer.set_listener_position(Vec2::ZERO)?;
    let music = VoiceOptions {
        bus: AudioBus::Music,
        looped: true,
        ..VoiceOptions::default()
    };

    println!("Scene A, nearby effect");
    let current = mixer.play_stream(&first, music)?;
    mixer.play_with_options(&effect, positional_effect(1.0))?;
    tick_for(&mut mixer, Duration::from_millis(850));

    println!("Scene B, crossfade and distant effect");
    let transition = Duration::from_millis(800);
    let current = mixer.crossfade_music(current, &second, transition)?;
    mixer.play_with_options(&effect, positional_effect(7.0))?;
    tick_for(&mut mixer, transition);

    println!("UI sound and music fade-out");
    mixer.play_with_options(
        &effect,
        VoiceOptions {
            bus: AudioBus::Ui,
            ..VoiceOptions::default()
        },
    )?;
    mixer.fade_out(current, transition)?;
    tick_for(&mut mixer, transition);
    Ok(())
}

fn positional_effect(distance: f32) -> VoiceOptions {
    VoiceOptions {
        spatial: Some(SpatialAudio2D {
            position: Vec2::new(distance, 0.0),
            min_distance: 1.0,
            max_distance: 9.0,
        }),
        ..VoiceOptions::default()
    }
}
