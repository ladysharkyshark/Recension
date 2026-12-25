//! Reads and writes ID3 tags.
//!
//! lofty takes them apart and puts them together. It keeps only one of two equal
//! frames and skips broken ones, so this refuses to change a tag where that happens.

use std::io::Cursor;

use lofty::TextEncoding::UTF8;
use lofty::config::{ParseOptions, ParsingMode, WriteOptions};
use lofty::file::AudioFile;
use lofty::flac::FlacFile;
use lofty::id3::v1::GENRES;
use lofty::id3::v2::{
    CommentFrame, ExtendedTextFrame, Frame, FrameId, Id3v2Tag, KeyValueFrame, TextInformationFrame,
    TimestampFrame, UniqueFileIdentifierFrame, UnsynchronizedTextFrame, UrlLinkFrame,
};
use lofty::picture::Picture;
use lofty::tag::TagExt;
use lofty::tag::items::{Timestamp, UNKNOWN_LANGUAGE};
use recension_core::tags::{Entry, Tags};

use crate::Error;
use crate::names::{Format, PAIRS, allowed};

/// The owner of `UFID` frames with a recording's ID.
const MUSICBRAINZ: &str = "http://musicbrainz.org";
/// Separates several values in the same frame.
const SEPARATOR: char = '\0';
/// Comments with a description look like `COMMENT:description`, as in Picard.
const DESCRIBED: &str = "COMMENT:";
/// Its values look like `Brian Eno (synthesizer)`.
const PERFORMER: &str = "PERFORMER";

/// What the frames mean, with the names from FLAC. Things that aren't tags, like
/// pictures and settings of other programs, are left out.
pub(crate) fn fields(tag: &Id3v2Tag) -> Tags {
    let mut tags = Tags::default();
    for frame in tag {
        for (name, value) in meaning(frame) {
            tags.push(name, value);
        }
    }
    tags
}

fn meaning(frame: &Frame<'_>) -> Vec<(String, String)> {
    let all = |name: &str, text: &str| {
        let values = text.split(SEPARATOR).filter(|value| !value.is_empty());
        values.map(|value| (name.into(), value.into())).collect()
    };
    match frame {
        Frame::Text(frame) => match (frame.id().as_str(), &*frame.value) {
            ("TCON", text) => {
                let mut tag = Id3v2Tag::new();
                tag.insert(Frame::Text(TextInformationFrame::new(
                    FrameId::Valid("TCON".into()),
                    UTF8,
                    text.to_owned(),
                )));
                let genres = tag.genres().into_iter().flatten();
                genres.map(|name| ("GENRE".into(), name.into())).collect()
            }
            (id, text) => {
                let Some(name) = Format::Id3.common(id) else {
                    return Vec::new();
                };
                let Some((_, total_name)) = PAIRS.iter().find(|(number, _)| *number == name) else {
                    return all(name, text);
                };
                let (number, total) = text.split_once('/').unwrap_or((text, ""));
                [all(name, number), all(total_name, total)].concat()
            }
        },
        Frame::Timestamp(frame) => match Format::Id3.common(frame.id().as_str()) {
            Some(name) => vec![(name.into(), frame.timestamp.to_string())],
            None => Vec::new(),
        },
        Frame::UserText(frame) if !frame.description.is_empty() => {
            let name = Format::Id3.common(&frame.description);
            let name = name.map_or_else(|| allowed(&frame.description), Into::into);
            all(&name, &frame.content)
        }
        Frame::Url(frame) => match Format::Id3.common(frame.id().as_str()) {
            Some(name) => all(name, frame.url()),
            None => Vec::new(),
        },
        Frame::UniqueFileIdentifier(frame) if frame.owner == MUSICBRAINZ => {
            let id = String::from_utf8_lossy(&frame.identifier);
            all("MUSICBRAINZ_TRACKID", &id)
        }
        Frame::Comment(frame) if frame.description.is_empty() => all("COMMENT", &frame.content),
        Frame::Comment(frame) => all(
            &allowed(&format!("{DESCRIBED}{}", frame.description)),
            &frame.content,
        ),
        Frame::UnsynchronizedText(frame) => all("LYRICS", &frame.content),
        Frame::KeyValue(frame) => {
            let credits = frame.key_value_pairs.iter();
            let credits = credits.filter(|(_, name)| !name.is_empty());
            credits
                .map(|(role, name)| credit(frame.id().as_str(), role, name))
                .collect()
        }
        _ => Vec::new(),
    }
}

/// The roles in [`PRODUCTION`] frames, and what FLAC calls them.
const ROLES: [(&str, &str); 5] = [
    ("arranger", "ARRANGER"),
    ("engineer", "ENGINEER"),
    ("producer", "PRODUCER"),
    ("DJ-mix", "DJMIXER"),
    ("mix", "MIXER"),
];
/// The frame with everyone who worked on a song.
const PRODUCTION: &str = "TIPL";
/// The frame with the musicians, and what they play.
const MUSICIANS: &str = "TMCL";

