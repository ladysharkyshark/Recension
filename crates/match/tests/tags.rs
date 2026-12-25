//! The tags for each song.

use recension_core::tags::Tags;
use recension_match::compare::Place;
use recension_match::credits::{About, Credits, Genre, Person, Work};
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
    apply(
        &mut tags,
        &fields(&release(), &Credits::default(), place),
        |_| false,
    );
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
    apply(
        &mut tags,
        &fields(&release(), &Credits::default(), place),
        |_| false,
    );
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
    let fields = fields(&release, &Credits::default(), Place { disc: 0, track: 0 });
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
        ("Year", "2006"),
        ("MEDIATYPE", "Single"),
    ]);
    let fields = fields(&release(), &Credits::default(), Place { disc: 0, track: 1 });
    let mut after = before.clone();
    apply(&mut after, &fields, |name| name == "LABEL");
    let named = |name| after.named(name).collect::<Vec<_>>();
    assert_eq!(named("COMMENT"), ["bought 2021"]);
    assert_eq!(named("BARCODE"), ["123"]);
    assert_eq!(named("TITLE"), ["Sing"]);
    assert_eq!(named("ALBUM ARTIST"), [""; 0]);
    assert_eq!(named("LABEL"), ["Mine"]);
    assert_eq!(named("YEAR"), [""; 0]);
    assert_eq!(named("MEDIATYPE"), [""; 0]);

    // They're only outdated if there's something new.
    for kept in ["DATE", "YEAR"] {
        let mut after = before.clone();
        apply(&mut after, &fields, |name| name == kept);
        assert_eq!(after.named("YEAR").collect::<Vec<_>>(), ["2006"], "{kept}");
    }
}

