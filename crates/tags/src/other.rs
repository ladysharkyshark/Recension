//! Everything except FLAC, with lofty.

use std::io::{BufReader, Cursor, Read, Seek};

use lofty::aac::AacFile;
use lofty::config::ParseOptions;
use lofty::file::{AudioFile, FileType, TaggedFile, TaggedFileExt};
use lofty::iff::aiff::AiffFile;
use lofty::iff::wav::WavFile;
use lofty::mp4::{Mp4Codec, Mp4File};
use lofty::mpeg::MpegFile;
use lofty::ogg::{OpusFile, SpeexFile, VorbisFile};
use lofty::picture::{Picture, PictureType};
use lofty::probe::Probe;
use lofty::properties::FileProperties;
use lofty::tag::{ItemValue, Tag, TagType};
use recension_core::tags::{Entry, Tags};
use recension_core::track::{Audio, Codec};

use crate::names::PAIRS;
use crate::ogg::{self, Kind};
use crate::{Contents, Error, id3, mp4};

const UNKNOWN: Error = Error::Unsupported("not a supported audio file");

pub(crate) fn read<R: Read + Seek>(file: BufReader<R>) -> Result<Contents, Error> {
    let options = ParseOptions::new();
    let probe = Probe::new(file).options(options).guess_file_type()?;
    // lofty's own translation leaves out more than ours.
    macro_rules! id3 {
        ($file:ty, $codec:expr) => {{
            let file = <$file>::read_from(&mut probe.into_inner(), options)?;
            let tags = file.id3v2().map(id3::fields);
            contents($codec, &file.into(), tags)
        }};
    }
    macro_rules! ogg {
        ($file:ty, $codec:expr, $kind:expr) => {{
            let mut reader = probe.into_inner();
            let file = <$file>::read_from(&mut reader, options)?;
            reader.rewind()?;
            let (tags, has_picture) = ogg::read(&mut reader, $kind)?;
            let audio = audio($codec, &(*file.properties()).into());
            let audio = Audio {
                has_picture,
                ..audio
            };
            Contents { audio, tags }
        }};
    }
    Ok(match probe.file_type() {
        Some(FileType::Mpeg) => id3!(MpegFile, Codec::Mp3),
        Some(FileType::Aac) => id3!(AacFile, Codec::Aac),
        Some(FileType::Aiff) => id3!(AiffFile, Codec::Pcm),
        Some(FileType::Wav) => id3!(WavFile, Codec::Pcm),
        Some(FileType::Opus) => {
            let mut contents = ogg!(OpusFile, Codec::Opus, Kind::Opus);
            // lofty reports the rate before encoding. Opus always plays at 48 kHz.
            contents.audio.sample_rate = 48_000;
            contents
        }
        Some(FileType::Vorbis) => ogg!(VorbisFile, Codec::Vorbis, Kind::Vorbis),
        Some(FileType::Speex) => ogg!(SpeexFile, Codec::Speex, Kind::Speex),
        Some(FileType::Mp4) => {
            let file = Mp4File::read_from(&mut probe.into_inner(), options)?;
            let codec = match file.properties().codec() {
                Some(Mp4Codec::AAC) => Codec::Aac,
                Some(Mp4Codec::ALAC) => Codec::Alac,
                _ => return Err(Error::Unsupported("an MP4 file without AAC or ALAC")),
            };
            let tags = file.ilst().map(mp4::fields);
            contents(codec, &file.into(), tags)
        }
        Some(kind) => {
            let codec = match kind {
                FileType::Ape => Codec::MonkeysAudio,
                FileType::Dff | FileType::Dsf => Codec::Dsd,
                FileType::Mpc => Codec::Musepack,
                FileType::WavPack => Codec::WavPack,
                _ => return Err(UNKNOWN),
            };
            contents(codec, &probe.read()?, None)
        }
        None => return Err(UNKNOWN),
    })
}

