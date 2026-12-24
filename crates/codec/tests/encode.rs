//! Encodes generated songs, and decodes them again to listen.

use std::f64::consts::TAU;
use std::io::Cursor;

use ogg::PacketReader;
use recension_codec::{Error, decode, encode};
use recension_core::tags::Tags;
use recension_testkit::flac::Flac;

const ALAC: &[u8] = include_bytes!("../../tags/tests/silence/alac.m4a");
const WAV: &[u8] = include_bytes!("../../tags/tests/silence/pcm.wav");
const AIFF: &[u8] = include_bytes!("../../tags/tests/silence/pcm.aiff");
const MP3: &[u8] = include_bytes!("../../tags/tests/silence/id3.mp3");

/// One second with a different tone in each channel, or silence for 0 Hz.
fn tones(rate: u32, bit_depth: u8, tones: &[f64]) -> Flac {
    let loudest = f64::from(1 << (bit_depth - 1)) - 1.0;
    let sample = |frame: u32, tone: f64| {
        let phase = f64::from(frame) / f64::from(rate) * tone * TAU;
        #[expect(clippy::cast_possible_truncation, reason = "it fits")]
        let sample = (phase.sin() * loudest / 2.0) as i32;
        sample
    };
    let samples: Vec<_> = (0..rate)
        .flat_map(|frame| tones.iter().map(move |&tone| sample(frame, tone)))
        .collect();
    let format = Flac {
        sample_rate: rate,
        bit_depth,
        channels: u8::try_from(tones.len()).unwrap(),
        ..Flac::default()
    };
    format.sound(&samples)
}

struct Decoded {
    header: Vec<u8>,
    comments: Vec<u8>,
    /// Left and right take turns.
    samples: Vec<f32>,
}

fn decode_opus(file: &[u8]) -> Decoded {
    let mut packets = PacketReader::new(Cursor::new(file));
    let header = packets.read_packet_expected().unwrap().data;
    let comments = packets.read_packet_expected().unwrap().data;
    let mut decoder = opus::Decoder::new(48_000, opus::Channels::Stereo).unwrap();
    let mut samples = Vec::new();
    let mut buffer = [0.0; 5760 * 2];
    loop {
        let packet = packets.read_packet_expected().unwrap();
        let frames = decoder
            .decode_float(&packet.data, &mut buffer, false)
            .unwrap();
        samples.extend(&buffer[..frames * 2]);
        if packet.last_in_stream() {
            // The end of the file says how much of the last packet counts.
            let frames = usize::try_from(packet.absgp_page()).unwrap();
            samples.truncate(frames * 2);
            break;
        }
    }
    let skipped = usize::from(u16::from_le_bytes([header[10], header[11]]));
    samples.drain(..skipped * 2);
    Decoded {
        header,
        comments,
        samples,
    }
}

/// How loud a tone is in one channel, from 0 to 1.
fn loudness(samples: &[f32], channel: usize, tone: f64) -> f64 {
    // The start and the end are never perfect.
    let channel: Vec<_> = samples.iter().skip(channel).step_by(2).collect();
    let middle = &channel[4_800..43_200];
    let (mut sin, mut cos) = (0.0, 0.0);
    for (&&sample, frame) in middle.iter().zip(0_u32..) {
        let phase = f64::from(frame) / 48_000.0 * tone * TAU;
        sin += phase.sin() * f64::from(sample);
        cos += phase.cos() * f64::from(sample);
    }
    sin.hypot(cos) * 2.0 / 38_400.0
}

fn encode_plain(song: Vec<u8>) -> Result<Vec<u8>, Error> {
    encode(song, &Tags::default(), None, 96)
}

fn contains(all: &[u8], part: &[u8]) -> bool {
    all.windows(part.len()).any(|window| window == part)
}

#[test]
fn converts_every_rate_and_depth() {
    for rate in [44_100, 48_000, 88_200, 96_000, 176_400, 192_000] {
        for bit_depth in [16, 24] {
            let song = tones(rate, bit_depth, &[1000.0, 3000.0]).build();
            let decoded = decode_opus(&encode_plain(song).unwrap());
            assert_eq!(decoded.samples.len(), 96_000, "{rate} Hz");
            for (channel, tone, other) in [(0, 1000.0, 3000.0), (1, 3000.0, 1000.0)] {
                let loud = loudness(&decoded.samples, channel, tone);
                let quiet = loudness(&decoded.samples, channel, other);
                assert!((loud - 0.5).abs() < 0.03, "{rate} Hz, {bit_depth}: {loud}");
                assert!(quiet < 0.02, "{rate} Hz, {bit_depth}: {quiet}");
            }
        }
    }
}

