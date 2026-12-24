//! Reads the metadata of FLAC files without losing anything.
//!
//! A FLAC file is the word `fLaC`, some metadata blocks, and then the sound.
//! Each block has a type and a size, so uninteresting ones are easy to skip.
//! That includes pictures, which can be larger than everything else together.
//!
//! The format is described in [RFC 9639](https://www.rfc-editor.org/rfc/rfc9639.html).

use std::io::{self, BufReader, Read, Seek};
use std::time::Duration;

use recension_core::tags::{Entry, Tags};
use recension_core::track::{Audio, Codec};

use crate::{Contents, Error};

/// How a FLAC file is broken.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Damage {
    /// The file stops in the middle of the metadata, or right after it.
    #[error("the file is cut off")]
    CutOff,
    /// The first block has to describe the sound, and doesn't.
    #[error("the description of the sound is missing or invalid")]
    BadStreamInfo,
    /// There is a block with a type that isn't allowed.
    #[error("the metadata is garbled")]
    BadBlock,
}

const STREAM_INFO: u8 = 0;
const COMMENTS: u8 = 4;
const PICTURE: u8 = 6;
/// The type of a [`PICTURE`], not of a block.
const FRONT_COVER: u32 = 3;
const FORBIDDEN: u8 = 127;

/// Reads a FLAC file from its start, or returns `None` if it's something else.
///
/// `size` is the size of the whole file.
///
/// An ID3 tag in front is reported and skipped. An old ID3v1 tag at the very end
/// isn't, because looking there would cost another seek for every file.
///
/// # Errors
///
/// If the file can't be read or is damaged. Damaged comments aren't an error:
/// they become [`Entry::Malformed`].
pub fn read<R: Read + Seek>(file: &mut BufReader<R>, size: u64) -> Result<Option<Contents>, Error> {
    let Some(has_stray_id3) = find_start(file)? else {
        return Ok(None);
    };

    let mut audio = None;
    let mut has_picture = false;
    let mut entries = Vec::new();
    loop {
        let [first, length @ ..] = bytes::<4>(file)?;
        let is_last = first & 0x80 != 0;
        let kind = first & 0x7f;
        let length = u32::from_be_bytes([0, length[0], length[1], length[2]]);

        match (&audio, kind) {
            (None, STREAM_INFO) if length == 34 => audio = Some(stream_info(bytes(file)?)?),
            (None, _) => return Err(Damage::BadStreamInfo.into()),
            (Some(_), FORBIDDEN) => return Err(Damage::BadBlock.into()),
            (Some(_), COMMENTS) => {
                let mut block = Vec::new();
                file.take(length.into()).read_to_end(&mut block)?;
                if block.len() as u64 != u64::from(length) {
                    return Err(Damage::CutOff.into());
                }
                // There should only be one of these. If there are more, keep all.
                parse_comments(&block, &mut entries);
            }
            (Some(_), _) => {
                has_picture |= kind == PICTURE;
                file.seek_relative(length.into())?;
            }
        }
        if is_last {
            break;
        }
    }

    // Seeking past the end works, so this also catches a cut off picture.
    if file.stream_position()? >= size {
        return Err(Damage::CutOff.into());
    }
    let audio = audio.ok_or(Damage::BadStreamInfo)?;
    Ok(Some(Contents {
        audio: Audio {
            has_picture,
            has_stray_id3,
            ..audio
        },
        tags: Tags::from_iter(entries),
    }))
}

/// Reads the front cover from a FLAC file, or else its first picture.
///
/// The outer `Option` is empty if this isn't FLAC, and the inner one if there's
/// no picture.
///
/// # Errors
///
/// If the file can't be read or is damaged.
pub fn read_cover<R: Read + Seek>(
    file: &mut BufReader<R>,
) -> Result<Option<Option<Vec<u8>>>, Error> {
    if find_start(file)?.is_none() {
        return Ok(None);
    }
    let mut first = None;
    loop {
        let [kind, length @ ..] = bytes::<4>(file)?;
        let is_last = kind & 0x80 != 0;
        let length = u32::from_be_bytes([0, length[0], length[1], length[2]]);
        if kind & 0x7f == PICTURE {
            let mut block = Vec::new();
            file.take(length.into()).read_to_end(&mut block)?;
            // A damaged picture doesn't stop us from finding a good one.
            match picture(&block) {
                Some((FRONT_COVER, image)) => return Ok(Some(Some(image.to_owned()))),
                Some((_, image)) if first.is_none() => first = Some(image.to_owned()),
                _ => {}
            }
        } else {
            file.seek_relative(length.into())?;
        }
        if is_last {
            return Ok(Some(first));
        }
    }
}