#[test]
fn shows_only_real_changes() {
    let fields = fields(&release(), &Credits::default(), Place { disc: 0, track: 1 });
    let mut tags = Tags::default();
    apply(&mut tags, &fields, |_| false);
    assert_eq!(changes(&tags, &fields, |_| false), []);
    tags.set("TITLE", ["sing"]);
    tags.set("ISRC", ["GB1"]);
    tags.set("YEAR", ["2006"]);
    let kept = changes(&tags, &fields, |name| name == "DATE");
    assert!(kept.iter().all(|change| change.name != "YEAR"));
    let changes = changes(&tags, &fields, |_| false);
    let names: Vec<_> = changes.iter().map(|change| change.name).collect();
    assert_eq!(names, ["TITLE", "ISRC", "YEAR"]);
    assert_eq!(changes[2].after, [""; 0]);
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

fn person(role: &str, details: &[&str], name: &str) -> Person {
    Person {
        name: name.to_owned(),
        sort_name: format!("{name}, sorted"),
        role: role.to_owned(),
        details: details.iter().map(|&detail| detail.to_owned()).collect(),
    }
}

fn genre(name: &str, votes: i32) -> Genre {
    Genre {
        name: name.to_owned(),
        votes,
    }
}

/// The tags that only come from the credits. The song is the second on the first
/// disc.
fn credited(release: About, artist_genres: Vec<Genre>, track: About) -> Tags {
    let credits = Credits {
        release,
        artist_genres,
        tracks: [("track 2".to_owned(), track)].into(),
    };
    let place = Place { disc: 0, track: 1 };
    let known = fields(&self::release(), &Credits::default(), place);
    let mut fields = fields(&self::release(), &credits, place);
    fields.retain(|field| !known.contains(field));
    let mut tags = Tags::default();
    apply(&mut tags, &fields, |_| false);
    tags
}

fn people(people: Vec<Person>) -> About {
    About {
        people,
        ..About::default()
    }
}

#[test]
fn credits_people_for_what_they_did() {
    let tags = credited(
        people(vec![
            person("producer", &["co"], "Eno"),
            person("mastering", &[], "Ludwig"),
            person("design/illustration", &[], "Oliver"),
        ]),
        Vec::new(),
        people(vec![
            person("producer", &[], "Eno"),
            person("producer", &[], "Halstead"),
            person("engineer", &["assistant"], "Hall"),
            person("mix", &[], "Buller"),
            person("instrument", &["guest", "synthesizer", "piano"], "Eno"),
            person("instrument", &["bass", "drums", "guitar"], "Chaplin"),
            person("vocal", &[], "Goswell"),
            person("vocal", &["solo"], "Halstead"),
            person("performer", &[], "Savill"),
            person("performing orchestra", &[], "LSO"),
            person("concertmaster", &[], "Nolan"),
        ]),
    );
    let expected = self::tags(&[
        ("PRODUCER", "Eno"),
        ("PRODUCER", "Halstead"),
        ("ENGINEER", "Ludwig"),
        ("ENGINEER", "Hall"),
        ("MIXER", "Buller"),
        ("PERFORMER", "Eno (guest synthesizer and piano)"),
        ("PERFORMER", "Chaplin (bass, drums and guitar)"),
        ("PERFORMER", "Goswell (vocals)"),
        ("PERFORMER", "Halstead (solo vocals)"),
        ("PERFORMER", "Savill"),
        ("PERFORMER", "LSO (orchestra)"),
        ("PERFORMER", "Nolan (concertmaster)"),
    ]);
    assert_eq!(tags, expected);
}

#[test]
fn credits_dj_mixers_on_their_discs() {
    let mixers = vec![
        person("mix-DJ", &["medium 1"], "Sasha"),
        person("mix-DJ", &["medium 2"], "Digweed"),
        person("mix-DJ", &[], "Both"),
    ];
    let tags = credited(people(mixers), Vec::new(), About::default());
    assert_eq!(
        tags,
        self::tags(&[("DJMIXER", "Sasha"), ("DJMIXER", "Both")])
    );
}

#[test]
fn credits_the_writers_of_works() {
    let work = |is_instrumental| About {
        works: vec![Work {
            id: "work".to_owned(),
            title: "Sing".to_owned(),
            languages: vec!["eng".to_owned()],
            is_instrumental,
            people: vec![
                person("composer", &[], "Eno"),
                person("lyricist", &[], "Halstead"),
                person("writer", &[], "Slowdive"),
            ],
        }],
        licenses: vec!["https://creativecommons.org/licenses/by/4.0/".to_owned()],
        ..About::default()
    };
    let sung = credited(About::default(), Vec::new(), work(false));
    let expected = self::tags(&[
        ("WORK", "Sing"),
        ("MUSICBRAINZ_WORKID", "work"),
        ("LANGUAGE", "eng"),
        ("COMPOSERSORT", "Eno, sorted"),
        ("COMPOSER", "Eno"),
        ("LYRICIST", "Halstead"),
        ("WRITER", "Slowdive"),
        ("LICENSE", "https://creativecommons.org/licenses/by/4.0/"),
    ]);
    assert_eq!(sung, expected);
    let instrumental = credited(About::default(), Vec::new(), work(true));
    assert_eq!(instrumental.named("LYRICIST").count(), 0);
    assert_eq!(instrumental.named("LANGUAGE").collect::<Vec<_>>(), ["zxx"]);
}

#[test]
fn picks_the_genres_with_the_most_votes() {
    let about = |genres| About {
        genres,
        ..About::default()
    };
    let album = about(vec![
        genre("dream pop", 9),
        genre("shoegaze", 11),
        genre("ambient", 2),
        genre("rock", 2),
        genre("noise", 1),
        genre("polka", 1),
    ]);
    let song = about(vec![genre("rock", 1), genre("polka", -1), genre("r&b", 3)]);
    let artist = vec![genre("children's music", 1)];
    let named = |tags: Tags| tags.named("GENRE").map(str::to_owned).collect::<Vec<_>>();
    assert_eq!(
        named(credited(album, artist.clone(), song)),
        ["Shoegaze", "Dream Pop", "R&B", "Rock", "Ambient"]
    );
    let nothing = credited(About::default(), artist, About::default());
    assert_eq!(named(nothing), ["Children's Music"]);
}
