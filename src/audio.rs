use std::{
    collections::HashMap,
    io::Cursor,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use rodio::{
    Decoder, DeviceSinkBuilder, DeviceSinkError, MixerDeviceSink, Player, Source,
    buffer::SamplesBuffer, decoder::DecoderError, mixer::Mixer,
};
use thiserror::Error;

use crate::{AssetId, AssetStore};

const MAX_SAMPLES: usize = 16_000_000;
const MAX_VOICES: usize = 32;
static NEXT_SOUND_ID: AtomicU64 = AtomicU64::new(0);

/// A decoded WAV clip whose sample storage is shared by its playing voices.
#[derive(Clone)]
pub struct AudioClip(SamplesBuffer);

impl AudioClip {
    /// Decode a WAV file from the asset store. Clips must be nonempty and contain
    /// at most 16 million samples, counting all channels.
    pub fn from_asset(assets: &AssetStore, id: AssetId) -> Result<Self, AudioError> {
        let bytes = assets.get(id).ok_or(AudioError::MissingAsset(id))?;
        Self::decode_wav(bytes)
    }

    fn decode_wav(bytes: Arc<[u8]>) -> Result<Self, AudioError> {
        let source = Decoder::new_wav(Cursor::new(bytes))?;
        let (channels, sample_rate) = (source.channels(), source.sample_rate());
        let samples: Vec<_> = source.take(MAX_SAMPLES + 1).collect();
        if samples.len() > MAX_SAMPLES {
            return Err(AudioError::ClipTooLarge);
        }
        if samples.is_empty()
            || !samples.len().is_multiple_of(usize::from(channels.get()))
            || samples.iter().any(|sample| !sample.is_finite())
        {
            return Err(AudioError::InvalidSamples);
        }
        Ok(Self(SamplesBuffer::new(channels, sample_rate, samples)))
    }
}

/// A voice identifier scoped to the mixer that created it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SoundId(u64);

/// A group of voices controlled by a shared volume.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AudioChannel {
    Music,
    #[default]
    Effects,
}

/// Options applied when starting a voice.
#[derive(Clone, Copy, Debug)]
pub struct PlaybackSettings {
    pub channel: AudioChannel,
    pub volume: f32,
    pub looped: bool,
}

impl Default for PlaybackSettings {
    fn default() -> Self {
        Self {
            channel: AudioChannel::Effects,
            volume: 1.0,
            looped: false,
        }
    }
}