/// The field for someone who's credited in the frame `id`. Everyone in there without
/// a field of their own is a performer, because the older ID3v2.3 has one frame for
/// everyone.
fn credit(id: &str, role: &str, name: &str) -> (String, String) {
    match ROLES.iter().find(|(other, _)| *other == role) {
        Some((_, field)) if id == PRODUCTION => ((*field).into(), name.into()),
        _ if role.is_empty() => (PERFORMER.into(), name.into()),
        _ => (PERFORMER.into(), format!("{name} ({role})")),
    }
}

fn is_credit(field: &str) -> bool {
    uncredit(field, "").is_some()
}

/// The opposite of [`credit`]: the frame and the role for a field, and the name.
fn uncredit(field: &str, value: &str) -> Option<(&'static str, String, String)> {
    if field.eq_ignore_ascii_case(PERFORMER) {
        // Roles can have parentheses of their own, like `drums (drum set)`.
        let mut open = 0;
        let start = value.rfind(|c| {
            open += i32::from(c == ')') - i32::from(c == '(');
            c == '(' && open == 0
        });
        let parts = value.strip_suffix(')').zip(start);
        let parts = parts.and_then(|(rest, start)| {
            let name = rest[..start].strip_suffix(' ')?;
            Some((name, &rest[start + 1..]))
        });
        let (name, role) = parts
            .filter(|(name, _)| !name.is_empty())
            .unwrap_or((value, ""));
        return Some((MUSICIANS, role.into(), name.into()));
    }
    let (role, _) = ROLES
        .iter()
        .find(|(_, other)| other.eq_ignore_ascii_case(field))?;
    Some((PRODUCTION, (*role).into(), value.into()))
}

/// Replaces the fields with the names in `changed`, in the ID3 tag at the start of a
/// file. The rest of the file and the other frames stay the way they are.
pub(crate) fn retag(file: &[u8], tags: &Tags, changed: &[String]) -> Result<Vec<u8>, Error> {
    let mut changed = changed.to_vec();
    if changed.iter().any(|name| is_credit(name)) {
        // They share frames, so all of them are written again.
        let credits = ROLES.iter().map(|(_, field)| *field).chain([PERFORMER]);
        changed.retain(|name| !is_credit(name));
        changed.extend(credits.map(str::to_owned));
    }
    let is_changed = |name: &str| changed.iter().any(|other| other.eq_ignore_ascii_case(name));
    let (mut tag, sound) = split(file)?;
    // Otherwise, lofty would write some of the old tag's peculiarities again.
    tag.set_flags(Default::default());

    tag.retain(|frame| !meaning(frame).iter().any(|(name, _)| is_changed(name)));
    let (mut production, mut musicians) = (Vec::new(), Vec::new());
    for name in &changed {
        if PAIRS
            .iter()
            .any(|(_, total)| total.eq_ignore_ascii_case(name))
        {
            continue;
        }
        if is_credit(name) {
            for (id, role, name) in tags.named(name).filter_map(|value| uncredit(name, value)) {
                let credits = if id == PRODUCTION {
                    &mut production
                } else {
                    &mut musicians
                };
                credits.push((role.into(), name.into()));
            }
            continue;
        }
        let mut value = tags
            .named(name)
            .collect::<Vec<_>>()
            .join(&SEPARATOR.to_string());
        if let Some((_, total)) = PAIRS
            .iter()
            .find(|(number, _)| number.eq_ignore_ascii_case(name))
            && let Some(total) = tags.named(total).next()
        {
            value = format!("{value}/{total}");
        }
        if !value.is_empty() {
            tag.insert(frame(name, value));
        }
    }
    for (id, credits) in [(PRODUCTION, production), (MUSICIANS, musicians)] {
        if !credits.is_empty() {
            let id = FrameId::Valid(id.into());
            tag.insert(Frame::KeyValue(KeyValueFrame::new(id, UTF8, credits)));
        }
    }

    let mut new = Vec::with_capacity(file.len() + 4096);
    tag.dump_to(&mut new, WriteOptions::new())?;
    new.extend(sound);
    if !old_tag(sound).is_empty() {
        // Otherwise, what's gone would still be in there.
        let start = new.len() - 128;
        let gone = changed
            .iter()
            .filter(|name| tags.named(name).next().is_none());
        gone.for_each(|name| clear_old_field(&mut new[start..], name));
    }

    let (after, _) = split(&new)?;
    let is_same = |(a, b): (&Frame, &Frame)| {
        let pictures_match = match (a, b) {
            (Frame::Picture(a), Frame::Picture(b)) => a.picture == b.picture,
            _ => true,
        };
        // Their `==` only compares what they're called.
        pictures_match && format!("{a:?}") == format!("{b:?}")
    };
    if tag.len() != after.len() || !(&tag).into_iter().zip(&after).all(is_same) {
        return Err(Error::Unsupported("an ID3 tag we can't write"));
    }
    Ok(new)
}

