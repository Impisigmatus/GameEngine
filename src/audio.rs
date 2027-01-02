use std::{
    collections::HashMap,
    io::Cursor,
    num::NonZeroUsize,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use rodio::{
    Decoder, DeviceSinkBuilder, DeviceSinkError, MixerDeviceSink, Player, Source,
    buffer::SamplesBuffer, decoder::DecoderError, mixer::Mixer,
};
use thiserror::Error;

use crate::{AssetId, AssetStore, Vec2};

mod stream;

pub use stream::AudioStream;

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
        // Rodio's format hints allow fallback to its other enabled codecs.
        if bytes.get(..4) != Some(b"RIFF") || bytes.get(8..12) != Some(b"WAVE") {
            return Err(DecoderError::UnrecognizedFormat.into());
        }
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

/// Independent playback groups under the mixer's master volume.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AudioBus {
    Music,
    #[default]
    Effects,
    Ui,
}

impl From<AudioChannel> for AudioBus {
    fn from(channel: AudioChannel) -> Self {
        match channel {
            AudioChannel::Music => Self::Music,
            AudioChannel::Effects => Self::Effects,
        }
    }
}

/// Linear attenuation between two world-space distances. Spatial voices
/// are at full gain within the minimum radius and silent at the maximum radius.
#[derive(Clone, Copy, Debug)]
pub struct SpatialAudio2D {
    pub position: Vec2,
    pub min_distance: f32,
    pub max_distance: f32,
}

impl SpatialAudio2D {
    fn validate(self) -> Result<(), AudioPlaybackError> {
        validate_position(self.position)?;
        if self.min_distance.is_finite()
            && self.max_distance.is_finite()
            && self.min_distance >= 0.0
            && self.max_distance > self.min_distance
        {
            Ok(())
        } else {
            Err(AudioPlaybackError::InvalidDistance)
        }
    }

    fn gain(self, listener: Vec2) -> f32 {
        // hypot avoids overflow in the squared distance for large coordinates.
        let delta = listener - self.position;
        let distance = delta.x.hypot(delta.y);
        1.0 - ((distance - self.min_distance) / (self.max_distance - self.min_distance))
            .clamp(0.0, 1.0)
    }
}

/// Options for playback with priorities and optional distance attenuation.
#[derive(Clone, Copy, Debug)]
pub struct VoiceOptions {
    pub bus: AudioBus,
    pub volume: f32,
    pub looped: bool,
    pub priority: i16,
    pub spatial: Option<SpatialAudio2D>,
}

