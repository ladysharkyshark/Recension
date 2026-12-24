//! Reads and writes the tags in MP4 files.

use std::borrow::Cow;
use std::io::Cursor;

use lofty::config::{ParseOptions, ParsingMode, WriteOptions};
use lofty::file::AudioFile;
use lofty::mp4::{Atom, AtomData, AtomIdent, DataType, Ilst, Mp4File};
use lofty::tag::TagExt;
use recension_core::tags::Tags;

use crate::Error;
use crate::names::{Format, PAIRS, allowed};

/// Everything without a short name goes here.
const ITUNES: &str = "com.apple.iTunes";

/// What the atoms mean, with the names from FLAC. Things that aren't tags are left out.
pub(crate) fn fields(ilst: &Ilst) -> Tags {
    let mut tags = Tags::default();
    for atom in ilst {
        for (name, value) in meaning(atom) {
            tags.push(name, value);
        }
    }
    tags
}

fn meaning(atom: &Atom<'_>) -> Vec<(String, String)> {
    let name = match atom.ident() {
        AtomIdent::Fourcc(name) => {
            let name: String = name.iter().map(|&byte| char::from(byte)).collect();
            Format::Mp4.common(&name).map(Into::into)
        }
        AtomIdent::Freeform { mean, name } if mean == ITUNES => {
            let common = Format::Mp4.common(name);
            Some(common.map_or_else(|| allowed(name), Into::into))
        }
        AtomIdent::Freeform { .. } => None,
    };
    let Some(name) = name else {
        return Vec::new();
    };
    let mut fields = Vec::new();
    for data in atom.data() {
        let value = match data {
            AtomData::UTF8(text) | AtomData::UTF16(text) => text.clone(),
            // This is how iTunes used to say "explicit".
            AtomData::SignedInteger(4) if name == "ITUNESADVISORY" => "1".into(),
            AtomData::SignedInteger(number) => number.to_string(),
            AtomData::UnsignedInteger(number) => number.to_string(),
            AtomData::Bool(value) => u8::from(*value).to_string(),
            AtomData::Unknown { data, .. } => {
                let pair = PAIRS.iter().find(|(number, _)| *number == name);
                if let (Some((number, total)), [_, _, a, b, c, d, ..]) = (pair, &data[..]) {
                    for (name, value) in [(number, [*a, *b]), (total, [*c, *d])] {
                        let value = u16::from_be_bytes(value);
                        if value != 0 {
                            fields.push((name.to_string(), value.to_string()));
                        }
                    }
                }
                continue;
            }
            _ => continue,
        };
        fields.push((name.clone(), value));
    }
    fields
}

/// Replaces the fields with the names in `changed`. The sound and the other atoms
/// stay the way they are.
pub(crate) fn retag(file: &[u8], tags: &Tags, changed: &[String]) -> Result<Vec<u8>, Error> {
    let is_changed = |name: &str| changed.iter().any(|other| other.eq_ignore_ascii_case(name));
    let mut ilst = read(file)?;
    ilst.retain(|atom| !meaning(atom).iter().any(|(name, _)| is_changed(name)));
    for name in changed {
        if PAIRS
            .iter()
            .any(|(_, total)| total.eq_ignore_ascii_case(name))
        {
            continue;
        }
        if let Some(atom) = atom(name, tags)? {
            ilst.insert(atom);
        }
    }

    let mut new = Cursor::new(file.to_vec());
    ilst.save_to(&mut new, WriteOptions::new())?;
    let new = new.into_inner();

    if ilst != read(&new)? {
        return Err(Error::Unsupported("MP4 tags we can't write"));
    }
    let (Some(before), Some(after)) = (sound(file), sound(&new)) else {
        return Err(Error::Unsupported("an MP4 file with an unusual structure"));
    };
    if before != after {
        return Err(Error::Unsupported("an MP4 file whose sound would change"));
    }
    Ok(new)
}

fn read(file: &[u8]) -> Result<Ilst, Error> {
    let options = ParseOptions::new()
        .parsing_mode(ParsingMode::Strict)
        .read_properties(false);
    let file = Mp4File::read_from(&mut Cursor::new(file), options)?;
    Ok(file.ilst().cloned().unwrap_or_default())
}