fn frame(name: &str, value: String) -> Frame<'static> {
    let own = Format::Id3.own(name).unwrap_or(name);
    let id = || FrameId::Valid(own.to_owned().into());
    match own {
        "COMM" => Frame::Comment(CommentFrame::new(UTF8, UNKNOWN_LANGUAGE, "", value)),
        "USLT" => Frame::UnsynchronizedText(UnsynchronizedTextFrame::new(
            UTF8,
            UNKNOWN_LANGUAGE,
            "",
            value,
        )),
        "UFID" => Frame::UniqueFileIdentifier(UniqueFileIdentifierFrame::new(
            MUSICBRAINZ,
            value.into_bytes(),
        )),
        // There can only be one address.
        "WCOP" | "WOAR" if value.is_ascii() && !value.contains(SEPARATOR) => {
            Frame::Url(UrlLinkFrame::new(id(), value))
        }
        "TDRC" | "TDOR" | "TDRL" => match value.parse::<Timestamp>() {
            Ok(time) if time.to_string() == value => {
                Frame::Timestamp(TimestampFrame::new(id(), UTF8, time))
            }
            _ => Frame::Text(TextInformationFrame::new(id(), UTF8, value)),
        },
        "WCOP" | "WOAR" => Frame::UserText(ExtendedTextFrame::new(UTF8, name.to_owned(), value)),
        // `WORK` and `ASIN` have four letters too, but aren't frames.
        _ if own.len() == 4 && Format::Id3.common(own) != Some(own) && own != name => {
            Frame::Text(TextInformationFrame::new(id(), UTF8, value))
        }
        _ => match name.strip_prefix(DESCRIBED) {
            Some(description) => Frame::Comment(CommentFrame::new(
                UTF8,
                UNKNOWN_LANGUAGE,
                description.to_owned(),
                value,
            )),
            None => Frame::UserText(ExtendedTextFrame::new(UTF8, own.to_owned(), value)),
        },
    }
}

/// The ID3 tags in a FLAC file, where they don't belong.
pub(crate) struct Stray<'a> {
    start: Id3v2Tag,
    /// The old kind, which is the last 128 bytes of a file.
    pub(crate) end: &'a [u8],
}

impl Stray<'_> {
    pub(crate) fn pictures(&self) -> impl Iterator<Item = &Picture> {
        (&self.start).into_iter().filter_map(|frame| match frame {
            Frame::Picture(frame) => Some(&*frame.picture),
            _ => None,
        })
    }

    /// The fields that `tags` doesn't have.
    pub(crate) fn missing_from(&self, tags: &Tags) -> Tags {
        let mut missing = Tags::default();
        for fields in [fields(&self.start), old_fields(self.end)] {
            let known = missing.clone();
            for entry in fields.entries() {
                if let Entry::Field { name, value } = entry
                    && tags.named(name).chain(known.named(name)).next().is_none()
                {
                    missing.push(name.clone(), value);
                }
            }
        }
        missing
    }
}

/// Finds ID3 tags in a FLAC file.
pub(crate) fn stray(file: &[u8]) -> Result<Stray<'_>, Error> {
    let (start, rest) = split(file)?;
    let end = old_tag(rest);
    Ok(Stray { start, end })
}

/// Finds the old kind of tag at the end of a file. It's empty if there is none.
fn old_tag(file: &[u8]) -> &[u8] {
    let end = &file[file.len().saturating_sub(128)..];
    // Sound can look like this by accident. That it also has something like a year in
    // this place, and a clean title, is out of the question.
    let is_text = |byte: &u8| *byte == 0 || *byte >= b' ';
    let is_tag = end.len() == 128
        && end.starts_with(b"TAG")
        && end[3..93].iter().all(is_text)
        && end[93..97]
            .iter()
            .all(|byte| matches!(byte, 0 | b' ' | b'0'..=b'9'));
    if is_tag { end } else { &[] }
}

/// Removes a field from the old kind of tag. The others stay the way they are.
fn clear_old_field(tag: &mut [u8], name: &str) {
    // Where the comment ends early, the number comes after it.
    let has_number = tag[125] == 0 && tag[126] != 0;
    let place = match &*name.to_ascii_uppercase() {
        "TITLE" => 3..33,
        "ARTIST" => 33..63,
        "ALBUM" => 63..93,
        "DATE" => 93..97,
        "COMMENT" if has_number => 97..125,
        "COMMENT" => 97..127,
        "TRACKNUMBER" if has_number => 126..127,
        "GENRE" => {
            // The number for no genre.
            tag[127] = 255;
            return;
        }
        _ => return,
    };
    tag[place].fill(0);
}

