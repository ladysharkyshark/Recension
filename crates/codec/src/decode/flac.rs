//! Decodes FLAC with libFLAC.
//!
//! libFLAC calls us back while it decodes. [`State`] is what those callbacks and
//! [`Decoder`] share. It's only ever used through a raw pointer, so that there
//! are never two references to it.

use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::slice;

use libflac_sys::{
    FLAC__Frame, FLAC__METADATA_TYPE_STREAMINFO, FLAC__STREAM_DECODER_END_OF_STREAM,
    FLAC__STREAM_DECODER_INIT_STATUS_OK, FLAC__STREAM_DECODER_READ_STATUS_CONTINUE,
    FLAC__STREAM_DECODER_READ_STATUS_END_OF_STREAM, FLAC__STREAM_DECODER_WRITE_STATUS_ABORT,
    FLAC__STREAM_DECODER_WRITE_STATUS_CONTINUE, FLAC__StreamDecoder,
    FLAC__StreamDecoderErrorStatus, FLAC__StreamDecoderReadStatus, FLAC__StreamDecoderWriteStatus,
    FLAC__StreamMetadata, FLAC__stream_decoder_delete, FLAC__stream_decoder_finish,
    FLAC__stream_decoder_get_state, FLAC__stream_decoder_init_stream, FLAC__stream_decoder_new,
    FLAC__stream_decoder_process_single, FLAC__stream_decoder_process_until_end_of_metadata,
    FLAC__stream_decoder_set_md5_checking,
};

use md5::{Digest, Md5};

use super::{Decode, Format};
use crate::Error;

pub(super) struct Decoder {
    decoder: NonNull<FLAC__StreamDecoder>,
    /// From `Box::into_raw`.
    state: NonNull<State>,
    format: Format,
    /// Frames in the whole file, or 0 if it doesn't say.
    total: u64,
}

struct State {
    file: Vec<u8>,
    /// How much of `file` was read.
    position: usize,
    info: Option<Info>,
    samples: Vec<f32>,
    /// Frames so far.
    decoded: u64,
    /// Only there if the file has no checksum. libFLAC doesn't say what it would be.
    md5: Option<Md5>,
    is_damaged: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Info {
    sample_rate: u32,
    channels: u32,
    bit_depth: u32,
    total: u64,
}

impl Decoder {
    pub(super) fn new(file: Vec<u8>) -> Result<Self, Error> {
        // SAFETY: It has no requirements.
        let decoder = unsafe { FLAC__stream_decoder_new() };
        let decoder = NonNull::new(decoder).expect("there should be enough memory");
        let state = NonNull::from(Box::leak(Box::new(State {
            file,
            position: 0,
            info: None,
            samples: Vec::new(),
            decoded: 0,
            md5: None,
            is_damaged: false,
        })));
        // From here on, dropping this frees both.
        let mut this = Self {
            decoder,
            state,
            format: Format {
                sample_rate: 0,
                channels: 0,
            },
            total: 0,
        };

        // SAFETY: The decoder is new, which both functions need. The callbacks
        // expect a pointer to a `State`, and it stays valid until `drop`. The
        // optional callbacks are missing, which is allowed.
        let status = unsafe {
            FLAC__stream_decoder_set_md5_checking(decoder.as_ptr(), 1);
            FLAC__stream_decoder_init_stream(
                decoder.as_ptr(),
                Some(read),
                None,
                None,
                None,
                None,
                Some(write),
                Some(metadata),
                Some(error),
                state.as_ptr().cast(),
            )
        };
        if status != FLAC__STREAM_DECODER_INIT_STATUS_OK {
            return Err(Error::Unsupported("libFLAC doesn't work".into()));
        }

        // SAFETY: The decoder is initialized, and nothing else uses the state.
        let info = unsafe {
            FLAC__stream_decoder_process_until_end_of_metadata(decoder.as_ptr());
            (*state.as_ptr()).info
        };
        let info = info.ok_or_else(|| Error::Damaged("it has no STREAMINFO".into()))?;
        this.total = info.total;
        this.format = Format {
            sample_rate: info.sample_rate,
            channels: u8::try_from(info.channels).expect("FLAC has at most 8"),
        };
        Ok(this)
    }

    /// The checksum of everything so far, if the file has none.
    pub(super) fn missing_md5(&self) -> Option<[u8; 16]> {
        // SAFETY: libFLAC isn't running, so nothing else uses the state.
        let state = unsafe { self.state.as_ref() };
        state.md5.clone().map(|md5| md5.finalize().into())
    }

    /// Checks everything that is only certain at the end.
    fn finish(&mut self) -> Result<(), Error> {
        // SAFETY: The decoder is valid. Finishing it twice is allowed, and says
        // that everything is fine the second time.
        let is_md5_right = unsafe { FLAC__stream_decoder_finish(self.decoder.as_ptr()) } != 0;
        // SAFETY: libFLAC isn't running, so nothing else uses the state.
        let state = unsafe { self.state.as_ref() };
        if self.total != 0 && state.decoded != self.total {
            return Err(Error::Damaged("some of the sound is missing".into()));
        }
        if !is_md5_right {
            return Err(Error::Damaged(
                "the sound doesn't match the checksum".into(),
            ));
        }
        Ok(())
    }
}

impl Decode for Decoder {
    fn format(&self) -> Format {
        self.format
    }