/// Section 8.8 of the RFC. Returns the type of the picture and the image.
fn picture(block: &[u8]) -> Option<(u32, &[u8])> {
    fn number(bytes: &mut &[u8]) -> Option<u32> {
        let (number, rest) = bytes.split_first_chunk()?;
        *bytes = rest;
        Some(u32::from_be_bytes(*number))
    }
    fn sized<'a>(bytes: &mut &'a [u8]) -> Option<&'a [u8]> {
        let size = number(bytes)?;
        let (text, rest) = bytes.split_at_checked(size.try_into().ok()?)?;
        *bytes = rest;
        Some(text)
    }
    let mut rest = block;
    let kind = number(&mut rest)?;
    let _media_type = sized(&mut rest)?;
    let _description = sized(&mut rest)?;
    // Width, height, colour depth and number of colours, which are often wrong.
    rest = rest.get(16..)?;
    Some((kind, sized(&mut rest)?))
}

/// Moves past `fLaC` and returns whether there was an ID3 tag before it.
/// Returns `None` if this isn't FLAC.
fn find_start<R: Read + Seek>(file: &mut BufReader<R>) -> Result<Option<bool>, Error> {
    let mut has_id3 = false;
    loop {
        let mut start = [0; 4];
        match file.read_exact(&mut start) {
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            result => result?,
        }
        match &start {
            b"fLaC" => return Ok(Some(has_id3)),
            [b'I', b'D', b'3', _] => {
                has_id3 = true;
                let mut header = [0; 6];
                match file.read_exact(&mut header) {
                    Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
                    result => result?,
                }
                let [_, flags, size @ ..] = header;
                // Only seven bits of each byte count.
                let size = size
                    .iter()
                    .fold(0, |size, &byte| size << 7 | i64::from(byte & 0x7f));
                let footer = if flags & 0x10 == 0 { 0 } else { 10 };
                file.seek_relative(size + footer)?;
            }
            _ => return Ok(None),
        }
    }
}

/// Reads exactly `N` bytes of metadata.
fn bytes<const N: usize>(file: &mut impl Read) -> Result<[u8; N], Error> {
    let mut bytes = [0; N];
    match file.read_exact(&mut bytes) {
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Err(Damage::CutOff.into()),
        result => Ok(result.map(|()| bytes)?),
    }
}

/// Section 8.2 of the RFC.
fn stream_info(block: [u8; 34]) -> Result<Audio, Damage> {
    let (sizes, md5) = block.split_at(18);
    // Four numbers share these eight bytes: 20, 3, 5 and 36 bits.
    let packed = sizes[10..]
        .iter()
        .fold(0, |packed: u64, &byte| packed << 8 | u64::from(byte));
    let sample_rate = (packed >> 44) as u32;
    let channels = (packed >> 41 & 0b111) as u8 + 1;
    let bit_depth = (packed >> 36 & 0b1_1111) as u8 + 1;
    let samples = packed & 0xf_ffff_ffff;

    if sample_rate == 0 || bit_depth < 4 {
        return Err(Damage::BadStreamInfo);
    }
    let rate = u64::from(sample_rate);
    let nanos = samples % rate * 1_000_000_000 / rate;
    let md5: [u8; 16] = md5.try_into().map_err(|_| Damage::BadStreamInfo)?;
    Ok(Audio {
        codec: Codec::Flac,
        sample_rate,
        bit_depth: Some(bit_depth),
        channels,
        duration: Duration::new(samples / rate, nanos as u32),
        // All zeros means that the encoder didn't calculate it.
        md5: (md5 != [0; 16]).then_some(md5),
        has_picture: false,
        has_stray_id3: false,
    })
}

/// Section 8.6 of the RFC.
///
/// A block is the name of the encoder, the number of comments, and the comments.
/// Every text has its size in front.
fn parse_comments(block: &[u8], entries: &mut Vec<Entry>) {
    let mut rest = block;
    let count = sized(&mut rest).and_then(|_encoder| number(&mut rest));
    for _ in 0..count.unwrap_or(0) {
        let Some(comment) = sized(&mut rest) else {
            // A size is wrong, so there is no telling where the next one starts.
            entries.push(Entry::Malformed(rest.to_vec()));
            return;
        };
        entries.push(parse_comment(comment));
    }
    // Some programs fill up the block with zeros.
    if count.is_none() || rest.iter().any(|&byte| byte != 0) {
        entries.push(Entry::Malformed(rest.to_vec()));
    }
}

fn parse_comment(comment: &[u8]) -> Entry {
    let parse = || {
        let (name, value) = str::from_utf8(comment).ok()?.split_once('=')?;
        let is_valid = !name.is_empty() && name.bytes().all(|b| matches!(b, 0x20..=0x7d));
        is_valid.then(|| Entry::Field {
            name: name.to_owned(),
            value: value.to_owned(),
        })
    };
    parse().unwrap_or_else(|| Entry::Malformed(comment.to_vec()))
}

/// Takes a size and that many bytes. If they aren't there, takes nothing.
fn sized<'a>(bytes: &mut &'a [u8]) -> Option<&'a [u8]> {
    let mut rest = *bytes;
    let size = number(&mut rest)?;
    let (text, rest) = rest.split_at_checked(size.try_into().ok()?)?;
    *bytes = rest;
    Some(text)
}

/// Takes a number. Unlike the rest of FLAC, comments are little-endian.
fn number(bytes: &mut &[u8]) -> Option<u32> {
    let (number, rest) = bytes.split_first_chunk()?;
    *bytes = rest;
    Some(u32::from_le_bytes(*number))
}