fn atom(name: &str, tags: &Tags) -> Result<Option<Atom<'static>>, Error> {
    let lost = |_| Error::Lost(name.into());
    let own = Format::Mp4.own(name).unwrap_or(name);
    let mut bytes = own.chars().map(|c| u8::try_from(c).unwrap_or(0));
    let short: Option<[u8; 4]> = match (bytes.next(), bytes.next(), bytes.next(), bytes.next()) {
        // `WORK` and `ISRC` have four letters too, but the names of atoms are lowercase
        // or start with a symbol.
        (Some(a), Some(b), Some(c), Some(d)) if own.chars().count() == 4 && own != name => {
            Some([a, b, c, d])
        }
        _ => None,
    };
    let ident = match short {
        Some(short) => AtomIdent::Fourcc(short),
        None => AtomIdent::Freeform {
            mean: ITUNES.into(),
            name: own.to_owned().into(),
        },
    };

    let mut data = Vec::new();
    if let Some((_, total)) = PAIRS
        .iter()
        .find(|(number, _)| number.eq_ignore_ascii_case(name))
    {
        let number = |name| {
            let value = tags.named(name).next().unwrap_or("0");
            value.parse::<u16>().map(u16::to_be_bytes).map_err(lost)
        };
        let pair = [[0, 0], number(name)?, number(total)?, [0, 0]].concat();
        if pair != [0; 8] {
            data.push(AtomData::Unknown {
                code: DataType::Reserved,
                data: pair,
            });
        }
    } else {
        for value in tags.named(name) {
            data.push(match own {
                "cpil" => AtomData::Bool(value == "1"),
                "tmpo" | "rtng" => AtomData::SignedInteger(value.parse().map_err(lost)?),
                _ => AtomData::UTF8(value.to_owned()),
            });
        }
    }
    Ok(Atom::from_collection(ident, data))
}

/// Everything in an MP4 file except for the tags, as names and contents.
///
/// `stco` and `co64` say where in the file each piece of sound is, which changes with
/// the size of the tags. This gives their distance from the start of the `mdat` they
/// are in instead. Returns `None` if we don't understand the file.
fn sound(file: &[u8]) -> Option<Vec<(String, Cow<'_, [u8]>)>> {
    let mut atoms = Vec::new();
    walk(file, 0, "", &mut atoms)?;
    let sounds: Vec<_> = atoms
        .iter()
        .filter(|(name, ..)| name == "/mdat")
        .map(|(_, start, content)| *start..*start + content.len())
        .collect();
    let relative = |offset: usize| {
        let index = sounds.iter().position(|sound| sound.contains(&offset))?;
        Some([index, offset - sounds[index].start].map(usize::to_be_bytes))
    };
    let resolve = |(name, _, content): (String, usize, &'_ [u8])| {
        let size = match name.rsplit('/').next()? {
            "stco" => 4,
            "co64" => 8,
            // Pieces of sound that come with their own tables.
            "moof" => return None,
            _ => return Some((name, None)),
        };
        let offsets = content.get(8..)?.chunks(size).map(|offset| {
            let offset = offset
                .iter()
                .fold(0, |sum, &byte| sum << 8 | usize::from(byte));
            relative(offset)
        });
        let offsets: Option<Vec<_>> = offsets.collect();
        Some((name, Some(offsets?.as_flattened().concat())))
    };
    atoms
        .into_iter()
        .map(|atom| {
            let content = atom.2;
            let (name, resolved) = resolve(atom)?;
            Some((name, resolved.map_or(Cow::Borrowed(content), Cow::Owned)))
        })
        .collect()
}

/// Lists the atoms in `bytes`, which is at `start` in the file. Atoms that only contain
/// others are replaced with those, and the tags are left out.
fn walk<'a>(
    mut bytes: &'a [u8],
    mut start: usize,
    parent: &str,
    atoms: &mut Vec<(String, usize, &'a [u8])>,
) -> Option<()> {
    while !bytes.is_empty() {
        let (size, rest) = bytes.split_first_chunk()?;
        let (name, rest) = rest.split_first_chunk::<4>()?;
        let (header, size) = match u32::from_be_bytes(*size) {
            0 => (8, bytes.len()),
            1 => (
                16,
                u64::from_be_bytes(*rest.first_chunk()?).try_into().ok()?,
            ),
            size => (8, size as usize),
        };
        let content = bytes.get(header..size)?;
        let path = format!("{parent}/{}", name.escape_ascii());
        match path.as_str() {
            "/moov"
            | "/moov/trak"
            | "/moov/trak/mdia"
            | "/moov/trak/mdia/minf"
            | "/moov/trak/mdia/minf/stbl"
            | "/moov/udta" => {
                walk(content, start + header, &path, atoms)?;
            }
            "/moov/udta/meta" => {
                // Some programs leave out the version.
                let version = if content.get(4..8)? == b"hdlr" { 0 } else { 4 };
                walk(&content[version..], start + header + version, &path, atoms)?;
            }
            // This only says that iTunes' kind of tags follows. There are others.
            "/moov/udta/meta/hdlr" if content.get(8..12)? == b"mdir" => {}
            "/moov/udta/meta/hdlr" => return None,
            "/moov/udta/meta/ilst" => {}
            _ if matches!(name, b"free" | b"skip") => {}
            _ => atoms.push((path, start + header, content)),
        }
        bytes = &bytes[size..];
        start += size;
    }
    Some(())
}