/// Replaces the tags. See [`crate::retag`].
pub(crate) fn retag(file: &[u8], tags: &Tags) -> Result<Vec<u8>, Error> {
    let kind = Probe::new(Cursor::new(file)).guess_file_type()?.file_type();
    let ogg = |kind| ogg::retag(file, tags, kind);
    let changed = || Ok::<_, Error>(changes(&crate::read(Cursor::new(file))?.tags, tags));
    match kind {
        Some(FileType::Mpeg | FileType::Aac) => id3::retag(file, tags, &changed()?),
        Some(FileType::Mp4) => mp4::retag(file, tags, &changed()?),
        Some(FileType::Opus) => ogg(Kind::Opus),
        Some(FileType::Vorbis) => ogg(Kind::Vorbis),
        Some(FileType::Speex) => ogg(Kind::Speex),
        Some(_) => Err(Error::Unsupported("a format whose tags we can't write")),
        None => Err(UNKNOWN),
    }
}

/// The names of the fields that differ. Pairs that share a place are always complete.
fn changes(old: &Tags, new: &Tags) -> Vec<String> {
    let mut changed: Vec<String> = Vec::new();
    let mut add = |name: &str| {
        if !changed.iter().any(|known| known.eq_ignore_ascii_case(name)) {
            changed.push(name.into());
        }
    };
    for entry in old.entries().iter().chain(new.entries()) {
        if let Entry::Field { name, .. } = entry
            && !old.named(name).eq(new.named(name))
        {
            add(name);
            for (number, total) in PAIRS {
                if [number, total].iter().any(|n| n.eq_ignore_ascii_case(name)) {
                    add(number);
                    add(total);
                }
            }
        }
    }
    changed
}

pub(crate) fn read_cover<R: Read + Seek>(file: BufReader<R>) -> Result<Option<Vec<u8>>, Error> {
    let pictures = pictures(file)?;
    let is_front = |picture: &&Picture| picture.pic_type() == PictureType::CoverFront;
    let cover = pictures.iter().find(is_front).or(pictures.first());
    Ok(cover.map(|picture| picture.data().to_owned()))
}

/// All pictures inside of a file.
pub(crate) fn pictures<R: Read + Seek>(file: BufReader<R>) -> Result<Vec<Picture>, Error> {
    let probe = Probe::new(file).guess_file_type()?;
    if probe.file_type().is_none() {
        return Err(UNKNOWN);
    }
    let file = probe.read()?;
    let pictures = file.tags().iter().flat_map(Tag::pictures);
    Ok(pictures.cloned().collect())
}

fn audio(codec: Codec, properties: &FileProperties) -> Audio {
    Audio {
        codec,
        sample_rate: properties.sample_rate().unwrap_or(0),
        bit_depth: properties.bit_depth().filter(|_| codec.is_lossless()),
        channels: properties.channels().unwrap_or(0),
        duration: properties.duration(),
        md5: None,
        has_picture: false,
        has_stray_id3: false,
    }
}

/// `main` has the tags that count, if we already translated those.
fn contents(codec: Codec, file: &TaggedFile, main: Option<Tags>) -> Contents {
    let mut audio = audio(codec, file.properties());
    audio.has_picture = file.tags().iter().any(|tag| tag.picture_count() > 0);
    Contents {
        audio,
        tags: translate(file, main),
    }
}

/// Gives tags the names they would have in FLAC.
///
/// A file can have several kinds of tags at once, like both versions of ID3.
/// The main one wins, and the others only add what it lacks.
fn translate(file: &TaggedFile, main: Option<Tags>) -> Tags {
    let main_type = file.primary_tag().map(Tag::tag_type);
    let first = file.primary_tag().filter(|_| main.is_none());
    let others = file.tags().iter();
    let others = others.filter(|tag| Some(tag.tag_type()) != main_type);
    let mut tags = main.unwrap_or_default();
    for tag in first.into_iter().chain(others) {
        let known = tags.clone();
        for item in tag.items() {
            let Some(name) = item.key().map_key(TagType::VorbisComments) else {
                continue;
            };
            // That's what lofty calls the date in the old kind of ID3.
            let is_old_date = tag.tag_type() == TagType::Id3v1 && name == "YEAR";
            let name = if is_old_date { "DATE" } else { name };
            let is_known = known.named(name).next().is_some();
            if let (ItemValue::Text(value) | ItemValue::Locator(value), false) =
                (item.value(), is_known)
            {
                tags.push(name, value);
            }
        }
    }
    tags
}
