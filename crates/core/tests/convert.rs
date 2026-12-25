//! Decides about pretend libraries.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use recension_core::convert::{Plan, Reason, plan};
use recension_core::library::Library;
use recension_core::tags::Tags;
use recension_core::track::{Audio, Codec, Track};

fn track(path: &str, codec: Codec, sample_rate: u32, bit_depth: Option<u8>) -> Track {
    let mut tags = Tags::default();
    let folder = Path::new(path).parent().unwrap().to_str().unwrap();
    tags.push("ALBUM", folder);
    Track {
        path: path.into(),
        audio: Audio {
            codec,
            sample_rate,
            bit_depth,
            channels: 2,
            duration: Duration::from_secs(1),
            md5: None,
            has_picture: false,
            has_stray_id3: false,
        },
        tags,
    }
}

fn plan_for(tracks: Vec<Track>, others: &[&str], wanted: Option<&HashSet<PathBuf>>) -> Plan {
    let files: Vec<PathBuf> = tracks
        .iter()
        .map(|track| track.path.clone())
        .chain(others.iter().map(PathBuf::from))
        .collect();
    let others = others.iter().map(PathBuf::from).collect();
    plan(&Library::new(tracks, others, Vec::new()), &files, wanted)
}

/// The new names, and what the songs become.
fn songs(plan: &Plan) -> Vec<(&str, String)> {
    let songs = plan.albums.iter().flat_map(|album| &album.songs);
    songs
        .map(|song| (song.to.to_str().unwrap(), song.conversion.to_string()))
        .collect()
}

#[test]
fn converts_only_what_has_to_be() {
    let plan = plan_for(
        vec![
            track("A/1.flac", Codec::Flac, 44_100, Some(16)),
            track("A/2.FLAC", Codec::Flac, 96_000, Some(24)),
            track("A/3. x.m4a", Codec::Alac, 44_100, Some(16)),
            track("A/4.mp3", Codec::Mp3, 48_000, None),
            track("A/5.m4a", Codec::Aac, 96_000, None),
            track("B/1.flac", Codec::Flac, 48_000, Some(16)),
            track("C/1.wav", Codec::Pcm, 176_400, Some(24)),
        ],
        &[],
        None,
    );
    assert_eq!(
        songs(&plan),
        [
            ("A/2.FLAC", "16-bit, 48 kHz".into()),
            ("A/3. x.flac", "16-bit, 44.1 kHz".into()),
            ("C/1.flac", "16-bit, 44.1 kHz".into()),
        ]
    );
    assert_eq!(plan.albums.len(), 2);
    assert_eq!(plan.left_out, []);
}

#[test]
fn says_what_it_cannot_convert() {
    let plan = plan_for(
        vec![
            track("A/1.wv", Codec::WavPack, 44_100, Some(16)),
            track("A/2.flac", Codec::Flac, 352_800, Some(24)),
            track("A/3.wav", Codec::Pcm, 32_000, Some(16)),
            track("A/4.flac", Codec::Flac, 44_100, Some(8)),
        ],
        &[],
        None,
    );
    assert_eq!(plan.albums, []);
    let mut left_out = plan.left_out;
    left_out.sort_by(|a, b| a.0.cmp(&b.0));
    let reasons: Vec<_> = left_out.into_iter().map(|(_, reason)| reason).collect();
    assert_eq!(
        reasons,
        [
            Reason::Unsupported(Codec::WavPack),
            Reason::UnusualRate(352_800),
            Reason::UnusualRate(32_000),
            Reason::FewBits(8),
        ]
    );
}

#[test]
fn never_takes_the_name_of_another_file() {
    let plan = plan_for(
        vec![
            // Phones can't tell these two names apart.
            track("A/1.wav", Codec::Pcm, 44_100, Some(16)),
            track("a/1.flac", Codec::Flac, 44_100, Some(16)),
            // Both would become the same file.
            track("B/2.m4a", Codec::Alac, 44_100, Some(16)),
            track("B/2.wav", Codec::Pcm, 44_100, Some(16)),
        ],
        &[],
        None,
    );
    let new: Vec<_> = songs(&plan).into_iter().map(|(path, _)| path).collect();
    assert_eq!(new, ["B/2.flac"]);
    let taken = |path: &str| Reason::Taken(path.into());
    assert!(
        plan.left_out
            .contains(&("A/1.wav".into(), taken("a/1.flac")))
    );
    assert_eq!(plan.left_out.len(), 2);
}

#[test]
fn can_stick_to_some_songs() {
    let wanted = HashSet::from(["A/1.flac".into(), "B/1.flac".into()]);
    let plan = plan_for(
        vec![
            track("A/1.flac", Codec::Flac, 96_000, Some(24)),
            track("A/2.flac", Codec::Flac, 96_000, Some(24)),
            track("B/1.flac", Codec::Flac, 44_100, Some(16)),
            track("C/1.wv", Codec::WavPack, 44_100, Some(16)),
        ],
        &[],
        Some(&wanted),
    );
    let new: Vec<_> = songs(&plan).into_iter().map(|(path, _)| path).collect();
    assert_eq!(new, ["A/1.flac"]);
    assert_eq!(plan.left_out, []);
}
