//! Encodes songs to FLAC, and decodes them again to compare.

use std::f64::consts::TAU;

use recension_codec::decode::Format;
use recension_codec::{Error, decode, to_flac};
use recension_core::track::Conversion;
use recension_testkit::flac::Flac;

const ALAC: &[u8] = include_bytes!("../../tags/tests/silence/alac.m4a");
const WAV: &[u8] = include_bytes!("../../tags/tests/silence/pcm.wav");
const AIFF: &[u8] = include_bytes!("../../tags/tests/silence/pcm.aiff");
const MP3: &[u8] = include_bytes!("../../tags/tests/silence/id3.mp3");

const fn to(sample_rate: u32, bit_depth: u8) -> Conversion {
    Conversion {
        sample_rate,
        bit_depth,
    }
}

const CD: Conversion = to(44_100, 16);

fn samples(file: &[u8]) -> (Format, Vec<f32>) {
    let mut song = decode::open(file.to_vec()).unwrap();
    let (mut all, mut part) = (Vec::new(), Vec::new());
    while song.read(&mut part).unwrap() {
        all.extend(&part);
    }
    (song.format(), all)
}

/// Two seconds of a tone in every channel, this loud.
fn tone(rate: u32, bit_depth: u8, channels: u8, frequency: f64, volume: f64) -> Flac {
    let loudest = f64::from(bit_depth - 1).exp2() - 1.0;
    let sample = |frame: u32| {
        let phase = f64::from(frame) / f64::from(rate) * frequency * TAU;
        #[expect(clippy::cast_possible_truncation, reason = "it fits")]
        let sample = (phase.sin() * loudest * volume).round() as i32;
        std::iter::repeat_n(sample, channels.into())
    };
    let format = Flac {
        sample_rate: rate,
        bit_depth,
        channels,
        ..Flac::default()
    };
    format.sound(&(0..rate * 2).flat_map(sample).collect::<Vec<_>>())
}

/// How loud a tone is in the first channel.
fn loudness(samples: &[f32], format: Format, frequency: f64) -> f64 {
    let rate = format.sample_rate;
    // Leaves out both ends, which are never perfect.
    let range = rate / 2..rate * 3 / 2;
    let (mut sin, mut cos) = (0.0, 0.0);
    for frame in range {
        let phase = f64::from(frame) / f64::from(rate) * frequency * TAU;
        let sample = f64::from(samples[frame as usize * usize::from(format.channels)]);
        sin += phase.sin() * sample;
        cos += phase.cos() * sample;
    }
    sin.hypot(cos) * 2.0 / f64::from(rate)
}

/// libFLAC's encoder writes one, so ours has to be the same.
#[test]
fn finds_missing_checksums() {
    for (bit_depth, channels) in [(8, 1), (12, 2), (16, 1), (16, 2), (24, 6)] {
        let song = tone(44_100, 24, channels, 1000.0, 0.9).build();
        let mut file = to_flac(song, to(44_100, bit_depth)).unwrap();
        assert_eq!(decode::check(file.clone()).unwrap(), None);
        // It's at the end of the first block.
        let md5 = std::mem::take(file[26..].first_chunk_mut::<16>().unwrap());
        assert_ne!(md5, [0; 16]);
        assert_eq!(decode::check(file).unwrap(), Some(md5), "{bit_depth} bits");
    }
}

#[test]
fn changes_nothing_if_it_fits() {
    let noise = |bits: u8, channels: usize| {
        let mut state = 1_u32;
        let mut next = move || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            state.cast_signed() >> (32 - bits)
        };
        (0..10_000 * channels).map(|_| next()).collect::<Vec<_>>()
    };
    let flac = |bit_depth, channels: u8, samples: &[i32]| {
        let format = Flac {
            bit_depth,
            channels,
            ..Flac::default()
        };
        format.sound(samples).build()
    };
    // 24-bit in name only.
    let padded: Vec<_> = noise(16, 2).iter().map(|sample| sample << 8).collect();
    for song in [
        ALAC,
        WAV,
        AIFF,
        &flac(16, 1, &noise(16, 1)),
        &flac(16, 2, &noise(16, 2)),
        &flac(16, 6, &noise(16, 6)),
        &flac(24, 2, &padded),
    ] {
        let new = to_flac(song.to_vec(), CD).unwrap();
        assert!(new.starts_with(b"fLaC"));
        assert_eq!(samples(&new), samples(song));
    }
}