impl Default for VoiceOptions {
    fn default() -> Self {
        Self {
            bus: AudioBus::default(),
            volume: 1.0,
            looped: false,
            priority: 0,
            spatial: None,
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

/// Errors from streaming, positional playback, and voice transitions.
#[non_exhaustive]
#[derive(Debug, Error)]
pub enum AudioPlaybackError {
    #[error(transparent)]
    Audio(#[from] AudioError),
    #[error("could not read audio stream: {0}")]
    StreamIo(#[from] std::io::Error),
    #[error("could not decode Ogg Vorbis: {0}")]
    StreamDecode(#[from] DecoderError),
    #[error("audio stream is not Ogg Vorbis")]
    InvalidVorbisStream,
    #[error("audio position must be finite")]
    InvalidPosition,
    #[error("audio distance limits must be finite with 0 <= min < max")]
    InvalidDistance,
    #[error("audio voice {0:?} is not active")]
    MissingVoice(SoundId),
    #[error("audio voice {0:?} is not positional")]
    NonSpatialVoice(SoundId),
    #[error("audio voice {0:?} is not on the music bus")]
    NonMusicVoice(SoundId),
}

struct Fade {
    from: f32,
    target: f32,
    elapsed: Duration,
    duration: Duration,
    protect: bool,
}

impl Fade {
    fn new(from: f32, target: f32, duration: Duration, protect: bool) -> Self {
        Self {
            from,
            target,
            elapsed: Duration::ZERO,
            duration,
            protect,
        }
    }

    fn advance(&mut self, delta: Duration) -> (f32, bool) {
        self.elapsed = self.elapsed.saturating_add(delta);
        if self.elapsed >= self.duration {
            return (self.target, true);
        }
        let fraction = (self.elapsed.as_secs_f64() / self.duration.as_secs_f64()) as f32;
        (self.from + (self.target - self.from) * fraction, false)
    }
}

struct Voice {
    player: Player,
    options: VoiceOptions,
    envelope: f32,
    fade: Option<Fade>,
}

impl Voice {
    fn advance(&mut self, delta: Duration) -> bool {
        let Some(fade) = &mut self.fade else {
            return true;
        };
        let (envelope, complete) = fade.advance(delta);
        self.envelope = envelope;
        if complete {
            self.fade = None;
            if envelope == 0.0 {
                self.player.stop();
                return false;
            }
        }
        true
    }
}

struct Mix {
    listener: Vec2,
    volumes: [f32; 4],
}

impl Mix {
    fn gain(&self, voice: &Voice) -> f32 {
        let attenuation = voice
            .options
            .spatial
            .map_or(1.0, |spatial| spatial.gain(self.listener));
        self.volumes[0]
            * self.volumes[bus_index(voice.options.bus)]
            * voice.options.volume
            * attenuation
            * voice.envelope
    }
}

fn bus_index(bus: AudioBus) -> usize {
    match bus {
        AudioBus::Music => 1,
        AudioBus::Effects => 2,
        AudioBus::Ui => 3,
    }
}

/// Plays overlapping voices and controls their master and channel volumes.
///
/// Keep the mixer alive for playback to continue. Dropping it stops all voices.
pub struct AudioMixer {
    voices: HashMap<SoundId, Voice>,
    output: Mixer,
    _device: Option<MixerDeviceSink>,
    mix: Mix,
    voice_limit: NonZeroUsize,
}

impl AudioMixer {
    /// Open the default audio output with up to 32 simultaneous voices.
    pub fn new() -> Result<Self, AudioError> {
        Self::open(NonZeroUsize::new(MAX_VOICES).unwrap())
    }

    /// Open the default audio output with a custom simultaneous voice limit.
    pub fn with_voice_limit(voice_limit: NonZeroUsize) -> Result<Self, AudioPlaybackError> {
        Ok(Self::open(voice_limit)?)
    }

    fn open(voice_limit: NonZeroUsize) -> Result<Self, AudioError> {
        let mut device = DeviceSinkBuilder::open_default_sink()?;
        device.log_on_drop(false);
        let mut mixer = Self::with_output(device.mixer().clone(), Some(device));
        mixer.voice_limit = voice_limit;
        Ok(mixer)
    }

    fn with_output(output: Mixer, device: Option<MixerDeviceSink>) -> Self {
        Self {
            voices: HashMap::new(),
            output,
            _device: device,
            mix: Mix {
                listener: Vec2::ZERO,
                volumes: [1.0; 4],
            },
            voice_limit: NonZeroUsize::new(MAX_VOICES).unwrap(),
        }
    }

    /// Start a clip at default priority through its legacy channel.
    pub fn play(
        &mut self,
        clip: &AudioClip,
        settings: PlaybackSettings,
    ) -> Result<SoundId, AudioError> {
        self.play_clip(
            clip,
            VoiceOptions {
                bus: settings.channel.into(),
                volume: settings.volume,
                looped: settings.looped,
                ..VoiceOptions::default()
            },
        )
    }

    /// Start a decoded clip. At capacity, only a strictly lower priority voice
    /// can be replaced. Ties among eligible voices are broken by oldest first.
    pub fn play_with_options(
        &mut self,
        clip: &AudioClip,
        options: VoiceOptions,
    ) -> Result<SoundId, AudioPlaybackError> {
        if let Some(spatial) = options.spatial {
            spatial.validate()?;
        }
        Ok(self.play_clip(clip, options)?)
    }

    fn play_clip(
        &mut self,
        clip: &AudioClip,
        options: VoiceOptions,
    ) -> Result<SoundId, AudioError> {
        let source: Box<dyn Source + Send> = if options.looped {
            Box::new(clip.0.clone().repeat_infinite())
        } else {
            Box::new(clip.0.clone())
        };
        self.play_source(source, options)
    }

    /// Start an Ogg Vorbis stream. The decoder reads on the output thread and
    /// seeks to the start on repeat. Looping does not cache decoded PCM.
    pub fn play_stream(
        &mut self,
        stream: &AudioStream,
        options: VoiceOptions,
    ) -> Result<SoundId, AudioPlaybackError> {
        if let Some(spatial) = options.spatial {
            spatial.validate()?;
        }
        let source = stream.source(options.looped)?;
        Ok(self.play_source(source, options)?)
    }

    fn play_source(
        &mut self,
        source: Box<dyn Source + Send>,
        options: VoiceOptions,
    ) -> Result<SoundId, AudioError> {
        validate_volume(options.volume)?;
        self.update();
        let victim = if self.voices.len() >= self.voice_limit.get() {
            let victim = self
                .voices
                .iter()
                .filter(|(_, voice)| {
                    voice.options.priority < options.priority
                        && !voice.fade.as_ref().is_some_and(|fade| fade.protect)
                })
                .min_by_key(|(id, voice)| (voice.options.priority, id.0))
                .map(|(&id, _)| id)
                .ok_or(AudioError::VoiceLimit)?;
            Some(victim)
        } else {
            None
        };
        let id = next_sound_id()?;
        if let Some(victim) = victim {
            self.stop(victim);
        }
        self.start(id, source, options, 1.0, None);
        Ok(id)
    }

    fn start(
        &mut self,
        id: SoundId,
        source: Box<dyn Source + Send>,
        options: VoiceOptions,
        envelope: f32,
        fade: Option<Fade>,
    ) {
        // Queue before connecting so the mixer reads the source's format.
        let (player, player_source) = Player::new();
        let voice = Voice {
            player,
            options,
            envelope,
            fade,
        };
        voice.player.set_volume(self.mix.gain(&voice));
        voice.player.append(source);
        self.output.add(player_source);
        self.voices.insert(id, voice);
    }

    /// Fade out a voice from its current envelope and stop it at the end.
    /// A zero duration stops the voice immediately.
    pub fn fade_out(&mut self, id: SoundId, duration: Duration) -> Result<(), AudioPlaybackError> {
        self.update();
        let voice = self
            .voices
            .get_mut(&id)
            .ok_or(AudioPlaybackError::MissingVoice(id))?;
        if duration.is_zero() {
            self.stop(id);
        } else {
            let protect = voice.fade.as_ref().is_some_and(|fade| fade.protect);
            voice.fade = Some(Fade::new(voice.envelope, 0.0, duration, protect));
        }
        Ok(())
    }

    /// Crossfade into a looping Ogg Vorbis stream using the outgoing
    /// voice's volume and priority. The transition requires a free voice.
    /// A zero duration replaces the outgoing voice immediately.
    ///
    /// Advance the transition with [Self::update_with_delta].
    pub fn crossfade_music(
        &mut self,
        old_id: SoundId,
        stream: &AudioStream,
        duration: Duration,
    ) -> Result<SoundId, AudioPlaybackError> {
        self.update();
        let old = self
            .voices
            .get(&old_id)
            .ok_or(AudioPlaybackError::MissingVoice(old_id))?;
        if old.options.bus != AudioBus::Music {
            return Err(AudioPlaybackError::NonMusicVoice(old_id));
        }
        if !duration.is_zero() && self.voices.len() >= self.voice_limit.get() {
            return Err(AudioError::VoiceLimit.into());
        }
        let options = VoiceOptions {
            looped: true,
            spatial: None,
            ..old.options
        };
        let source = stream.source(true)?;
        let id = next_sound_id()?;
        if duration.is_zero() {
            self.stop(old_id);
            self.start(id, source, options, 1.0, None);
        } else {
            let old = self
                .voices
                .get_mut(&old_id)
                .expect("outgoing voice still tracked");
            old.fade = Some(Fade::new(old.envelope, 0.0, duration, true));
            self.start(
                id,
                source,
                options,
                0.0,
                Some(Fade::new(0.0, 1.0, duration, true)),
            );
        }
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
        self.mix.volumes[0] = volume;
        self.refresh_gains();
        Ok(())
    }

    /// Change the volume of current and future voices in a channel.
    pub fn set_channel_volume(
        &mut self,
        channel: AudioChannel,
        volume: f32,
    ) -> Result<(), AudioError> {
        self.change_bus_volume(channel.into(), volume)
    }

    /// Change the volume of current and future voices in a bus.
    pub fn set_bus_volume(&mut self, bus: AudioBus, volume: f32) -> Result<(), AudioPlaybackError> {
        Ok(self.change_bus_volume(bus, volume)?)
    }

    fn change_bus_volume(&mut self, bus: AudioBus, volume: f32) -> Result<(), AudioError> {
        validate_volume(volume)?;
        self.mix.volumes[bus_index(bus)] = volume;
        self.refresh_gains();
        Ok(())
    }

    /// Move the listener and refresh distance attenuation for active voices.
    pub fn set_listener_position(&mut self, position: Vec2) -> Result<(), AudioPlaybackError> {
        validate_position(position)?;
        self.mix.listener = position;
        self.refresh_gains();
        Ok(())
    }

    /// Move an active positional voice, preserving its attenuation radii.
    pub fn set_voice_position(
        &mut self,
        id: SoundId,
        position: Vec2,
    ) -> Result<(), AudioPlaybackError> {
        validate_position(position)?;
        self.update();
        let voice = self
            .voices
            .get_mut(&id)
            .ok_or(AudioPlaybackError::MissingVoice(id))?;
        let spatial = voice
            .options
            .spatial
            .as_mut()
            .ok_or(AudioPlaybackError::NonSpatialVoice(id))?;
        spatial.position = position;
        voice.player.set_volume(self.mix.gain(voice));
        Ok(())
    }

    /// Remove completed voices without advancing fades.
    pub fn update(&mut self) {
        self.voices.retain(|_, voice| !voice.player.empty());
    }

    /// Advance fades by elapsed game time and remove completed voices.
    /// Gains update per call, rather than per output sample.
    pub fn update_with_delta(&mut self, delta: Duration) {
        self.voices
            .retain(|_, voice| !voice.player.empty() && voice.advance(delta));
        self.refresh_gains();
    }

    fn refresh_gains(&self) {
        for voice in self.voices.values() {
            voice.player.set_volume(self.mix.gain(voice));
        }
    }
}

fn validate_position(position: Vec2) -> Result<(), AudioPlaybackError> {
    if position.is_finite() {
        Ok(())
    } else {
        Err(AudioPlaybackError::InvalidPosition)
    }
}

fn next_sound_id() -> Result<SoundId, AudioError> {
    NEXT_SOUND_ID
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .map(SoundId)
        .map_err(|_| AudioError::IdExhausted)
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

    fn stream_fixture() -> AudioStream {
        AudioStream::from_ogg_file(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/audio-2/scene-a.ogg"),
        )
        .unwrap()
    }

    fn looping() -> VoiceOptions {
        VoiceOptions {
            looped: true,
            ..VoiceOptions::default()
        }
    }

    #[test]
    fn streams_repeat_from_file_and_do_not_change_wav_clip_contract() {
        let stream = stream_fixture();
        let finite: Vec<_> = stream.source(false).unwrap().collect();
        assert_eq!(finite.len(), 48_000);
        assert!(finite.iter().any(|sample| sample.abs() > 0.01));
        let repeating: Vec<_> = stream
            .source(true)
            .unwrap()
            .take(finite.len() * 2)
            .collect();
        assert_eq!(repeating[..finite.len()], finite);
        assert_eq!(repeating[finite.len()..], finite);

        let ogg = include_bytes!("../tests/fixtures/audio-2/scene-a.ogg");
        assert!(matches!(
            AudioClip::decode_wav(Arc::from(&ogg[..])),
            Err(AudioError::Decode(DecoderError::UnrecognizedFormat))
        ));
        assert!(matches!(
            AudioStream::from_ogg_file(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/fixtures/audio/tone.wav"),
            ),
            Err(AudioPlaybackError::InvalidVorbisStream)
        ));
    }

    #[test]
    fn positioned_voice_uses_bus_distance_and_master_gain() {
        let (mut mixer, mut output) = offline_mixer();
        let clip = wav_fixture();
        mixer.set_master_volume(0.5).unwrap();
        mixer.set_bus_volume(AudioBus::Ui, 0.5).unwrap();
        let voice = mixer
            .play_with_options(
                &clip,
                VoiceOptions {
                    bus: AudioBus::Ui,
                    spatial: Some(SpatialAudio2D {
                        position: Vec2::new(4.0, 0.0),
                        min_distance: 2.0,
                        max_distance: 6.0,
                    }),
                    ..looping()
                },
            )
            .unwrap();
        assert_eq!(output.next(), Some(0.03125));
        assert!(matches!(
            mixer.set_listener_position(Vec2::NAN),
            Err(AudioPlaybackError::InvalidPosition)
        ));
        mixer.set_listener_position(Vec2::new(2.0, 0.0)).unwrap();
        assert_eq!(output.nth(80), Some(0.0625));
        mixer
            .set_voice_position(voice, Vec2::new(8.0, 0.0))
            .unwrap();
        assert_eq!(output.nth(80), Some(0.0));
    }

    #[test]
    fn limited_voices_replace_only_the_oldest_at_the_lowest_lower_priority() {
        let (mut mixer, mut output) = offline_mixer();
        mixer.voice_limit = NonZeroUsize::new(3).unwrap();
        let clip = wav_fixture();
        let options = |priority| VoiceOptions {
            priority,
            ..looping()
        };
        let older = mixer.play_with_options(&clip, options(-1)).unwrap();
        let high = mixer.play_with_options(&clip, options(2)).unwrap();
        let newer = mixer.play_with_options(&clip, options(-1)).unwrap();
        assert!(matches!(
            mixer.play_with_options(&clip, options(-1)),
            Err(AudioPlaybackError::Audio(AudioError::VoiceLimit))
        ));
        let replacement = mixer.play_with_options(&clip, options(0)).unwrap();
        assert!(!mixer.voices.contains_key(&older));
        for id in [high, newer, replacement] {
            assert!(mixer.voices.contains_key(&id));
        }
        assert_eq!(output.nth(80), Some(0.75));
    }

    #[test]
    fn crossfade_is_atomic_at_capacity_or_if_stream_cannot_open() {
        let (mut mixer, _output) = offline_mixer();
        mixer.voice_limit = NonZeroUsize::new(1).unwrap();
        let stream = stream_fixture();
        let old = mixer
            .play_stream(
                &stream,
                VoiceOptions {
                    bus: AudioBus::Music,
                    ..looping()
                },
            )
            .unwrap();
        let duration = Duration::from_secs(2);
        assert!(matches!(
            mixer.crossfade_music(old, &stream, duration),
            Err(AudioPlaybackError::Audio(AudioError::VoiceLimit))
        ));
        assert_eq!(mixer.voices[&old].player.volume(), 1.0);
        assert!(mixer.voices[&old].fade.is_none());

        mixer.voice_limit = NonZeroUsize::new(2).unwrap();
        let broken = stream::AudioStream::missing_fixture();
        assert!(matches!(
            mixer.crossfade_music(old, &broken, duration),
            Err(AudioPlaybackError::StreamIo(_))
        ));
        assert_eq!(mixer.voices.len(), 1);
        assert!(mixer.voices[&old].fade.is_none());

        mixer.voice_limit = NonZeroUsize::new(1).unwrap();
        let next = mixer.crossfade_music(old, &stream, Duration::ZERO).unwrap();
        assert!(!mixer.voices.contains_key(&old));
        assert_eq!(mixer.voices[&next].player.volume(), 1.0);
    }

    #[test]
    fn fades_use_elapsed_time_and_crossfade_voices_are_temporarily_protected() {
        let (mut mixer, _output) = offline_mixer();
        mixer.voice_limit = NonZeroUsize::new(2).unwrap();
        let options = VoiceOptions {
            bus: AudioBus::Music,
            ..looping()
        };
        let stream = stream_fixture();
        let old = mixer.play_stream(&stream, options).unwrap();
        let duration = Duration::from_secs(2);
        let next = mixer.crossfade_music(old, &stream, duration).unwrap();
        assert_eq!(mixer.voices[&next].player.volume(), 0.0);
        mixer.update();
        assert_eq!(mixer.voices[&old].player.volume(), 1.0);

        let high = VoiceOptions {
            priority: i16::MAX,
            ..looping()
        };
        let clip = wav_fixture();
        assert!(matches!(
            mixer.play_with_options(&clip, high),
            Err(AudioPlaybackError::Audio(AudioError::VoiceLimit))
        ));
        mixer.update_with_delta(Duration::from_millis(500));
        assert_eq!(mixer.voices[&old].player.volume(), 0.75);
        assert_eq!(mixer.voices[&next].player.volume(), 0.25);

        mixer.update_with_delta(Duration::from_millis(1500));
        assert!(!mixer.voices.contains_key(&old));
        assert_eq!(mixer.voices[&next].player.volume(), 1.0);

        mixer.fade_out(next, duration).unwrap();
        mixer.update_with_delta(Duration::from_secs(1));
        assert_eq!(mixer.voices[&next].player.volume(), 0.5);
        mixer.fade_out(next, duration).unwrap();
        assert_eq!(mixer.voices[&next].player.volume(), 0.5);
        mixer.update_with_delta(Duration::from_secs(1));
        assert_eq!(mixer.voices[&next].player.volume(), 0.25);
        mixer.update_with_delta(Duration::MAX);
        assert!(!mixer.voices.contains_key(&next));
    }
}
