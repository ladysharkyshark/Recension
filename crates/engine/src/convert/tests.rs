use super::*;

#[test]
fn leaves_out_what_does_not_fit() {
    let song = |track| Song {
        track,
        conversion: Conversion {
            sample_rate: 44_100,
            bit_depth: 16,
        },
        to: PathBuf::new(),
    };
    let albums = |sizes: &[usize]| Plan {
        albums: sizes
            .iter()
            .map(|&size| rules::Album {
                album: size,
                songs: vec![song(size), song(size)],
            })
            .collect(),
        left_out: Vec::new(),
    };
    // Each song shrinks to half its size.
    let sizes = |song: &Song| (song.track as u64 * 2, song.track as u64);
    let fit = |library, work| {
        let mut plan = albums(&[10, 50, 20]);
        let totals = fit(&mut plan, [library, work], sizes);
        let albums: Vec<_> = plan.albums.iter().map(|album| album.album).collect();
        (albums, totals)
    };
    let (all, totals) = fit(None, None);
    assert_eq!(all, [10, 50, 20]);
    assert_eq!((totals.before, totals.after), (320, 160));
    assert_eq!((totals.albums, totals.songs, totals.waiting), (3, 6, 0));

    let (some, totals) = fit(Some(159), None);
    assert_eq!(some, [10, 50]);
    assert_eq!((totals.after, totals.waiting), (120, 1));
    // One that's too large doesn't hold up the others.
    let (some, totals) = fit(Some(1000), Some(99));
    assert_eq!(some, [10, 20]);
    assert_eq!((totals.after, totals.waiting), (60, 1));
}
