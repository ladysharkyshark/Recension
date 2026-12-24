//! Makes a large music library to try things with. There's no sound in it.
//!
//! ```sh
//! cargo run --release -p recension-testkit --example library -- /tmp/library 1000
//! ```

use std::fs;
use std::path::Path;
use std::thread;

use image::{Rgb, RgbImage};
use recension_testkit::flac::Flac;

const WORDS: [&str; 24] = [
    "Amber", "Harbour", "Signal", "Winter", "Glass", "Orbit", "Paper", "Velvet", "Static", "River",
    "Copper", "Lantern", "Meadow", "Echo", "Violet", "Engine", "Salt", "Mirror", "Northern",
    "Garden", "Thunder", "Silver", "Hollow", "Tide",
];

fn main() {
    let mut arguments = std::env::args().skip(1);
    let (Some(folder), Some(count)) = (arguments.next(), arguments.next()) else {
        panic!("needs a folder and a number of albums");
    };
    let folder = Path::new(&folder);
    assert!(!folder.exists(), "the folder already exists");
    let count: usize = count.parse().expect("a number of albums");
    let threads = thread::available_parallelism().map_or(1, usize::from);
    thread::scope(|scope| {
        for first in 0..threads {
            scope.spawn(move || {
                for number in (first..count).step_by(threads) {
                    album(folder, number);
                }
            });
        }
    });
}

/// Random enough for this, and the same every time.
fn random(seed: usize) -> usize {
    let mixed = (seed as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    (mixed ^ (mixed >> 29)).wrapping_mul(0xbf58_476d_1ce4_e5b9) as usize >> 20
}

fn word(seed: usize) -> &'static str {
    WORDS[random(seed) % WORDS.len()]
}

fn album(folder: &Path, number: usize) {
    let artist = format!("{} {}", word(number / 4), word(number / 4 + 7000));
    let title = format!("{} {} {number}", word(number + 90), word(number + 9000));
    let folder = folder.join(&artist).join(&title);
    fs::create_dir_all(&folder).expect("a new folder");
    // Some have problems, but most don't.
    if number % 15 != 3 {
        let cover = folder.join("cover.jpg");
        cover_of(number).save(cover).expect("a new cover");
    }
    for track in 1..=10 {
        let mut tags = vec![
            format!("ARTIST={artist}"),
            format!("ALBUMARTIST={artist}"),
            format!("ALBUM={title}"),
            format!("DATE={}", 1970 + random(number) % 56),
            format!("TITLE={} {}", word(number + track), word(number * track)),
            format!("TRACKNUMBER={track}"),
        ];
        if number % 11 != 5 {
            tags.push(format!("MUSICBRAINZ_TRACKID={number}-{track}"));
            tags.push(format!("MUSICBRAINZ_ALBUMID={number}"));
        }
        let is_hires = number % 13 == 4;
        let file = Flac {
            sample_rate: if is_hires { 96_000 } else { 44_100 },
            bit_depth: if is_hires { 24 } else { 16 },
            samples: 44_100 * (120 + random(number * 20 + track) as u64 % 240),
            ..Flac::default()
        };
        let name = folder.join(format!("{track:02}.flac"));
        fs::write(name, file.comments(tags).build()).expect("a new file");
        if number % 7 != 2 || track > 3 {
            let lyrics = folder.join(format!("{track:02}.lrc"));
            fs::write(lyrics, "[00:01.00]La la la").expect("new lyrics");
        }
    }
}

/// Circles in a few colours, as large as covers usually are.
fn cover_of(number: usize) -> RgbImage {
    let color = |seed: usize| [0, 1, 2].map(|part| (random(number * 9 + seed + part) % 256) as u8);
    let colors = [color(0), color(3), color(6)];
    let center = |seed: usize| (random(number + seed) % 1000) as i64;
    let (x0, y0, width) = (center(1), center(2), 60 + center(3) / 4);
    RgbImage::from_fn(1000, 1000, |x, y| {
        let (x, y) = (i64::from(x) - x0, i64::from(y) - y0);
        let ring = (x * x + y * y).isqrt() / width;
        Rgb(colors[ring as usize % 3])
    })
}