#[test]
fn describes_the_sound() {
    let song = tone(44_100, 24, 2, 1000.0, 0.5).build();
    let new = to_flac(song, CD).unwrap();
    let info = &new[8..42];
    let packed = u64::from_be_bytes(info[10..18].try_into().unwrap());
    assert_eq!(packed >> 44, 44_100);
    assert_eq!(packed >> 41 & 0b111, 1, "stereo");
    assert_eq!(packed >> 36 & 0b1_1111, 15, "16-bit");
    assert_eq!(packed & 0xf_ffff_ffff, 88_200, "the length");
    assert_ne!(info[18..34], [0; 16], "the checksum");
}

#[test]
fn converts_the_sample_rate() {
    for (from, rate, channels) in [
        (88_200, 44_100, 2),
        (176_400, 44_100, 6),
        (96_000, 48_000, 8),
        (192_000, 48_000, 1),
    ] {
        let song = tone(from, 24, channels, 1000.0, 0.5).build();
        let (format, samples) = samples(&to_flac(song, to(rate, 16)).unwrap());
        assert_eq!((format.sample_rate, format.channels), (rate, channels));
        assert_eq!(samples.len(), rate as usize * 2 * usize::from(channels));
        let loudness = loudness(&samples, format, 1000.0);
        assert!((loudness - 0.5).abs() < 0.0001, "{from} Hz: {loudness}");
    }
}

/// A tone of a quarter step would be silent if it was only rounded.
#[test]
fn dither_keeps_quiet_sounds() {
    let step = 1.0 / 32768.0;
    let song = tone(44_100, 24, 2, 1000.0, step / 4.0).build();
    let (format, samples) = samples(&to_flac(song, CD).unwrap());
    let loudness = loudness(&samples, format, 1000.0) / step;
    assert!((loudness - 0.25).abs() < 0.02, "{loudness}");
    // Both channels get their own noise. Otherwise, it would come from the middle.
    let differs = samples.as_chunks().0.iter().filter(|[l, r]| l != r).count();
    assert!(differs > 20_000, "{differs}");
}

/// The filter can make a loud song a little louder than what fits.
#[test]
fn doesnt_wrap_around_when_its_too_loud() {
    let square = (0..88_200 * 2).map(|sample| {
        let is_up = sample / 2 / 50 % 2 == 0;
        if is_up {
            i32::from(i16::MAX)
        } else {
            i32::from(i16::MIN)
        }
    });
    let song = Flac {
        sample_rate: 88_200,
        ..Flac::default()
    };
    let song = song.sound(&square.collect::<Vec<_>>()).build();
    let (_, samples) = samples(&to_flac(song, CD).unwrap());
    // The middle of each half has to be on the right side.
    for (index, frame) in samples.as_chunks::<2>().0.iter().enumerate() {
        if (5..20).contains(&(index % 25)) {
            let is_up = index / 25 % 2 == 0;
            assert_eq!(frame[0] > 0.5, is_up, "{index}");
        }
    }
}

#[test]
fn gives_the_same_file_every_time() {
    let song = tone(96_000, 24, 2, 1000.0, 0.5).build();
    let convert = || to_flac(song.clone(), to(48_000, 16)).unwrap();
    assert_eq!(convert(), convert());
}

#[test]
fn refuses_damaged_songs() {
    let mut song = tone(44_100, 24, 2, 1000.0, 0.5);
    let whole = song.build();
    let is_damaged = |song| matches!(to_flac(song, CD), Err(Error::Damaged(_)));
    assert!(is_damaged(whole[..whole.len() / 2].to_vec()));
    song.md5 = [1; 16];
    assert!(is_damaged(song.build()));
}

#[test]
fn refuses_what_it_cant_convert() {
    let song = tone(44_100, 16, 2, 1000.0, 0.5).build();
    for (song, to) in [
        (song.clone(), to(48_000, 16)),
        (song, to(96_000, 16)),
        (MP3.to_vec(), CD),
    ] {
        let error = to_flac(song, to).unwrap_err();
        assert!(matches!(error, Error::Unsupported(_)), "{error}");
    }
}
