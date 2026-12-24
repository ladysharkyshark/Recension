//! Encodes FLAC with libFLAC.
//!
//! libFLAC calls us back with the finished file, piece by piece. In the end it goes
//! back to the start and fills in the length and the checksum, so we have to let it
//! move around.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::slice;

use libflac_sys::{
    FLAC__STREAM_ENCODER_INIT_STATUS_OK, FLAC__STREAM_ENCODER_SEEK_STATUS_ERROR,
    FLAC__STREAM_ENCODER_SEEK_STATUS_OK, FLAC__STREAM_ENCODER_TELL_STATUS_OK,
    FLAC__STREAM_ENCODER_WRITE_STATUS_OK, FLAC__StreamEncoder, FLAC__StreamEncoderSeekStatus,
    FLAC__StreamEncoderTellStatus, FLAC__StreamEncoderWriteStatus, FLAC__stream_encoder_delete,
    FLAC__stream_encoder_finish, FLAC__stream_encoder_init_stream, FLAC__stream_encoder_new,
    FLAC__stream_encoder_process_interleaved, FLAC__stream_encoder_set_bits_per_sample,
    FLAC__stream_encoder_set_channels, FLAC__stream_encoder_set_compression_level,
    FLAC__stream_encoder_set_sample_rate,
};

use crate::Error;

/// The smallest files, like `flac --best`.
const LEVEL: u32 = 8;

pub(crate) struct Encoder {
    encoder: NonNull<FLAC__StreamEncoder>,
    /// From `Box::into_raw`.
    file: NonNull<File>,
    channels: usize,
}

#[derive(Default)]
struct File {
    content: Vec<u8>,
    position: usize,
}

impl Encoder {
    pub(crate) fn new(sample_rate: u32, channels: u8, bit_depth: u8) -> Result<Self, Error> {
        // SAFETY: It has no requirements.
        let encoder = unsafe { FLAC__stream_encoder_new() };
        let encoder = NonNull::new(encoder).expect("there should be enough memory");
        // From here on, dropping this frees both.
        let this = Self {
            encoder,
            file: NonNull::from(Box::leak(Box::default())),
            channels: channels.into(),
        };
        // SAFETY: The encoder is new, which all of these need. The callbacks expect a
        // pointer to a `File`, and it stays valid until `drop`. The missing callback is
        // optional.
        let status = unsafe {
            let encoder = encoder.as_ptr();
            FLAC__stream_encoder_set_channels(encoder, channels.into());
            FLAC__stream_encoder_set_bits_per_sample(encoder, bit_depth.into());
            FLAC__stream_encoder_set_sample_rate(encoder, sample_rate);
            FLAC__stream_encoder_set_compression_level(encoder, LEVEL);
            FLAC__stream_encoder_init_stream(
                encoder,
                Some(write),
                Some(seek),
                Some(tell),
                None,
                this.file.as_ptr().cast(),
            )
        };
        if status == FLAC__STREAM_ENCODER_INIT_STATUS_OK {
            Ok(this)
        } else {
            let format = format!("FLAC can't have {bit_depth} bits at {sample_rate} Hz");
            Err(Error::Unsupported(format))
        }
    }

    /// Adds sound. The channels take turns.
    pub(crate) fn write(&mut self, samples: &[i32]) -> Result<(), Error> {
        for samples in samples.chunks(self.channels << 16) {
            let frames = samples.len() / self.channels;
            // SAFETY: The encoder is initialized, and `samples` has this many frames.
            let went_well = unsafe {
                FLAC__stream_encoder_process_interleaved(
                    self.encoder.as_ptr(),
                    samples.as_ptr(),
                    u32::try_from(frames).expect("chunks are small"),
                )
            };
            if went_well == 0 {
                return Err(Error::Flac);
            }
        }
        Ok(())
    }

    /// Returns the whole file.
    pub(crate) fn finish(self) -> Result<Vec<u8>, Error> {
        // SAFETY: The encoder is initialized.
        let went_well = unsafe { FLAC__stream_encoder_finish(self.encoder.as_ptr()) };
        if went_well == 0 {
            return Err(Error::Flac);
        }
        // SAFETY: libFLAC isn't running, so nothing else uses the file.
        Ok(std::mem::take(unsafe {
            &mut (*self.file.as_ptr()).content
        }))
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: Both are valid, and nothing uses them after this. The encoder goes
        // first, because it may still write to the file.
        unsafe {
            FLAC__stream_encoder_delete(self.encoder.as_ptr());
            drop(Box::from_raw(self.file.as_ptr()));
        }
    }
}

/// Takes the next part of the file.
///
/// # Safety
///
/// `file` has to point to a [`File`] that nothing else is using, and `buffer` to
/// `size` bytes.
unsafe extern "C" fn write(
    _: *const FLAC__StreamEncoder,
    buffer: *const u8,
    size: usize,
    _: u32,
    _: u32,
    file: *mut c_void,
) -> FLAC__StreamEncoderWriteStatus {
    // SAFETY: The caller promises it.
    let (file, bytes) = unsafe {
        let bytes = slice::from_raw_parts(buffer, size);
        (&mut *file.cast::<File>(), bytes)
    };
    // `seek` never goes past the end, so there are no gaps.
    let end = file.content.len().min(file.position + size);
    file.content
        .splice(file.position..end, bytes.iter().copied());
    file.position += size;
    FLAC__STREAM_ENCODER_WRITE_STATUS_OK
}

/// Moves to another place in the file.
///
/// # Safety
///
/// `file` has to point to a [`File`] that nothing else is using.
unsafe extern "C" fn seek(
    _: *const FLAC__StreamEncoder,
    position: u64,
    file: *mut c_void,
) -> FLAC__StreamEncoderSeekStatus {
    // SAFETY: The caller promises it.
    let file = unsafe { &mut *file.cast::<File>() };
    match usize::try_from(position) {
        Ok(position) if position <= file.content.len() => {
            file.position = position;
            FLAC__STREAM_ENCODER_SEEK_STATUS_OK
        }
        _ => FLAC__STREAM_ENCODER_SEEK_STATUS_ERROR,
    }
}

/// Says where in the file we are.
///
/// # Safety
///
/// `file` has to point to a [`File`] that nothing else is using, and `position` has to
/// be valid.
unsafe extern "C" fn tell(
    _: *const FLAC__StreamEncoder,
    position: *mut u64,
    file: *mut c_void,
) -> FLAC__StreamEncoderTellStatus {
    // SAFETY: The caller promises it.
    unsafe { *position = (*file.cast::<File>()).position as u64 };
    FLAC__STREAM_ENCODER_TELL_STATUS_OK
}
