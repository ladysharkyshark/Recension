//! Reads everything except FLAC, with lofty.

use std::io::{BufReader, Read, Seek};

use lofty::config::ParseOptions;
use lofty::file::{AudioFile, FileType, TaggedFile, TaggedFileExt};
use lofty::mp4::{Mp4Codec, Mp4File};
use lofty::ogg::tag::VorbisComments;
use lofty::ogg::{OggPictureStorage, OpusFile, SpeexFile, VorbisFile};
use lofty::picture::PictureType;
use lofty::probe::Probe;
use lofty::properties::FileProperties;
use lofty::tag::{ItemValue, Tag, TagType};
use recension_core::tags::{Entry, Tags};
use recension_core::track::{Audio, Codec};

use crate::{Contents, Error};

pub(crate) fn read<R: Read + Seek>(file: BufReader<R>) -> Result<Contents, Error> {
    let options = ParseOptions::new();
    let probe = Probe::new(file).options(options).guess_file_type()?;
    let codec = match probe.file_type() {
        Some(FileType::Aac) => Codec::Aac,
        Some(FileType::Aiff | FileType::Wav) => Codec::Pcm,
        Some(FileType::Ape) => Codec::MonkeysAudio,
        Some(FileType::Dff | FileType::Dsf) => Codec::Dsd,
        Some(FileType::Mpeg) => Codec::Mp3,
        Some(FileType::Mpc) => Codec::Musepack,
        Some(FileType::WavPack) => Codec::WavPack,
        // These use the same tags as FLAC, so there's no need to translate them.
        Some(FileType::Opus) => {
            let file = OpusFile::read_from(&mut probe.into_inner(), options)?;
            let mut audio = audio(Codec::Opus, &(*file.properties()).into());
            // lofty reports the rate before encoding. Opus always plays at 48 kHz.
            audio.sample_rate = 48_000;
            return Ok(ogg(audio, file.vorbis_comments()));
        }
        Some(FileType::Vorbis) => {
            let file = VorbisFile::read_from(&mut probe.into_inner(), options)?;
            let audio = audio(Codec::Vorbis, &(*file.properties()).into());
            return Ok(ogg(audio, file.vorbis_comments()));
        }
        Some(FileType::Speex) => {
            let file = SpeexFile::read_from(&mut probe.into_inner(), options)?;
            let audio = audio(Codec::Speex, &(*file.properties()).into());
            return Ok(ogg(audio, file.vorbis_comments()));
        }
        Some(FileType::Mp4) => {
            let file = Mp4File::read_from(&mut probe.into_inner(), options)?;
            let codec = match file.properties().codec() {
                Some(Mp4Codec::AAC) => Codec::Aac,
                Some(Mp4Codec::ALAC) => Codec::Alac,
                _ => return Err(Error::Unsupported("an MP4 file without AAC or ALAC")),
            };
            return Ok(contents(codec, &file.into()));
        }
        _ => return Err(Error::Unsupported("not a supported audio file")),
    };
    Ok(contents(codec, &probe.read()?))
}

pub(crate) fn read_cover<R: Read + Seek>(file: BufReader<R>) -> Result<Option<Vec<u8>>, Error> {
    let probe = Probe::new(file).guess_file_type()?;
    if probe.file_type().is_none() {
        return Err(Error::Unsupported("not a supported audio file"));
    }
    let file = probe.read()?;
    let pictures = || file.tags().iter().flat_map(Tag::pictures);
    let front = pictures().find(|picture| picture.pic_type() == PictureType::CoverFront);
    Ok(front
        .or_else(|| pictures().next())
        .map(|picture| picture.data().to_owned()))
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

fn ogg(audio: Audio, comments: &VorbisComments) -> Contents {
    let field = |(name, value): (&str, &str)| Entry::Field {
        name: name.to_owned(),
        value: value.to_owned(),
    };
    Contents {
        audio: Audio {
            has_picture: !comments.pictures().is_empty(),
            ..audio
        },
        tags: comments.items().map(field).collect(),
    }
}

fn contents(codec: Codec, file: &TaggedFile) -> Contents {
    let mut audio = audio(codec, file.properties());
    audio.has_picture = file.tags().iter().any(|tag| tag.picture_count() > 0);
    Contents {
        audio,
        tags: translate(file),
    }
}

/// Gives tags the names they would have in FLAC.
///
/// A file can have several kinds of tags at once, like both versions of ID3.
/// The main one wins, and the others only add what it lacks.
fn translate(file: &TaggedFile) -> Tags {
    let main = file.primary_tag();
    let is_other = |tag: &&Tag| Some(tag.tag_type()) != main.map(Tag::tag_type);
    let mut tags = Tags::default();
    for tag in main.into_iter().chain(file.tags().iter().filter(is_other)) {
        let known = tags.clone();
        for item in tag.items() {
            let Some(name) = item.key().map_key(TagType::VorbisComments) else {
                continue;
            };
            let is_known = known
                .entries()
                .iter()
                .any(|entry| matches!(entry, Entry::Field { name: known, .. } if known == name));
            if let (ItemValue::Text(value) | ItemValue::Locator(value), false) =
                (item.value(), is_known)
            {
                tags.push(name, value);
            }
        }
    }
    tags
}
