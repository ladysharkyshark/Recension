//! Reads the metadata of FLAC files without losing anything.
//!
//! A FLAC file is the word `fLaC`, some metadata blocks, and then the sound.
//! Each block has a type and a size, so uninteresting ones are easy to skip.
//! That includes pictures, which can be larger than everything else together.
//!
//! The format is described in [RFC 9639](https://www.rfc-editor.org/rfc/rfc9639.html).

use std::borrow::Cow;
use std::io::{self, BufReader, Cursor, Read, Seek};
use std::time::Duration;

use lofty::picture::PictureInformation;
use recension_core::tags::{Entry, Tags};
use recension_core::track::{Audio, Codec};

use crate::{Contents, Error, comments, id3};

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
const PADDING: u8 = 1;
const APPLICATION: u8 = 2;
/// What `flac --keep-foreign-metadata` calls its [`APPLICATION`] blocks.
const FOREIGN: [&[u8]; 3] = [b"riff", b"aiff", b"w64 "];
const SEEK_TABLE: u8 = 3;
const COMMENTS: u8 = 4;
const CUE_SHEET: u8 = 5;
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
                add_comments(&block, &mut entries);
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

/// Reads a block with comments, and returns the name of the encoder.
fn add_comments<'a>(block: &'a [u8], entries: &mut Vec<Entry>) -> &'a [u8] {
    let comments = comments::parse(block);
    entries.extend(comments.entries);
    // Some programs fill up the block with zeros.
    if comments.rest.iter().any(|&byte| byte != 0) {
        entries.push(Entry::Malformed(comments.rest.to_vec()));
    }
    comments.encoder
}

/// Writes the checksum of the sound into a FLAC file. Everything else stays the same.
///
/// # Errors
///
/// If it's damaged, or isn't FLAC.
pub fn set_md5(file: &mut [u8], md5: [u8; 16]) -> Result<(), Error> {
    let mut start = BufReader::new(Cursor::new(&*file));
    if find_start(&mut start)?.is_none() || bytes::<4>(&mut start)? != [0, 0, 0, 34] {
        return Err(Damage::BadStreamInfo.into());
    }
    // It's at the end of the block.
    let position = start.stream_position()? as usize + 18;
    let old = file.get_mut(position..position + 16);
    old.ok_or(Damage::CutOff)?.copy_from_slice(&md5);
    Ok(())
}

/// Replaces the comments of a FLAC file, and moves the pictures of a stray ID3 tag
/// into the file proper. Returns `None` if this isn't FLAC.
///
/// The sound and all other metadata stay the way they are.
pub(crate) fn retag(file: &[u8], tags: &Tags) -> Result<Option<Vec<u8>>, Error> {
    /// Leaves room for a few more tags, so that other programs can add some without
    /// writing the whole file again.
    const ROOM: usize = 4096;

    let mut start = BufReader::new(Cursor::new(file));
    if find_start(&mut start)?.is_none() {
        return Ok(None);
    }
    let id3 = id3::stray(file)?;

    let (all, rest) = blocks(&file[start.stream_position()? as usize..])?;
    let mut encoder = None;
    let mut blocks = Vec::new();
    for (kind, block) in all {
        match kind {
            COMMENTS => encoder = encoder.or(Some(add_comments(block, &mut Vec::new()))),
            PADDING => {}
            kind => blocks.push((kind, Cow::Borrowed(block))),
        }
    }

    let pictures = id3.pictures().filter(|picture| {
        let has_same = |(kind, block): &(u8, Cow<[u8]>)| {
            *kind == PICTURE && self::picture(block).is_some_and(|(_, old)| old == picture.data())
        };
        !blocks.iter().any(has_same)
    });
    let pictures: Vec<_> = pictures
        .map(|picture| picture.as_flac_bytes(PictureInformation::default(), false))
        .collect();
    let comments = comments::build(encoder.unwrap_or_default(), tags.entries())?;
    // The description of the sound has to stay in front.
    blocks.insert(1.min(blocks.len()), (COMMENTS, comments.into()));
    blocks.extend(pictures.into_iter().map(|block| (PICTURE, block.into())));
    blocks.push((PADDING, vec![0; ROOM].into()));

    let mut new = Vec::with_capacity(file.len() + 2 * ROOM);
    write(&mut new, &blocks)?;
    new.extend(&rest[..rest.len() - id3.end.len()]);
    Ok(Some(new))
}

