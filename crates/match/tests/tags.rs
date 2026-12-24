//! The tags for each song.

use recension_core::tags::Tags;
use recension_match::compare::Place;
use recension_match::release::{Artist, Disc, Label, Release, Track};
use recension_match::tags::{apply, changes, fields};

fn tags(fields: &[(&'static str, &str)]) -> Tags {
    let mut tags = Tags::default();
    for &(name, value) in fields {
        tags.push(name, value);
    }
    tags
}

fn artist(id: &str, name: &str) -> Artist {
    Artist {
        id: id.to_owned(),
        name: name.to_owned(),
    }
}

fn label(name: &str, number: Option<&str>) -> Label {
    Label {
        name: Some(name.to_owned()),
        catalog_number: number.map(str::to_owned),
    }
}

fn release() -> Release {
    let track = |position: u32, title: &str| Track {
        id: format!("track {position}"),
        recording: format!("recording {position}"),
        position,
        title: title.to_owned(),
        ..Track::default()
    };
    let guest = Track {
        artist: "Slowdive & Brian Eno".to_owned(),
        artist_sort: "Slowdive & Eno, Brian".to_owned(),
        artists: vec![artist("s", "Slowdive"), artist("e", "Brian Eno")],
        isrcs: vec!["GB1".to_owned(), "GB2".to_owned()],
        ..track(2, "Sing")
    };
    Release {
        id: "release".to_owned(),
        group: "group".to_owned(),
        title: "Souvlaki".to_owned(),
        artist: "Slowdive".to_owned(),
        artist_sort: "Slowdive".to_owned(),
        artists: vec![artist("s", "Slowdive")],
        status: Some("Official".to_owned()),
        types: vec!["Album".to_owned(), "Live".to_owned()],
        date: Some("2005-11-21".to_owned()),
        first_date: Some("1993-05-17".to_owned()),
        countries: vec!["GB".to_owned(), "US".to_owned()],
        labels: vec![label("Castle", Some("1")), label("Castle", None)],
        discs: vec![
            Disc {
                format: Some("CD".to_owned()),
                title: "The Album".to_owned(),
                tracks: vec![track(1, "Alison"), guest],
            },
            Disc::default(),
        ],
        ..Release::default()
    }
}

#[test]
fn has_the_same_tags_as_picard() {
    let mut tags = Tags::default();
    let place = Place { disc: 0, track: 1 };
    apply(&mut tags, &fields(&release(), place), |_| false);
    let expected = self::tags(&[
        ("TITLE", "Sing"),
        ("ARTIST", "Slowdive & Brian Eno"),
        ("ARTISTS", "Slowdive"),
        ("ARTISTS", "Brian Eno"),
        ("ARTISTSORT", "Slowdive & Eno, Brian"),
        ("ALBUM", "Souvlaki"),
        ("ALBUMARTIST", "Slowdive"),
        ("ALBUMARTISTS", "Slowdive"),
        ("ALBUMARTISTSORT", "Slowdive"),
        ("TRACKNUMBER", "2"),
        ("TRACKTOTAL", "2"),
        ("TOTALTRACKS", "2"),
        ("DISCNUMBER", "1"),
        ("DISCTOTAL", "2"),
        ("TOTALDISCS", "2"),
        ("DISCSUBTITLE", "The Album"),
        ("DATE", "2005-11-21"),
        ("ORIGINALDATE", "1993-05-17"),
        ("ORIGINALYEAR", "1993"),
        ("MEDIA", "CD"),
        ("LABEL", "Castle"),
        ("CATALOGNUMBER", "1"),
        ("ISRC", "GB1"),
        ("ISRC", "GB2"),
        ("RELEASECOUNTRY", "GB"),
        ("RELEASESTATUS", "official"),
        ("RELEASETYPE", "album"),
        ("RELEASETYPE", "live"),
        ("MUSICBRAINZ_ALBUMID", "release"),
        ("MUSICBRAINZ_ALBUMARTISTID", "s"),
        ("MUSICBRAINZ_ARTISTID", "s"),
        ("MUSICBRAINZ_ARTISTID", "e"),
        ("MUSICBRAINZ_RELEASEGROUPID", "group"),
        ("MUSICBRAINZ_TRACKID", "recording 2"),
        ("MUSICBRAINZ_RELEASETRACKID", "track 2"),
    ]);
    assert_eq!(tags, expected);
}

#[test]
fn tracks_without_an_artist_have_that_of_the_release() {
    let mut tags = Tags::default();
    let place = Place { disc: 0, track: 0 };
    apply(&mut tags, &fields(&release(), place), |_| false);
    assert_eq!(tags.named("ARTIST").collect::<Vec<_>>(), ["Slowdive"]);
    assert_eq!(
        tags.named("MUSICBRAINZ_ARTISTID").collect::<Vec<_>>(),
        ["s"]
    );
}

#[test]
fn marks_compilations() {
    let various = "89ad4ac3-39f7-470e-963a-56509c546377";
    let release = Release {
        artists: vec![artist(various, "Various Artists")],
        ..release()
    };
    let fields = fields(&release, Place { disc: 0, track: 0 });
    let field = fields.iter().find(|field| field.name == "COMPILATION");
    assert_eq!(field.unwrap().values, ["1"]);
}

#[test]
fn keeps_whatever_the_release_does_not_know() {
    let before = tags(&[
        ("Comment", "bought 2021"),
        ("BARCODE", "123"),
        ("title", "sing"),
        ("Album Artist", "slowdive"),
        ("LABEL", "Mine"),
    ]);
    let fields = fields(&release(), Place { disc: 0, track: 1 });
    let mut after = before.clone();
    apply(&mut after, &fields, |name| name == "LABEL");
    let named = |name| after.named(name).collect::<Vec<_>>();
    assert_eq!(named("COMMENT"), ["bought 2021"]);
    assert_eq!(named("BARCODE"), ["123"]);
    assert_eq!(named("TITLE"), ["Sing"]);
    assert_eq!(named("ALBUM ARTIST"), [""; 0]);
    assert_eq!(named("LABEL"), ["Mine"]);
}

#[test]
fn shows_only_real_changes() {
    let fields = fields(&release(), Place { disc: 0, track: 1 });
    let mut tags = Tags::default();
    apply(&mut tags, &fields, |_| false);
    assert_eq!(changes(&tags, &fields), []);
    tags.set("TITLE", ["sing"]);
    tags.set("ISRC", ["GB1"]);
    let changes = changes(&tags, &fields);
    let names: Vec<_> = changes.iter().map(|change| change.name).collect();
    assert_eq!(names, ["TITLE", "ISRC"]);
    assert_eq!(changes[0].now, ["sing"]);
    assert_eq!(changes[1].after, ["GB1", "GB2"]);
}

/// Picks from before these tags were known are still in people's indexes.
#[test]
fn reads_releases_that_were_saved_earlier() {
    let saved = r#"{"id": "a", "group": "b", "title": "c", "comment": "", "artist": "d",
        "is_official": true, "date": null, "countries": [], "barcode": null, "labels": [],
        "discs": [{"format": null, "title": "", "tracks": [{"id": "e", "recording": "f",
        "position": 1, "title": "g", "artist": "h", "length": null, "isrcs": []}]}]}"#;
    let release: Release = serde_json::from_str(saved).unwrap();
    assert_eq!(release.discs[0].tracks[0].artist, "h");
    assert_eq!(release.first_date, None);
}
