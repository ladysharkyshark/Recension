//! Reads and writes the tags in Ogg files: Opus, Vorbis and Speex.
//!
//! The first packet describes the sound, the second has the comments, and Vorbis has
//! a third one with tables. After those comes the sound, on pages of its own.

use std::io::{Cursor, Read, Seek};

use ogg_pager::{Packets, Page, paginate};
use recension_core::tags::{Entry, Tags};

use crate::comments::{self, Comments};
use crate::{Error, flac};

/// Which codec is in an Ogg file.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Opus,
    Vorbis,
    Speex,
}

impl Kind {
    /// What the packet with the comments starts with.
    fn magic(self) -> &'static [u8] {
        match self {
            Self::Opus => b"OpusTags",
            Self::Vorbis => b"\x03vorbis",
            Self::Speex => b"",
        }
    }
}

/// Pictures are comments too, but we don't treat them as tags.
fn is_picture(entry: &Entry) -> bool {
    let names = ["METADATA_BLOCK_PICTURE", "COVERART", "COVERARTMIME"];
    matches!(entry, Entry::Field { name, .. } if names.iter().any(|n| n.eq_ignore_ascii_case(name)))
}

/// Reads the comments, and whether there's a picture.
pub(crate) fn read<R: Read + Seek>(file: &mut R, kind: Kind) -> Result<(Tags, bool), Error> {
    let (packets, _) = Packets::read_count(file, 2)?;
    let comments = parse(packets.get(1).unwrap_or_default(), kind)?;
    let has_picture = comments.entries.iter().any(is_picture);
    let tags = comments.entries.into_iter().filter(|e| !is_picture(e));
    Ok((tags.collect(), has_picture))
}

fn parse(packet: &[u8], kind: Kind) -> Result<Comments<'_>, Error> {
    let block = packet.strip_prefix(kind.magic());
    Ok(comments::parse(block.ok_or(flac::Damage::BadBlock)?))
}

/// Replaces the comments, except for pictures. The other packets stay the way they are.
pub(crate) fn retag(file: &[u8], tags: &Tags, kind: Kind) -> Result<Vec<u8>, Error> {
    const UNUSUAL: Error = Error::Unsupported("an Ogg file with an unusual structure");
    const DAMAGED: Error = Error::Unsupported("a damaged Ogg file");

    let mut cursor = Cursor::new(file);
    let first = Page::read(&mut cursor)?;
    let serial = first.header().stream_serial;
    let headers_start = cursor.position();
    let count = if kind == Kind::Vorbis { 2 } else { 1 };
    let (mut headers, sound) = Packets::read_count(&mut cursor, count)?;
    if sound.is_some() {
        return Err(UNUSUAL);
    }
    let headers_end = cursor.position();

    let old = parse(headers.get(0).unwrap_or_default(), kind)?;
    let pictures = old.entries.iter().filter(|entry| is_picture(entry));
    let comments = comments::build(old.encoder, tags.entries().iter().chain(pictures))?;
    let mut packet = [kind.magic(), &comments, old.rest].concat();
    if kind == Kind::Vorbis && old.rest.is_empty() {
        // Vorbis wants this bit at the end.
        packet.push(1);
    }
    headers.set(0, packet);

    let mut new = Vec::with_capacity(file.len() + 4096);
    new.extend(&file[..headers_start as usize]);
    let mut pages = paginate(&headers, serial, 0, 0)?;
    for (page, number) in pages.iter_mut().zip(1..) {
        page.header_mut().sequence_number = first.header().sequence_number.wrapping_add(number);
        page.gen_crc();
        new.extend(page.as_bytes());
    }
    let new_count = pages.len() as u32;

    cursor.set_position(headers_start);
    let mut old_count = 0_u32;
    while cursor.position() < file.len() as u64 {
        let is_sound = cursor.position() >= headers_end;
        let mut page = Page::read(&mut cursor)?;
        let checksum = page.header().checksum();
        page.gen_crc();
        // Writing a new checksum would hide the damage.
        if page.header().checksum() != checksum {
            return Err(DAMAGED);
        }
        let is_ours = page.header().stream_serial == serial;
        if is_sound {
            if is_ours {
                let number = &mut page.header_mut().sequence_number;
                *number = number.wrapping_sub(old_count).wrapping_add(new_count);
                page.gen_crc();
            }
            new.extend(page.as_bytes());
        } else if is_ours {
            old_count += 1;
        } else {
            return Err(UNUSUAL);
        }
    }
    Ok(new)
}