/// Reads the old kind of tag, which has a fixed place for everything.
fn old_fields(tag: &[u8]) -> Tags {
    let mut tags = Tags::default();
    if tag.is_empty() {
        return tags;
    }
    let mut add = |name: &str, bytes: &[u8]| {
        // It's Latin-1, where bytes are the same as in Unicode.
        let text = bytes.iter().take_while(|&&byte| byte != 0);
        let text: String = text.map(|&byte| char::from(byte)).collect();
        if !text.trim().is_empty() {
            tags.push(name, text.trim());
        }
    };
    add("TITLE", &tag[3..33]);
    add("ARTIST", &tag[33..63]);
    add("ALBUM", &tag[63..93]);
    add("DATE", &tag[93..97]);
    add("COMMENT", &tag[97..127]);
    if tag[125] == 0 && tag[126] != 0 {
        add("TRACKNUMBER", tag[126].to_string().as_bytes());
    }
    if let Some(genre) = GENRES.get(usize::from(tag[127])) {
        add("GENRE", genre.as_bytes());
    }
    tags
}

/// Reads the ID3 tags at the start of a file, and returns what comes after them.
fn split(file: &[u8]) -> Result<(Id3v2Tag, &[u8]), Error> {
    const REPEATED: Error = Error::Unsupported("a damaged ID3 tag, or one that repeats itself");
    let mut all = Id3v2Tag::new();
    let mut rest = file;
    while let [b'I', b'D', b'3', _, _, flags, size @ ..] = rest
        && let Some((size, _)) = size.split_first_chunk()
    {
        let footer = if flags & 0x10 == 0 { 0 } else { 10 };
        let (tag, after) = rest
            .split_at_checked(10 + synchsafe(*size) + footer)
            .ok_or(REPEATED)?;
        let frames = count(&tag[..tag.len() - footer]).ok_or(REPEATED)?;
        if parse(tag, false)?.len() != frames {
            return Err(REPEATED);
        }
        for frame in parse(tag, true)? {
            if all.insert(frame).is_some() {
                return Err(REPEATED);
            }
        }
        rest = after;
    }
    Ok((all, rest))
}

/// lofty can only read whole files, so this pretends that `tag` is in a FLAC file.
fn parse(tag: &[u8], is_modern: bool) -> Result<Id3v2Tag, Error> {
    let file = [tag, b"fLaC\x80\0\0\x22", &[0; 34]].concat();
    let options = ParseOptions::new()
        .parsing_mode(ParsingMode::Strict)
        .read_properties(false)
        .implicit_conversions(is_modern);
    let file = FlacFile::read_from(&mut Cursor::new(file), options)?;
    Ok(file.id3v2().cloned().unwrap_or_default())
}

/// How many frames an ID3 tag has.
fn count(tag: &[u8]) -> Option<usize> {
    let (header, body) = tag.split_at_checked(10)?;
    let (version, flags) = (header[3], header[5]);
    let mut body = body.to_vec();
    if flags & 0x80 != 0 && version < 4 {
        // A zero after 255 only keeps old players from mistaking it for sound.
        let mut previous = 0;
        body.retain(|&byte| {
            let is_filler = previous == 0xff && byte == 0;
            previous = byte;
            !is_filler
        });
    }
    let mut rest = &body[..];
    if flags & 0x40 != 0 && version > 2 {
        let size = *rest.first_chunk()?;
        let size = if version == 3 {
            u32::from_be_bytes(size) as usize + 4
        } else {
            synchsafe(size)
        };
        rest = rest.get(size..)?;
    }
    let mut frames = 0;
    while rest.first().is_some_and(|&byte| byte != 0) {
        let (header, size) = match version {
            2 => (
                6,
                u32::from_be_bytes([0, *rest.get(3)?, *rest.get(4)?, *rest.get(5)?]) as usize,
            ),
            3 => (
                10,
                u32::from_be_bytes(*rest.get(4..)?.first_chunk()?) as usize,
            ),
            _ => (10, synchsafe(*rest.get(4..)?.first_chunk()?)),
        };
        rest = rest.get(header..)?.get(size..)?;
        frames += 1;
    }
    Some(frames)
}

/// Reads a number where only seven bits of each byte count.
fn synchsafe(bytes: [u8; 4]) -> usize {
    bytes
        .iter()
        .fold(0, |size, &byte| size << 7 | usize::from(byte & 0x7f))
}
