use std::{
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use rodio::{Decoder, Source};

use super::AudioPlaybackError;

/// A file-backed Ogg Vorbis stream. Each voice opens and decodes its own stream
/// on demand. The file must remain available while it plays.
#[derive(Clone, Debug)]
pub struct AudioStream(PathBuf);

impl AudioStream {
    /// Validate the stream without loading the complete file into memory.
    pub fn from_ogg_file(path: impl AsRef<Path>) -> Result<Self, AudioPlaybackError> {
        let stream = Self(path.as_ref().to_owned());
        stream.source(false)?;
        Ok(stream)
    }

    #[cfg(test)]
    pub(super) fn missing_fixture() -> Self {
        Self(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/audio-2/missing.ogg"))
    }

    pub(super) fn source(
        &self,
        looped: bool,
    ) -> Result<Box<dyn Source + Send>, AudioPlaybackError> {
        let mut reader = BufReader::new(File::open(&self.0)?);
        if !has_vorbis_header(&mut reader)? {
            return Err(AudioPlaybackError::InvalidVorbisStream);
        }
        reader.seek(SeekFrom::Start(0))?;
        let decoder = Decoder::builder().with_data(reader).with_hint("ogg");
        if looped {
            Ok(Box::new(decoder.build_looped()?))
        } else {
            Ok(Box::new(decoder.build()?))
        }
    }
}

fn has_vorbis_header(reader: &mut impl Read) -> std::io::Result<bool> {
    let mut page_header = [0; 27];
    if !read_header(reader, &mut page_header)? {
        return Ok(false);
    }
    let segments = usize::from(page_header[26]);
    if &page_header[..5] != b"OggS\x00" || page_header[5] != 2 || segments == 0 {
        return Ok(false);
    }

    let mut sizes = [0; 255];
    if !read_header(reader, &mut sizes[..segments])? || sizes[0] != 30 {
        return Ok(false);
    }

    let mut packet_signature = [0; 7];
    Ok(read_header(reader, &mut packet_signature)? && &packet_signature == b"\x01vorbis")
}

fn read_header(reader: &mut impl Read, bytes: &mut [u8]) -> std::io::Result<bool> {
    match reader.read_exact(bytes) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(error),
    }
}