/// Splits what comes after `fLaC` into the metadata blocks, with their types, and the
/// sound.
#[expect(clippy::type_complexity, reason = "it's only used here")]
fn blocks(mut rest: &[u8]) -> Result<(Vec<(u8, &[u8])>, &[u8]), Error> {
    let mut blocks = Vec::new();
    loop {
        let [first, length @ ..] = bytes::<4>(&mut rest)?;
        let length = u32::from_be_bytes([0, length[0], length[1], length[2]]);
        let (block, after) = rest
            .split_at_checked(length as usize)
            .ok_or(Damage::CutOff)?;
        rest = after;
        blocks.push((first & 0x7f, block));
        if first & 0x80 != 0 {
            return Ok((blocks, rest));
        }
    }
}

/// Writes everything that comes before the sound.
fn write(file: &mut Vec<u8>, blocks: &[(u8, Cow<'_, [u8]>)]) -> Result<(), Error> {
    file.extend(b"fLaC");
    for (index, (kind, block)) in blocks.iter().enumerate() {
        let last = u8::from(index == blocks.len() - 1) << 7;
        if block.len() >= 1 << 24 {
            return Err(Error::Unsupported("the tags are too large"));
        }
        file.push(kind | last);
        file.extend(&(block.len() as u32).to_be_bytes()[1..]);
        file.extend(&**block);
    }
    Ok(())
}

/// Adds the metadata of `old`, which can have any format, to a new FLAC file. Leaves out
/// what describes the old sound, and the tags. An ID3 tag comes along the way it is.
pub(crate) fn move_metadata(old: &[u8], new: &[u8]) -> Result<Vec<u8>, Error> {
    let mut start = BufReader::new(Cursor::new(new));
    if find_start(&mut start)?.is_none() {
        return Err(Error::Unsupported("the new file isn't FLAC"));
    }
    let (all, sound) = blocks(&new[start.stream_position()? as usize..])?;
    let is_new = |kind| matches!(kind, STREAM_INFO | COMMENTS);
    let mut kept: Vec<_> = all
        .into_iter()
        .filter(|(kind, _)| is_new(*kind))
        .map(|(kind, block)| (kind, Cow::Borrowed(block)))
        .collect();

    let mut file = Vec::with_capacity(old.len());
    let mut start = BufReader::new(Cursor::new(old));
    if find_start(&mut start)?.is_some() {
        let position = start.stream_position()? as usize;
        file.extend(&old[..position - b"fLaC".len()]);
        let (all, _) = blocks(&old[position..])?;
        let rate = |block: &[u8]| Some(stream_info(block.try_into().ok()?).ok()?.sample_rate);
        let has_same_rate = rate(all[0].1) == rate(&kept[0].1);
        for (kind, block) in all {
            match kind {
                STREAM_INFO | PADDING | SEEK_TABLE | COMMENTS => {}
                // Parts of the WAV or AIFF file that it was made from.
                APPLICATION if FOREIGN.iter().any(|id| block.starts_with(id)) => {}
                // It counts samples, and there are fewer now.
                CUE_SHEET if !has_same_rate => {
                    return Err(Error::Unsupported("a cue sheet inside of the file"));
                }
                kind => kept.push((kind, block.into())),
            }
        }
    } else {
        start.rewind()?;
        for picture in crate::other::pictures(start)? {
            let block = picture.as_flac_bytes(PictureInformation::default(), false);
            kept.push((PICTURE, block.into()));
        }
    }
    write(&mut file, &kept)?;
    file.extend(sound);
    Ok(file)
}