    fn read(&mut self, samples: &mut Vec<f32>) -> Result<bool, Error> {
        samples.clear();
        // SAFETY: The decoder is valid, and nothing else uses the state.
        let (went_well, is_at_end, state) = unsafe {
            // Whatever follows the last frame isn't sound. It's often an old ID3
            // tag, and libFLAC would call that an error.
            if self.total != 0 && self.state.as_ref().decoded >= self.total {
                self.finish()?;
                return Ok(false);
            }
            let went_well = FLAC__stream_decoder_process_single(self.decoder.as_ptr()) != 0;
            let state = FLAC__stream_decoder_get_state(self.decoder.as_ptr());
            let is_at_end = state == FLAC__STREAM_DECODER_END_OF_STREAM;
            (went_well, is_at_end, self.state.as_mut())
        };
        if !went_well || state.is_damaged {
            return Err(Error::Damaged("the sound can't be decoded".into()));
        }
        samples.append(&mut state.samples);
        if is_at_end {
            self.finish()?;
            return Ok(false);
        }
        Ok(true)
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: Both are valid, and nothing uses them after this. The decoder
        // goes first, because it has a pointer to the state.
        unsafe {
            FLAC__stream_decoder_delete(self.decoder.as_ptr());
            drop(Box::from_raw(self.state.as_ptr()));
        }
    }
}

/// Gives libFLAC the next part of the file.
///
/// # Safety
///
/// `state` has to point to a [`State`] that nothing else is using, and `buffer`
/// to at least `size` bytes.
unsafe extern "C" fn read(
    _: *const FLAC__StreamDecoder,
    buffer: *mut u8,
    size: *mut usize,
    state: *mut c_void,
) -> FLAC__StreamDecoderReadStatus {
    // SAFETY: The caller promises it.
    let (state, size) = unsafe { (&mut *state.cast::<State>(), &mut *size) };
    let rest = &state.file[state.position..];
    *size = rest.len().min(*size);
    // SAFETY: `buffer` has room for the old `size`, which is at least the new one.
    // It belongs to libFLAC, so it can't overlap with the file.
    unsafe { ptr::copy_nonoverlapping(rest.as_ptr(), buffer, *size) };
    state.position += *size;
    if *size == 0 {
        FLAC__STREAM_DECODER_READ_STATUS_END_OF_STREAM
    } else {
        FLAC__STREAM_DECODER_READ_STATUS_CONTINUE
    }
}

/// Takes decoded sound from libFLAC.
///
/// # Safety
///
/// `state` has to point to a [`State`] that nothing else is using. `channels` has
/// to point to one pointer for each channel in `frame`, and those to one sample
/// for each frame.
unsafe extern "C" fn write(
    _: *const FLAC__StreamDecoder,
    frame: *const FLAC__Frame,
    channels: *const *const i32,
    state: *mut c_void,
) -> FLAC__StreamDecoderWriteStatus {
    // SAFETY: The caller promises it.
    let (state, header) = unsafe { (&mut *state.cast::<State>(), &(*frame).header) };
    let matches = state.info.is_some_and(|info| {
        (info.sample_rate, info.channels, info.bit_depth)
            == (header.sample_rate, header.channels, header.bits_per_sample)
    });
    if !matches {
        state.is_damaged = true;
        return FLAC__STREAM_DECODER_WRITE_STATUS_ABORT;
    }

    let frames = header.blocksize as usize;
    let count = header.channels as usize;
    let mut pointers: [&[i32]; 8] = [&[]; 8];
    for (index, samples) in pointers[..count].iter_mut().enumerate() {
        // SAFETY: The caller promises it.
        *samples = unsafe { slice::from_raw_parts(*channels.add(index), frames) };
    }
    let scale = 1.0 / f64::from(header.bits_per_sample - 1).exp2();
    #[expect(clippy::cast_possible_truncation, reason = "f32 is precise enough")]
    for frame in 0..frames {
        let samples = pointers[..count].iter();
        let samples = samples.map(|channel| (f64::from(channel[frame]) * scale) as f32);
        state.samples.extend(samples);
    }
    if let Some(md5) = &mut state.md5 {
        // Section 8.2 of RFC 9639: whole bytes, with the smallest one first.
        let bytes = header.bits_per_sample.div_ceil(8) as usize;
        let mut content = Vec::with_capacity(frames * count * bytes);
        for frame in 0..frames {
            for channel in &pointers[..count] {
                content.extend(&channel[frame].to_le_bytes()[..bytes]);
            }
        }
        md5.update(&content);
    }
    state.decoded += u64::from(header.blocksize);
    FLAC__STREAM_DECODER_WRITE_STATUS_CONTINUE
}

/// Takes the metadata that comes before the sound.
///
/// # Safety
///
/// `state` has to point to a [`State`] that nothing else is using, and `block` to
/// valid metadata.
unsafe extern "C" fn metadata(
    _: *const FLAC__StreamDecoder,
    block: *const FLAC__StreamMetadata,
    state: *mut c_void,
) {
    // SAFETY: The caller promises it.
    let (state, block) = unsafe { (&mut *state.cast::<State>(), &*block) };
    if block.type_ == FLAC__METADATA_TYPE_STREAMINFO {
        // SAFETY: The type says which field of the union is valid.
        let info = unsafe { block.data.stream_info };
        state.md5 = (info.md5sum == [0; 16]).then(Md5::new);
        state.info = Some(Info {
            sample_rate: info.sample_rate,
            channels: info.channels,
            bit_depth: info.bits_per_sample,
            total: info.total_samples,
        });
    }
}

/// Learns about damage from libFLAC, which then tries to go on.
///
/// # Safety
///
/// `state` has to point to a [`State`] that nothing else is using.
unsafe extern "C" fn error(
    _: *const FLAC__StreamDecoder,
    _: FLAC__StreamDecoderErrorStatus,
    state: *mut c_void,
) {
    // SAFETY: The caller promises it.
    unsafe { (*state.cast::<State>()).is_damaged = true };
}
