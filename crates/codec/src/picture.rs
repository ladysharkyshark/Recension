//! Reads covers, and makes smaller files from them.

use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{
    DynamicImage, ImageDecoder, ImageEncoder, ImageError, ImageFormat, ImageReader, Limits, Rgb,
    RgbImage, guess_format,
};

use crate::{Error, avif};

/// How wide or high [`small`] pictures are at most.
const SMALL: u32 = 500;

/// How good [`small`] pictures are, from 1 to 100.
const SMALL_QUALITY: u8 = 85;

/// For [`embeddable`], where nobody should see a difference.
const FULL_QUALITY: u8 = 95;

/// A picture in memory.
#[derive(Clone, Debug)]
pub struct Picture {
    /// The right way up.
    pub pixels: DynamicImage,
    /// An ICC profile, which says what the colours are. Without one, they are sRGB.
    pub profile: Option<Vec<u8>>,
}

/// Decodes BMP, GIF, JPEG, PNG, TIFF and WebP. This refuses pictures that would
/// need more than 512 MiB.
///
/// # Errors
///
/// If the picture is damaged, enormous, or in another format.
pub fn decode(content: &[u8]) -> Result<Picture, ImageError> {
    let reader = ImageReader::new(Cursor::new(content)).with_guessed_format()?;
    let mut decoder = reader.into_decoder()?;
    // The decoder limits itself, but not the memory for the finished picture.
    Limits::default().reserve(decoder.total_bytes())?;
    let orientation = decoder.orientation()?;
    // Profiles for grey or for printing don't fit, because we turn those into RGB.
    let profile = decoder
        .icc_profile()?
        .filter(|profile| profile.get(16..20) == Some(b"RGB "));
    let mut pixels = DynamicImage::from_decoder(decoder)?;
    pixels.apply_orientation(orientation);
    Ok(Picture { pixels, profile })
}

/// The usual extension for this kind of picture, judging by its content.
#[must_use]
pub fn extension(content: &[u8]) -> Option<&'static str> {
    guess_format(content)
        .ok()?
        .extensions_str()
        .first()
        .copied()
}

/// Makes a picture fit into a square of this size. It never gets larger.
#[must_use]
pub fn shrink(picture: DynamicImage, size: u32) -> RgbImage {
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

/// Turns an image file into an AVIF file of the same size.
///
/// This can take several seconds.
///
/// # Errors
///
/// If the image can't be read or encoded.
pub fn to_avif(content: &[u8]) -> Result<Vec<u8>, Error> {
    let Picture { pixels, profile } = decode(content)?;
    avif::encode(&shrink(pixels, u32::MAX), profile.as_deref())
}

/// Turns an image file into a small JPEG file to embed in songs.
///
/// It's at most 500 pixels wide and high.
///
/// # Errors
///
/// If the image can't be read.
pub fn small(content: &[u8]) -> Result<Vec<u8>, Error> {
    let picture = decode(content)?;
    let was_small = picture.pixels.width().max(picture.pixels.height()) <= SMALL;
    let small = to_jpeg(picture, SMALL, SMALL_QUALITY)?;
    // Encoding a JPEG again only makes it worse.
    let is_better = was_small && is_jpeg(content) && content.len() <= small.len();
    Ok(if is_better { content.to_vec() } else { small })
}

/// Makes sure that an image file can be embedded in an Opus file.
///
/// Most can, and stay as they are. The others become JPEG files of the same size.
///
/// # Errors
///
/// If the image has to be converted, but can't be read.
pub fn embeddable(content: Vec<u8>) -> Result<Vec<u8>, Error> {
    if is_jpeg(&content) || matches!(guess_format(&content), Ok(ImageFormat::Png)) {
        return Ok(content);
    }
    to_jpeg(decode(&content)?, u32::MAX, FULL_QUALITY)
}

fn is_jpeg(content: &[u8]) -> bool {
    matches!(guess_format(content), Ok(ImageFormat::Jpeg))
}

fn to_jpeg(picture: Picture, size: u32, quality: u8) -> Result<Vec<u8>, Error> {
    let mut content = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut content, quality);
    if let Some(profile) = picture.profile {
        encoder
            .set_icc_profile(profile)
            .map_err(ImageError::Unsupported)?;
    }
    encoder.encode_image(&shrink(picture.pixels, size))?;
    Ok(content)
}