#[derive(Debug, Error)]
pub enum AudioError {
    #[error("could not open an audio output: {0}")]
    Device(#[from] DeviceSinkError),
    #[error("audio asset {0:?} is not loaded")]
    MissingAsset(AssetId),
    #[error("could not decode WAV audio: {0}")]
    Decode(#[from] DecoderError),
    #[error("audio clip exceeds the decoded sample limit")]
    ClipTooLarge,
    #[error("audio clip has no complete valid samples")]
    InvalidSamples,
    #[error("volume must be finite and between 0 and 1")]
    InvalidVolume,
    #[error("all audio voices are occupied")]
    VoiceLimit,
    #[error("audio voice identifiers are exhausted")]
    IdExhausted,
}

struct Voice {
    player: Player,
    settings: PlaybackSettings,
}

/// Plays overlapping voices and controls their master and channel volumes.
///
/// Keep the mixer alive for playback to continue. Dropping it stops all voices.
pub struct AudioMixer {
    voices: HashMap<SoundId, Voice>,
    output: Mixer,
    _device: Option<MixerDeviceSink>,
    master: f32,
    music: f32,
    effects: f32,
}

impl AudioMixer {
    /// Open the default audio output.
    pub fn new() -> Result<Self, AudioError> {
        let mut device = DeviceSinkBuilder::open_default_sink()?;
        device.log_on_drop(false);
        Ok(Self::with_output(device.mixer().clone(), Some(device)))
    }

    fn with_output(output: Mixer, device: Option<MixerDeviceSink>) -> Self {
        Self {
            voices: HashMap::new(),
            output,
            _device: device,
            master: 1.0,
            music: 1.0,
            effects: 1.0,
        }
    }

    /// Start a voice. A mixer supports up to 32 simultaneous voices.
    pub fn play(
        &mut self,
        clip: &AudioClip,
        settings: PlaybackSettings,
    ) -> Result<SoundId, AudioError> {
        validate_volume(settings.volume)?;
        self.update();
        if self.voices.len() >= MAX_VOICES {
            return Err(AudioError::VoiceLimit);
        }
        let id = SoundId(
            NEXT_SOUND_ID
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
                .map_err(|_| AudioError::IdExhausted)?,
        );
        // Queue before connecting so the mixer reads the clip's format.
        let (player, source) = Player::new();
        player.set_volume(self.gain(settings));
        if settings.looped {
            player.append(clip.0.clone().repeat_infinite());
        } else {
            player.append(clip.0.clone());
        }
        self.output.add(source);
        self.voices.insert(id, Voice { player, settings });
        Ok(id)
    }

    /// Stop a voice belonging to this mixer, returning whether it was tracked.
    pub fn stop(&mut self, id: SoundId) -> bool {
        if let Some(voice) = self.voices.remove(&id) {
            voice.player.stop();
            true
        } else {
            false
        }
    }

    /// Stop all voices.
    pub fn stop_all(&mut self) {
        for (_, voice) in self.voices.drain() {
            voice.player.stop();
        }
    }

    /// Change the master volume of current and future voices.
    pub fn set_master_volume(&mut self, volume: f32) -> Result<(), AudioError> {
        validate_volume(volume)?;
        self.master = volume;
        self.refresh_gains();
        Ok(())
    }

    /// Change the volume of current and future voices in a channel.
    pub fn set_channel_volume(
        &mut self,
        channel: AudioChannel,
        volume: f32,
    ) -> Result<(), AudioError> {
        validate_volume(volume)?;
        match channel {
            AudioChannel::Music => self.music = volume,
            AudioChannel::Effects => self.effects = volume,
        }
        self.refresh_gains();
        Ok(())
    }

    /// Remove completed one-shot voices.
    pub fn update(&mut self) {
        self.voices.retain(|_, voice| !voice.player.empty());
    }

    fn gain(&self, settings: PlaybackSettings) -> f32 {
        let channel = match settings.channel {
            AudioChannel::Music => self.music,
            AudioChannel::Effects => self.effects,
        };
        self.master * channel * settings.volume
    }

    fn refresh_gains(&self) {
        for voice in self.voices.values() {
            voice.player.set_volume(self.gain(voice.settings));
        }
    }
}

fn validate_volume(volume: f32) -> Result<(), AudioError> {
    if (0.0..=1.0).contains(&volume) {
        Ok(())
    } else {
        Err(AudioError::InvalidVolume)
    }
}

#[cfg(test)]
mod tests {
    use std::num::{NonZeroU16, NonZeroU32};

    use super::*;

    fn wav_fixture() -> AudioClip {
        // Mono 8 kHz, 16-bit PCM, two samples at one-quarter amplitude.
        let bytes: &[u8] =
            b"RIFF\x28\x00\x00\x00WAVEfmt \x10\x00\x00\x00\x01\x00\x01\x00\x40\x1f\x00\x00\x80\x3e\x00\x00\x02\x00\x10\x00data\x04\x00\x00\x00\x00\x20\x00\x20";
        AudioClip::decode_wav(Arc::from(bytes)).unwrap()
    }

    fn offline_mixer() -> (AudioMixer, rodio::mixer::MixerSource) {
        let (output, source) =
            rodio::mixer::mixer(NonZeroU16::new(1).unwrap(), NonZeroU32::new(8000).unwrap());
        (AudioMixer::with_output(output, None), source)
    }

    #[test]
    fn wav_decodes_to_reusable_samples() {
        let clip = wav_fixture();
        assert_eq!(clip.0.channels().get(), 1);
        assert_eq!(clip.0.sample_rate().get(), 8000);
        assert_eq!(clip.0.clone().collect::<Vec<_>>(), [0.25, 0.25]);
        assert_eq!(clip.0.clone().count(), 2);
        assert!(AudioClip::decode_wav(Arc::from(&b"not a WAV"[..])).is_err());
    }

    #[test]
    fn background_loops_and_overlaps_effects() {
        let clip = wav_fixture();
        let (mut mixer, mut output) = offline_mixer();
        let music = mixer
            .play(
                &clip,
                PlaybackSettings {
                    channel: AudioChannel::Music,
                    looped: true,
                    ..PlaybackSettings::default()
                },
            )
            .unwrap();
        let effect = mixer.play(&clip, PlaybackSettings::default()).unwrap();

        let samples: Vec<_> = output.by_ref().take(6).collect();
        assert_eq!(samples, [0.5, 0.5, 0.25, 0.25, 0.25, 0.25]);
        mixer.update();
        assert!(!mixer.stop(effect));
        assert!(mixer.stop(music));
        assert_eq!(output.nth(80).unwrap_or_default(), 0.0);
    }

    #[test]
    fn foreign_sound_id_does_not_stop_a_voice() {
        let clip = wav_fixture();
        let (mut first, _first_output) = offline_mixer();
        let (mut second, _second_output) = offline_mixer();
        let first_sound = first.play(&clip, PlaybackSettings::default()).unwrap();
        let second_sound = second.play(&clip, PlaybackSettings::default()).unwrap();
        assert_ne!(first_sound, second_sound);
        assert!(!second.stop(first_sound));
        assert!(second.stop(second_sound));
        assert!(first.stop(first_sound));
    }

    #[test]
    fn volume_changes_apply_to_live_voices_in_their_channel() {
        let clip = wav_fixture();
        let (mut mixer, _output) = offline_mixer();
        let music = mixer
            .play(
                &clip,
                PlaybackSettings {
                    channel: AudioChannel::Music,
                    volume: 0.5,
                    ..PlaybackSettings::default()
                },
            )
            .unwrap();
        let effect = mixer.play(&clip, PlaybackSettings::default()).unwrap();

        mixer.set_master_volume(0.5).unwrap();
        mixer.set_channel_volume(AudioChannel::Music, 0.5).unwrap();
        assert_eq!(mixer.voices[&music].player.volume(), 0.125);
        assert_eq!(mixer.voices[&effect].player.volume(), 0.5);
        assert!(matches!(
            mixer.set_master_volume(f32::NAN),
            Err(AudioError::InvalidVolume)
        ));
        assert_eq!(mixer.voices[&effect].player.volume(), 0.5);
        mixer.stop_all();
        assert!(mixer.voices.is_empty());
    }
}
