//! Writes AVIF files with libavif and libaom.

use std::ffi::CStr;
use std::ptr::NonNull;
use std::{ptr, slice};

use image::RgbImage;
use libavif_sys::{
    AVIF_COLOR_PRIMARIES_SRGB, AVIF_COLOR_PRIMARIES_UNSPECIFIED, AVIF_MATRIX_COEFFICIENTS_BT601,
    AVIF_PIXEL_FORMAT_YUV420, AVIF_RESULT_OK, AVIF_RGB_FORMAT_RGB,
    AVIF_TRANSFER_CHARACTERISTICS_SRGB, AVIF_TRANSFER_CHARACTERISTICS_UNSPECIFIED, avifEncoder,
    avifEncoderCreate, avifEncoderDestroy, avifEncoderSetCodecSpecificOption, avifEncoderWrite,
    avifImage, avifImageCreate, avifImageDestroy, avifImageRGBToYUV, avifImageSetProfileICC,
    avifRGBImage, avifRGBImageSetDefaults, avifRWData, avifRWDataFree, avifResult,
    avifResultToString,
};

use crate::Error;

/// From 0 to 100.
const QUALITY: i32 = 70;

/// From 0 to 10. Lower takes longer, and makes smaller files.
const SPEED: i32 = 4;

/// `profile` is an ICC profile for RGB. Without one, the colours are sRGB.
pub(crate) fn encode(picture: &RgbImage, profile: Option<&[u8]>) -> Result<Vec<u8>, Error> {
    let image = Image::new(picture, profile)?;
    let encoder = Encoder::new()?;
    let mut output = Output(avifRWData {
        data: ptr::null_mut(),
        size: 0,
    });
    // SAFETY: All three are valid, and an empty output is what it expects.
    check(unsafe { avifEncoderWrite(encoder.0.as_ptr(), image.0.as_ptr(), &raw mut output.0) })?;
    // SAFETY: After it succeeds, that many bytes are there. They belong to
    // `output`, which stays until we have copied them.
    Ok(unsafe { slice::from_raw_parts(output.0.data, output.0.size) }.to_vec())
}

struct Image(NonNull<avifImage>);

impl Image {
    fn new(picture: &RgbImage, profile: Option<&[u8]>) -> Result<Self, Error> {
        let (width, height) = picture.dimensions();
        // Phones only have to support AVIF files with 4:2:0 and 8 bits.
        // SAFETY: Any numbers are fine.
        let image = unsafe { avifImageCreate(width, height, 8, AVIF_PIXEL_FORMAT_YUV420) };
        let this = Self(NonNull::new(image).expect("there should be enough memory"));

        let (primaries, transfer) = if let Some(profile) = profile {
            // SAFETY: The image is valid, and it copies the profile.
            check(unsafe { avifImageSetProfileICC(image, profile.as_ptr(), profile.len()) })?;
            (
                AVIF_COLOR_PRIMARIES_UNSPECIFIED,
                AVIF_TRANSFER_CHARACTERISTICS_UNSPECIFIED,
            )
        } else {
            (
                AVIF_COLOR_PRIMARIES_SRGB,
                AVIF_TRANSFER_CHARACTERISTICS_SRGB,
            )
        };
        // SAFETY: The image is valid, and nothing else uses it. `rgb` is made of
        // numbers and pointers, for which zeros are fine. It describes `picture`
        // correctly: three bytes for each pixel, without gaps. Nothing writes to
        // the pixels, even though the pointer would allow it.
        check(unsafe {
            (*image).colorPrimaries = primaries as _;
            (*image).transferCharacteristics = transfer as _;
            (*image).matrixCoefficients = AVIF_MATRIX_COEFFICIENTS_BT601 as _;
            let mut rgb: avifRGBImage = std::mem::zeroed();
            avifRGBImageSetDefaults(&raw mut rgb, image);
            rgb.format = AVIF_RGB_FORMAT_RGB;
            rgb.pixels = picture.as_ptr().cast_mut();
            rgb.rowBytes = 3 * width;
            avifImageRGBToYUV(image, &raw const rgb)
        })?;
        Ok(this)
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        // SAFETY: It's from `avifImageCreate`, and this happens only once.
        unsafe { avifImageDestroy(self.0.as_ptr()) }
    }
}

struct Encoder(NonNull<avifEncoder>);

impl Encoder {
    /// It only uses one thread, because we encode several files at once.
    fn new() -> Result<Self, Error> {
        // SAFETY: It has no requirements.
        let encoder = unsafe { avifEncoderCreate() };
        let this = Self(NonNull::new(encoder).expect("there should be enough memory"));
        // SAFETY: The encoder is valid, and nothing else uses it. It copies the
        // strings.
        check(unsafe {
            (*encoder).quality = QUALITY;
            (*encoder).speed = SPEED;
            avifEncoderSetCodecSpecificOption(encoder, c"tune".as_ptr(), c"ssim".as_ptr())
        })?;
        Ok(this)
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: It's from `avifEncoderCreate`, and this happens only once.
        unsafe { avifEncoderDestroy(self.0.as_ptr()) }
    }
}

struct Output(avifRWData);

impl Drop for Output {
    fn drop(&mut self) {
        // SAFETY: It's either empty or from libavif.
        unsafe { avifRWDataFree(&raw mut self.0) }
    }
}

fn check(result: avifResult) -> Result<(), Error> {
    if result == AVIF_RESULT_OK {
        return Ok(());
    }
    // SAFETY: It always returns a string that's never freed.
    let text = unsafe { CStr::from_ptr(avifResultToString(result)) };
    Err(Error::Avif(text.to_string_lossy().into_owned()))
}
