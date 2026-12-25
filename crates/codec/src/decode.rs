//! Decodes lossless files.
//!
//! Everything else only knows [`Decode`], so that a decoder can be replaced.

use crate::Error;

#[expect(unsafe_code, reason = "libFLAC is a C library")]
mod flac;
mod other;

/// What kind of sound a file has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    /// Samples per second.
    pub sample_rate: u32,
    /// 2 for stereo. Never 0.
    pub channels: u8,
}

/// Reads the sound from a file, piece by piece.
pub trait Decode {
    /// What kind of sound it is. This never changes within a file.
    fn format(&self) -> Format;

    /// Replaces the content of `samples` with the next piece, from -1 to 1.
    ///
    /// The channels take turns, in the order that WAV files use. A piece can be
    /// empty. Returns `false` at the end, and only if nothing was missing.
    ///
    /// # Errors
    ///
    /// If the file is damaged or incomplete.
    fn read(&mut self, samples: &mut Vec<f32>) -> Result<bool, Error>;
}

/// Finds a decoder for a whole file. Its content decides, not its name.
///
/// # Errors
///
/// If the file is damaged, or not a lossless format that we know.
pub fn open(file: Vec<u8>) -> Result<Box<dyn Decode>, Error> {
    if is_flac(&file) {
        Ok(Box::new(flac::Decoder::new(file)?))
    } else {
        Ok(Box::new(other::Decoder::new(file)?))
    }
}

/// Decodes all of a file, to find out whether it's damaged. Its checksum has to be right,
/// if it has one. If a FLAC file has none, this returns what it should be.
///
/// # Errors
///
/// If the file is damaged, or not a lossless format that we know.
pub fn check(file: Vec<u8>) -> Result<Option<[u8; 16]>, Error> {
    let mut samples = Vec::new();
    if is_flac(&file) {
        let mut decoder = flac::Decoder::new(file)?;
        while decoder.read(&mut samples)? {}
        return Ok(decoder.missing_md5());
    }
    let mut decoder = other::Decoder::new(file)?;
    while decoder.read(&mut samples)? {}
    Ok(None)
}

/// Some programs put ID3 tags in front, which don't belong there.
fn is_flac(file: &[u8]) -> bool {
    let mut file = file;
    while let [b'I', b'D', b'3', _, _, flags, a, b, c, d, ..] = *file {
        let size = [a, b, c, d]
            .iter()
            .fold(0, |size, &byte| size << 7 | usize::from(byte & 0x7f));
        let footer = if flags & 0x10 == 0 { 0 } else { 10 };
        file = file.get(10 + size + footer..).unwrap_or_default();
    }
    file.starts_with(b"fLaC")
}
