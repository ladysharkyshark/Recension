//! Makes covers small enough to show many at once.
//!
//! Reading a cover takes a while, above all from an HDD, so the small versions
//! are kept in a folder of their own. It's only a cache. Nothing in there is
//! needed, and anyone may delete it.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, ImageReader, Limits, Rgb, RgbImage};
use recension_core::library::CoverSource;
use recension_index::Stamp;

use crate::files::{Disk, Files};

/// Increase this whenever the small versions would look different than before.
const VERSION: u32 = 1;

/// Every cover is also kept at this size. Smaller ones are made from it, so that
/// each original has to be read only once.
const MEDIUM: u32 = 512;

/// High enough that nobody sees a difference at these sizes.
const QUALITY: u8 = 92;

/// Why there's no picture of a cover.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The file couldn't be read.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// The track around the picture couldn't be read.
    #[error(transparent)]
    Track(#[from] recension_tags::Error),
    /// The picture is damaged, enormous, or in an unusual format.
    #[error(transparent)]
    Image(#[from] image::ImageError),
}

/// Makes and remembers small covers.
///
/// This knows the files from the last scan. After another one, make a new one.
#[derive(Debug)]
pub struct Covers {
    library: Disk,
    cache: PathBuf,
    stamps: HashMap<PathBuf, Stamp>,
    /// An HDD is much slower if it has to jump between files.
    reading: Mutex<()>,
}

impl Covers {
    pub(crate) const fn new(
        library: Disk,
        cache: PathBuf,
        stamps: HashMap<PathBuf, Stamp>,
    ) -> Self {
        Self {
            library,
            cache,
            stamps,
            reading: Mutex::new(()),
        }
    }

    /// A picture from the first of `sources` that works. It's as large as
    /// possible without being wider or higher than `size`, or than the original.
    ///
    /// Get the sources from
    /// [`Library::cover_sources`](recension_core::library::Library::cover_sources).
    /// Without any, there's no picture. This can take a while, so don't call it
    /// where someone is waiting.
    ///
    /// # Errors
    ///
    /// If no source works. The error is from the first one, which is the one to
    /// fix.
    pub fn get(&self, sources: &[CoverSource], size: u32) -> Result<Option<RgbImage>, Error> {
        let mut first_error = None;
        for source in sources {
            match self.get_one(source, size) {
                Ok(Some(picture)) => return Ok(Some(picture)),
                Ok(None) => {}
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        first_error.map_or(Ok(None), Err)
    }

    /// Makes sure that [`get`](Self::get) will be fast.
    ///
    /// # Errors
    ///
    /// Like `get`.
    pub fn prepare(&self, sources: &[CoverSource], size: u32) -> Result<(), Error> {
        let is_ready = |source| self.cached(source, size).is_some_and(|file| file.exists());
        if sources.iter().any(is_ready) {
            return Ok(());
        }
        self.get(sources, size).map(drop)
    }

    fn get_one(&self, source: &CoverSource, size: u32) -> Result<Option<RgbImage>, Error> {
        let cached = self.cached(source, size);
        if let Some(picture) = cached.as_deref().and_then(|file| image::open(file).ok()) {
            return Ok(Some(picture.into_rgb8()));
        }

        let larger = if size < MEDIUM {
            self.get_one(source, MEDIUM)?.map(DynamicImage::from)
        } else {
            self.read(source)?.as_deref().map(decode).transpose()?
        };
        let Some(larger) = larger else {
            return Ok(None);
        };
        let picture = shrink(larger, size);
        if let Some(file) = cached {
            // Without a cache everything still works, only slower.
            let _ = save(&picture, &file);
        }
        Ok(Some(picture))
    }

    /// Where the small version is or would be.
    fn cached(&self, source: &CoverSource, size: u32) -> Option<PathBuf> {
        let key = self.key(source)?;
        Some(self.cache.join(format!("{key:016x}-{size}.jpg")))
    }

    /// The content of the original image file.
    fn read(&self, source: &CoverSource) -> Result<Option<Vec<u8>>, Error> {
        let _only_one = self.reading.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(match source {
            CoverSource::File(path) => {
                let mut content = Vec::new();
                self.library.open(path)?.read_to_end(&mut content)?;
                Some(content)
            }
            CoverSource::Embedded(path) => recension_tags::read_cover(self.library.open(path)?)?,
        })
    }

    /// Changes whenever the source does. There's none if we don't know that.
    fn key(&self, source: &CoverSource) -> Option<u64> {
        let (CoverSource::File(path) | CoverSource::Embedded(path)) = source;
        let stamp = *self.stamps.get(path)?;
        (stamp != Stamp::UNKNOWN).then(|| {
            let mut hasher = DefaultHasher::new();
            (VERSION, source, stamp).hash(&mut hasher);
            hasher.finish()
        })
    }

    /// Deletes small covers whose originals have changed or are gone.
    ///
    /// # Errors
    ///
    /// If the folder with the small covers can't be read or changed.
    pub fn clean(&self) -> io::Result<()> {
        let keys: HashSet<u64> = self
            .stamps
            .keys()
            .flat_map(|path| {
                [
                    CoverSource::File(path.clone()),
                    CoverSource::Embedded(path.clone()),
                ]
            })
            .filter_map(|source| self.key(&source))
            .collect();
        let files = match fs::read_dir(&self.cache) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            files => files?,
        };
        for file in files {
            let file = file?;
            if key_of(&file.file_name().to_string_lossy()).is_some_and(|key| !keys.contains(&key)) {
                fs::remove_file(file.path())?;
            }
        }
        Ok(())
    }
}

/// Undoes the naming from [`Covers::cached`]. Other files aren't ours.
fn key_of(name: &str) -> Option<u64> {
    let (key, size) = name.strip_suffix(".jpg")?.split_once('-')?;
    size.parse::<u32>().ok()?;
    (key.len() == 16).then(|| u64::from_str_radix(key, 16).ok())?
}

/// Decodes any image, the right way up. This refuses images that would need more
/// than 512 MiB.
fn decode(content: &[u8]) -> Result<DynamicImage, Error> {
    let reader = ImageReader::new(Cursor::new(content)).with_guessed_format()?;
    let mut decoder = reader.into_decoder()?;
    // The decoder limits itself, but not the memory for the finished picture.
    Limits::default().reserve(decoder.total_bytes())?;
    let orientation = decoder.orientation()?;
    let mut picture = DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(orientation);
    Ok(picture)
}

fn shrink(picture: DynamicImage, size: u32) -> RgbImage {
    let picture = if picture.width().max(picture.height()) > size {
        picture.resize(size, size, FilterType::Lanczos3)
    } else {
        picture
    };
    if !picture.color().has_alpha() {
        return picture.into_rgb8();
    }
    // Transparent covers are usually meant for white paper.
    let picture = picture.into_rgba8();
    RgbImage::from_fn(picture.width(), picture.height(), |x, y| {
        let [color @ .., alpha] = picture.get_pixel(x, y).0;
        let alpha = u16::from(alpha);
        Rgb(color.map(|c| ((u16::from(c) * alpha + 255 * (255 - alpha)) / 255) as u8))
    })
}

/// Puts the file there in one step, because others may be reading it.
fn save(picture: &RgbImage, file: &Path) -> Result<(), Error> {
    let mut content = Vec::new();
    JpegEncoder::new_with_quality(&mut content, QUALITY).encode_image(picture)?;
    let folder = file.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(folder)?;
    let mut new = tempfile::NamedTempFile::new_in(folder)?;
    new.write_all(&content)?;
    new.persist(file).map_err(|error| error.error)?;
    Ok(())
}

/// The most striking colour of a picture, made dark enough for white text.
///
/// `contrast` is how much the text should stand out, following the [WCAG]. They
/// ask for at least 4.5.
///
/// [WCAG]: https://www.w3.org/TR/WCAG22/#dfn-contrast-ratio
#[must_use]
pub fn accent(picture: &RgbImage, contrast: f32) -> [u8; 3] {
    // Similar colours count together. This is their number and sum.
    let mut groups: HashMap<[u8; 3], (u32, [u32; 3])> = HashMap::new();
    for pixel in picture.pixels() {
        let (count, sum) = groups.entry(pixel.0.map(|c| c >> 5)).or_default();
        *count += 1;
        for (sum, color) in sum.iter_mut().zip(pixel.0) {
            *sum += u32::from(color);
        }
    }
    let averages = groups
        .into_values()
        .map(|(count, sum)| (count, sum.map(|sum| (sum / count) as u8)));
    // A little of a strong colour beats a lot of grey. The colour itself settles
    // ties, so that the result is always the same.
    let score = |&(count, color): &(u32, [u8; 3])| {
        let strength = color.iter().max().unwrap_or(&0) - color.iter().min().unwrap_or(&0);
        (u64::from(count) * (32 + u64::from(strength)), color)
    };
    let color = averages
        .max_by_key(score)
        .map_or([0; 3], |(_, color)| color);

    let linear = color.map(|c| {
        let c = f32::from(c) / 255.;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    let brightness = linear[0] * 0.2126 + linear[1] * 0.7152 + linear[2] * 0.0722;
    let wanted = (1.05 / contrast - 0.05).max(0.);
    if brightness <= wanted {
        return color;
    }
    linear.map(|c| {
        let c = c * wanted / brightness;
        let c = if c <= 0.003_130_8 {
            c * 12.92
        } else {
            c.powf(1. / 2.4) * 1.055 - 0.055
        };
        // Rounding up could make it too bright.
        (c * 255.) as u8
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn contrast_with_white(color: [u8; 3]) -> f32 {
        let linear = color.map(|c| {
            let c = f32::from(c) / 255.;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        });
        1.05 / (linear[0] * 0.2126 + linear[1] * 0.7152 + linear[2] * 0.0722 + 0.05)
    }

    #[test]
    fn a_strong_color_beats_grey() {
        let picture = RgbImage::from_fn(10, 10, |x, _| {
            Rgb(if x < 4 { [160, 20, 20] } else { [30, 30, 30] })
        });
        assert_eq!(accent(&picture, 4.5), [160, 20, 20]);
    }

    #[test]
    fn small_details_do_not_win() {
        let picture = RgbImage::from_fn(10, 10, |x, y| {
            Rgb(if x + y == 0 {
                [255, 0, 0]
            } else {
                [30, 30, 30]
            })
        });
        assert_eq!(accent(&picture, 4.5), [30, 30, 30]);
    }

    #[test]
    fn copes_with_nothing() {
        assert_eq!(accent(&RgbImage::new(0, 0), 4.5), [0, 0, 0]);
    }

    #[test]
    fn only_recognizes_its_own_files() {
        assert_eq!(key_of("00000000000000ff-280.jpg"), Some(255));
        for name in [
            "ff-280.jpg",
            "00000000000000ff-280.png",
            "cover.jpg",
            "-1.jpg",
        ] {
            assert_eq!(key_of(name), None, "{name}");
        }
    }

    proptest! {
        #[test]
        fn white_text_is_always_readable(color: [u8; 3], contrast in 4.5..12_f32) {
            let result = accent(&RgbImage::from_pixel(2, 2, Rgb(color)), contrast);
            prop_assert!(contrast_with_white(result) >= contrast - 0.01, "{result:?}");
        }
    }
}
