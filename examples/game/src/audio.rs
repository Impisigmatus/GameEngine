use game_engine::{
    AssetId, AssetRequestId, AssetStore, AudioChannel, AudioClip, AudioError, AudioMixer,
    PlaybackSettings,
};

const DEFAULT_VOLUME: f32 = 0.6;
const VOLUME_STEP: f32 = 0.1;

pub(crate) struct AudioDemo {
    mixer: AudioMixer,
    music_request: Option<AssetRequestId>,
    effect_request: Option<AssetRequestId>,
    effect: Option<AudioClip>,
    volume: f32,
    muted: bool,
}

impl AudioDemo {
    pub(crate) fn new() -> Result<Self, AudioError> {
        let mut mixer = AudioMixer::new()?;
        mixer.set_master_volume(DEFAULT_VOLUME)?;
        mixer.set_channel_volume(AudioChannel::Music, 0.45)?;
        Ok(Self {
            mixer,
            music_request: None,
            effect_request: None,
            effect: None,
            volume: DEFAULT_VOLUME,
            muted: false,
        })
    }

    pub(crate) fn request(&mut self, store: &mut AssetStore) {
        self.music_request = request(store, "audio/music.wav");
        self.effect_request = request(store, "audio/effect.wav");
    }

    pub(crate) fn loaded(
        &mut self,
        store: &mut AssetStore,
        request: AssetRequestId,
        id: AssetId,
    ) -> bool {
        let music = Some(request) == self.music_request;
        if !music && Some(request) != self.effect_request {
            return false;
        }
        let decoded = AudioClip::from_asset(store, id);
        store.unload(id);
        match decoded {
            Ok(clip) if music => {
                let settings = PlaybackSettings {
                    channel: AudioChannel::Music,
                    looped: true,
                    ..PlaybackSettings::default()
                };
                match self.mixer.play(&clip, settings) {
                    Ok(_) => println!("Background audio started."),
                    Err(error) => eprintln!("Could not play background audio: {error:#}"),
                }
            }
            Ok(clip) => {
                self.effect = Some(clip);
                println!("Sound effect loaded.");
            }
            Err(error) => eprintln!("Could not load audio clip: {error:#}"),
        }
        true
    }

    pub(crate) fn play_effect(&mut self) {
        if let Some(clip) = &self.effect
            && let Err(error) = self.mixer.play(clip, PlaybackSettings::default())
        {
            eprintln!("Could not play sound effect: {error:#}");
        }
    }

    pub(crate) fn toggle_mute(&mut self) {
        self.muted = !self.muted;
        self.apply_volume();
    }

    pub(crate) fn change_volume(&mut self, increase: bool) {
        let delta = if increase { VOLUME_STEP } else { -VOLUME_STEP };
        self.volume = (self.volume + delta).clamp(0.0, 1.0);
        self.apply_volume();
    }

    fn apply_volume(&mut self) {
        let gain = if self.muted { 0.0 } else { self.volume };
        if let Err(error) = self.mixer.set_master_volume(gain) {
            eprintln!("Could not set audio volume: {error:#}");
        } else {
            println!("Audio volume: {:.0}%.", gain * 100.0);
        }
    }

    pub(crate) fn update(&mut self) {
        self.mixer.update();
    }

    pub(crate) fn stop(mut self) {
        self.mixer.stop_all();
    }
}

fn request(store: &mut AssetStore, path: &str) -> Option<AssetRequestId> {
    match store.request_load(path) {
        Ok(request) => Some(request),
        Err(error) => {
            eprintln!("Could not request {path}: {error:#}");
            None
        }
    }
}
