use std::{error::Error, path::Path};

use game_engine::{AssetStore, AudioClip, AudioMixer, PlaybackSettings};

pub struct Audio {
    mixer: AudioMixer,
    impact: AudioClip,
    journal: AudioClip,
}

impl Audio {
    pub fn new(resources: &Path) -> Result<Self, Box<dyn Error>> {
        let mut assets = AssetStore::new(resources.to_path_buf());
        let impact = assets.load("impact.wav")?;
        let journal = assets.load("journal.wav")?;
        Ok(Self {
            mixer: AudioMixer::new()?,
            impact: AudioClip::from_asset(&assets, impact)?,
            journal: AudioClip::from_asset(&assets, journal)?,
        })
    }

    pub fn update(&mut self, impact: bool, journal: bool) {
        self.mixer.update();
        for (play, clip) in [(impact, &self.impact), (journal, &self.journal)] {
            if play && let Err(error) = self.mixer.play(clip, PlaybackSettings::default()) {
                eprintln!("Night Shift sound: {error}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gameplay_effects_decode_from_packaged_resources() {
        let mut assets = AssetStore::new(Path::new("resources").to_path_buf());
        for path in ["impact.wav", "journal.wav"] {
            let asset = assets.load(path).unwrap();
            AudioClip::from_asset(&assets, asset).unwrap();
        }
    }
}