#[test]
fn keeps_mono() {
    let file = encode_plain(tones(44_100, 16, &[1000.0]).build()).unwrap();
    let decoded = decode_opus(&file);
    assert_eq!(decoded.header[9], 1);
    assert!((loudness(&decoded.samples, 0, 1000.0) - 0.5).abs() < 0.03);
}

#[test]
fn mixes_surround() {
    // Only the front left, and the surround channel on the right.
    let channels = [1000.0, 0.0, 0.0, 0.0, 0.0, 3000.0];
    let file = encode_plain(tones(48_000, 16, &channels).build()).unwrap();
    let samples = decode_opus(&file).samples;
    assert!(loudness(&samples, 0, 1000.0) > 0.1);
    assert!(loudness(&samples, 1, 1000.0) < 0.01);
    assert!(loudness(&samples, 1, 3000.0) > loudness(&samples, 0, 3000.0) * 1.5);
}

#[test]
fn writes_tags_gain_and_picture() {
    let mut tags = Tags::default();
    tags.push("TITLE", "Jóga");
    tags.push("REPLAYGAIN_ALBUM_GAIN", "-8.00 dB");
    let picture = [b"\xff\xd8\xff\xe0", &[7; 60_000][..]].concat();
    let song = tones(44_100, 16, &[1000.0, 1000.0])
        .comments(["TITLE=not this"])
        .build();
    let file = encode(song, &tags, Some(&picture), 96).unwrap();
    let decoded = decode_opus(&file);
    assert!(contains(&decoded.comments, "TITLE=Jóga".as_bytes()));
    assert!(contains(&decoded.comments, b"METADATA_BLOCK_PICTURE="));
    assert!(decoded.comments.len() > 80_000);
    assert!(!contains(&decoded.comments, b"not this"));
    assert_eq!(decoded.header[16..18], (-13 * 256_i16).to_le_bytes());
    assert_eq!(decoded.samples.len(), 96_000);
}

#[test]
fn respects_the_bitrate() {
    let song = tones(44_100, 16, &[1000.0, 3000.0]).build();
    let size = |bitrate| {
        let file = encode(song.clone(), &Tags::default(), None, bitrate);
        file.unwrap().len()
    };
    assert!(size(192) > size(48) * 2);
}

#[test]
fn refuses_damaged_flac() {
    let flac = tones(44_100, 16, &[1000.0, 3000.0]);
    let song = flac.build();
    let damaged = |song| matches!(encode_plain(song), Err(Error::Damaged(_)));

    let cut_off = song[..song.len() / 2].to_vec();
    assert!(damaged(cut_off));

    // Cut off exactly between two frames.
    let mut missing_frame = flac.clone();
    missing_frame
        .audio
        .truncate((4 + 1 + 2 + 1 + 2 * (1 + 4096 * 2) + 2) * 3);
    assert!(damaged(missing_frame.build()));

    let mut flipped = song.clone();
    let middle = song.len() / 2;
    flipped[middle] ^= 1;
    assert!(damaged(flipped));

    let mut wrong_checksum = flac.clone();
    wrong_checksum.md5[0] ^= 1;
    assert!(damaged(wrong_checksum.build()));

    assert!(damaged(b"fLaC".to_vec()));
}

#[test]
fn accepts_unusual_flac() {
    let flac = tones(44_100, 16, &[1000.0, 3000.0]);

    // ID3 tags in front and at the end.
    let mut song = flac.clone().id3("title").build();
    song.extend(b"TAG");
    song.extend([b'x'; 125]);
    let file = encode_plain(song).unwrap();
    assert_eq!(decode_opus(&file).samples.len(), 96_000);

    // Without a checksum or a length.
    let mut unknown = flac.clone();
    unknown.md5 = [0; 16];
    unknown.samples = 0;
    let file = encode_plain(unknown.build()).unwrap();
    assert_eq!(decode_opus(&file).samples.len(), 96_000);
}

#[test]
fn reads_other_lossless_formats() {
    for (name, file) in [("ALAC", ALAC), ("WAV", WAV), ("AIFF", AIFF)] {
        let format = decode::open(file.to_vec()).unwrap().format();
        let frames = decode_opus(&encode_plain(file.to_vec()).unwrap())
            .samples
            .len()
            / 2;
        println!("{name}: {format:?}, {frames} frames");
        assert!(frames > 0, "{name}");
    }
}

#[test]
fn refuses_what_it_cannot_encode() {
    let damaged = |song: &[u8]| encode_plain(song[..song.len() / 2].to_vec()).is_err();
    assert!(damaged(WAV));
    assert!(damaged(AIFF));
    assert!(damaged(ALAC));
    assert!(encode_plain(MP3.to_vec()).is_err());
    assert!(encode_plain(Vec::new()).is_err());

    let odd_rate = tones(32_000, 16, &[1000.0]).build();
    assert!(matches!(
        encode_plain(odd_rate),
        Err(Error::SampleRate(32_000))
    ));
}
