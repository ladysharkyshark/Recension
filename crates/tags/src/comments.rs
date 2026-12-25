//! The comments that FLAC and Ogg files use as tags.
//!
//! They are the name of the encoder, the number of comments, and the comments.
//! Every text has its size in front. The [specification][spec] is short.
//!
//! [spec]: https://www.xiph.org/vorbis/doc/v-comment.html

use recension_core::tags::Entry;

use crate::Error;

/// The comments of one file.
#[derive(Default)]
pub(crate) struct Comments<'a> {
    /// The name of the program that encoded the sound.
    pub(crate) encoder: &'a [u8],
    pub(crate) entries: Vec<Entry>,
    /// What comes after the comments.
    pub(crate) rest: &'a [u8],
}

/// Reads comments. Damaged ones become [`Entry::Malformed`].
pub(crate) fn parse(block: &[u8]) -> Comments<'_> {
    let mut rest = block;
    let mut start = || Some((sized(&mut rest)?, number(&mut rest)?));
    let Some((encoder, count)) = start() else {
        return Comments {
            entries: vec![Entry::Malformed(rest.to_vec())],
            ..Comments::default()
        };
    };
    let mut entries = Vec::new();
    for _ in 0..count {
        let Some(comment) = sized(&mut rest) else {
            // A size is wrong, so there is no telling where the next one starts.
            entries.push(Entry::Malformed(rest.to_vec()));
            rest = &[];
            break;
        };
        entries.push(parse_comment(comment));
    }
    Comments {
        encoder,
        entries,
        rest,
    }
}

/// The opposite of [`parse`].
pub(crate) fn build<'a>(
    encoder: &[u8],
    entries: impl IntoIterator<Item = &'a Entry>,
) -> Result<Vec<u8>, Error> {
    let size = |bytes: &[u8]| {
        let size = u32::try_from(bytes.len());
        size.map_err(|_| Error::Unsupported("the tags are too large"))
    };
    let mut block = size(encoder)?.to_le_bytes().to_vec();
    block.extend(encoder);
    let count_at = block.len();
    block.extend([0; 4]);
    let mut count = 0_u32;
    for entry in entries {
        let comment = match entry {
            Entry::Field { name, value } => format!("{name}={value}").into_bytes(),
            Entry::Malformed(bytes) => bytes.clone(),
        };
        block.extend(size(&comment)?.to_le_bytes());
        block.extend(comment);
        count += 1;
    }
    block[count_at..count_at + 4].copy_from_slice(&count.to_le_bytes());
    Ok(block)
}

fn parse_comment(comment: &[u8]) -> Entry {
    let parse = || {
        let (name, value) = str::from_utf8(comment).ok()?.split_once('=')?;
        let is_valid = !name.is_empty() && name.bytes().all(|b| matches!(b, 0x20..=0x7d));
        is_valid.then(|| Entry::Field {
            name: name.into(),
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
