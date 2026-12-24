//! Encodes generated covers, and looks at the results.

use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::{DynamicImage, ImageEncoder, ImageFormat, Rgb, RgbImage, Rgba, RgbaImage};
use recension_codec::{Error, encode, picture};
use recension_core::tags::Tags;
use recension_testkit::flac::Flac;

/// A smooth picture, red on the left and blue on the right.
fn cover(width: u32, height: u32) -> RgbImage {
    RgbImage::from_fn(width, height, |x, y| {
        let x = (x * 255 / width) as u8;
        Rgb([255 - x, (y * 100 / height) as u8, x])
    })
}

fn file(picture: impl Into<DynamicImage>, format: ImageFormat) -> Vec<u8> {
    let mut content = Cursor::new(Vec::new());
    picture.into().write_to(&mut content, format).unwrap();
    content.into_inner()
}

fn jpeg(picture: &RgbImage, quality: u8) -> Vec<u8> {
    let mut content = Vec::new();
    JpegEncoder::new_with_quality(&mut content, quality)
        .encode_image(picture)
        .unwrap();
    content
}

/// Only what `decode` looks at.
fn profile(kind: &[u8; 4]) -> Vec<u8> {
    let mut profile = vec![0; 200];
    profile[16..20].copy_from_slice(kind);
    profile
}

fn with_profile(picture: &RgbImage, profile: Vec<u8>) -> Vec<u8> {
    let mut content = Vec::new();
    let mut encoder = PngEncoder::new(&mut content);
    encoder.set_icc_profile(profile).unwrap();
    let (width, height) = picture.dimensions();
    encoder
        .write_image(picture, width, height, image::ExtendedColorType::Rgb8)
        .unwrap();
    content
}

fn assert_similar(actual: &RgbImage, expected: &RgbImage) {
    assert_eq!(actual.dimensions(), expected.dimensions());
    for (x, y, pixel) in actual.enumerate_pixels() {
        let expected = expected.get_pixel(x, y);
        let is_close = pixel
            .0
            .iter()
            .zip(expected.0)
            .all(|(&a, b)| a.abs_diff(b) < 20);
        assert!(is_close, "{pixel:?} instead of {expected:?} at {x}, {y}");
    }
}

fn contains(all: &[u8], part: &[u8]) -> bool {
    all.windows(part.len()).any(|window| window == part)
}

#[test]
fn small_covers_fit_into_500_pixels() {
    let content = picture::small(&file(cover(1200, 600), ImageFormat::Png)).unwrap();
    assert_eq!(image::guess_format(&content).unwrap(), ImageFormat::Jpeg);
    let small = picture::decode(&content).unwrap().pixels.into_rgb8();
    assert_similar(&small, &cover(500, 250));
}

#[test]
fn small_covers_never_grow() {
    let content = picture::small(&file(cover(60, 40), ImageFormat::Png)).unwrap();
    let small = picture::decode(&content).unwrap().pixels.into_rgb8();
    assert_similar(&small, &cover(60, 40));

    let economical = jpeg(&cover(200, 200), 30);
    assert_eq!(picture::small(&economical).unwrap(), economical);
    let wasteful = jpeg(&cover(200, 200), 100);
    assert!(picture::small(&wasteful).unwrap().len() < wasteful.len());
}

#[test]
fn profiles_survive() {
    let rgb = with_profile(&cover(80, 80), profile(b"RGB "));
    assert!(contains(&picture::small(&rgb).unwrap(), &profile(b"RGB ")));
    assert!(contains(
        &picture::to_avif(&rgb).unwrap(),
        &profile(b"RGB ")
    ));

    // This one is for other colours than those we write.
    let cmyk = with_profile(&cover(80, 80), profile(b"CMYK"));
    assert!(!contains(&picture::small(&cmyk).unwrap(), b"CMYK"));
    assert!(!contains(&picture::to_avif(&cmyk).unwrap(), b"CMYK"));
}

#[test]
fn transparent_parts_turn_white() {
    let clear = RgbaImage::from_pixel(20, 20, Rgba([0, 0, 0, 0]));
    let content = picture::small(&file(clear, ImageFormat::Png)).unwrap();
    let small = picture::decode(&content).unwrap().pixels.into_rgb8();
    assert_similar(&small, &RgbImage::from_pixel(20, 20, Rgb([255; 3])));
}

/// The size in an AVIF file is in its `ispe` box, after a version.
#[test]
fn makes_avif_files() {
    for (width, height) in [(64, 48), (33, 1)] {
        let content = picture::to_avif(&file(cover(width, height), ImageFormat::Png)).unwrap();
        assert_eq!(&content[4..12], b"ftypavif");
        let size = [width.to_be_bytes(), height.to_be_bytes()].concat();
        assert!(contains(&content, &[b"ispe\0\0\0\0", &size[..]].concat()));
        // Android only has to support this kind.
        assert!(contains(&content, b"MA1B"));
    }
}

#[test]
fn refuses_damaged_pictures() {
    let mut cut_off = file(cover(300, 300), ImageFormat::Png);
    cut_off.truncate(cut_off.len() / 2);
    for content in [&b""[..], b"garbage", &cut_off] {
        assert!(matches!(picture::small(content), Err(Error::Picture(_))));
        assert!(matches!(picture::to_avif(content), Err(Error::Picture(_))));
    }
}

#[test]
fn anything_can_be_embedded() {
    for format in [ImageFormat::Jpeg, ImageFormat::Png] {
        let content = file(cover(50, 50), format);
        assert_eq!(picture::embeddable(content.clone()).unwrap(), content);
    }
    for format in [
        ImageFormat::Bmp,
        ImageFormat::Gif,
        ImageFormat::Jpeg,
        ImageFormat::Png,
        ImageFormat::Tiff,
        ImageFormat::WebP,
    ] {
        let content = picture::embeddable(file(cover(50, 50), format)).unwrap();
        let song = Flac::default().sound(&[0; 2 * 4410]).build();
        encode(song, &Tags::default(), Some(&content), 96).unwrap();
    }
}
