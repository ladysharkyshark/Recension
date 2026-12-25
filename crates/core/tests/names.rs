//! Names for songs, partly from the tests of `morg`.

use std::path::Path;

use proptest::prelude::*;
use recension_core::names::{
    MissingVariable, Naming, Template, TemplateError, Variable, album_folder, collisions,
};
use recension_core::tags::Tags;

fn tags(fields: &[(&'static str, &str)]) -> Tags {
    let mut tags = Tags::default();
    for &(name, value) in fields {
        tags.push(name, value);
    }
    tags
}

fn song() -> Tags {
    tags(&[
        ("ALBUMARTIST", "Danny Brown"),
        ("ALBUM", "Atrocity Exhibition"),
        ("ORIGINALDATE", "2016-09-27"),
        ("DISCNUMBER", "1"),
        ("TRACKNUMBER", "4"),
        ("TITLE", "Lost"),
    ])
}

fn render(template: &str, tags: &Tags) -> String {
    let naming = Naming::new(template.parse().unwrap(), []);
    let path = naming.name(tags).unwrap().path;
    path.into_os_string().into_string().unwrap()
}

fn default(tags: &Tags) -> String {
    let path = Naming::default().name(tags).unwrap().path;
    path.into_os_string().into_string().unwrap()
}

#[test]
fn the_default_has_folders_for_discs_only_if_there_are_several() {
    let mut song = song();
    let one = "Danny Brown/(2016) Atrocity Exhibition/04 - Lost";
    assert_eq!(default(&song), one);
    song.set("DISCTOTAL", ["1"]);
    assert_eq!(default(&song), one);
    let several = "Danny Brown/(2016) Atrocity Exhibition/Disc 01/04 - Lost";
    song.set("DISCTOTAL", ["2"]);
    assert_eq!(default(&song), several);
    song.set("DISCTOTAL", [""; 0]);
    song.set("DISCNUMBER", ["1/2"]);
    assert_eq!(default(&song), several);
}

#[test]
fn the_default_leaves_out_an_unknown_year() {
    let mut song = song();
    song.set("ORIGINALDATE", [""; 0]);
    assert_eq!(default(&song), "Danny Brown/Atrocity Exhibition/04 - Lost");
}

#[test]
fn a_required_tag_has_to_be_there() {
    let mut song = song();
    song.set("ALBUMARTIST", [""; 0]);
    let error = Naming::default().name(&song).unwrap_err();
    assert_eq!(error, MissingVariable(Variable::AlbumArtist));
}

/// `morg` declares some of these, but never sets them.
#[test]
fn knows_every_variable() {
    let song = tags(&[
        ("ARTIST", "a"),
        ("DATE", "19970922"),
        ("ORIGINALDATE", "1996-08"),
        ("ITUNESADVISORY", "1"),
        ("TITLE", "t"),
    ]);
    let cases = [
        ("$TrackArtist", "a"),
        ("$ReleaseDate", "19970922"),
        ("$ReleaseYear", "1997"),
        ("$OriginalReleaseYear", "1996"),
        ("$OriginalReleaseMonth", "08"),
        ("{$OriginalReleaseDay}", ""),
        ("$ParentalAdvisory", "Explicit"),
    ];
    for (template, expected) in cases {
        let rendered = render(&format!("{template}$TrackTitle"), &song);
        assert_eq!(rendered, format!("{expected}t"), "{template}");
    }
}

#[test]
fn templates_have_escapes_and_literal_text() {
    let song = song();
    let cases = [
        ("$(TrackTitle)s", "Losts"),
        (r"\$5 \{$TrackTitle\}", "$5 {Lost}"),
        ("$ $TrackTitle}", "$ Lost}"),
        ("$$TrackTitle", "$Lost"),
        ("{a{$TrackTitle}", "a{Lost"),
        ("$TrackTitle{}\\", "Lost\\"),
    ];
    for (template, expected) in cases {
        assert_eq!(render(template, &song), expected, "{template}");
    }
}

#[test]
fn finds_mistakes_in_templates() {
    let error = |template: &str| template.parse::<Template>().unwrap_err();
    // The name that's in one of `morg`'s tests, but not in `morg`.
    let unknown = TemplateError::UnknownVariable("MultiDisc".to_owned());
    assert_eq!(error("{$MultiDisc}$TrackTitle"), unknown);
    assert_eq!(error("{$DiscNumber $TrackTitle"), TemplateError::Unclosed);
    assert_eq!(error("$AlbumArtist/$AlbumTitle"), TemplateError::SameForAll);
}

#[test]
fn slashes_in_tags_dont_make_folders() {
    let mut song = song();
    song.set("ALBUMARTIST", ["../../AC/DC"]);
    song.set("ALBUM", [".."]);
    song.set("ORIGINALDATE", [""; 0]);
    assert_eq!(default(&song), "..∕..∕AC∕DC/‥/04 - Lost");
}

#[test]
fn replaces_the_longest_text_once() {
    let naming = Naming::new(
        "$TrackTitle".parse().unwrap(),
        [("<", "&"), ("<3", "love"), ("&", "a/b"), ("", "x")],
    );
    let song = tags(&[("TITLE", "<3 < &")]);
    let path = naming.name(&song).unwrap().path;
    assert_eq!(path.to_str(), Some("love & a∕b"));
}

#[test]
fn uses_the_lookalikes_from_the_library() {
    let song = |title| {
        let song = tags(&[("TITLE", title)]);
        let default = Naming::default();
        // Only the last part matters here.
        let mut full = self::song();
        full.set(
            "TITLE",
            [song.first(recension_core::tags::Key::Title).unwrap()],
        );
        let path = default.name(&full).unwrap().path;
        path.file_name().unwrap().to_str().unwrap()[5..].to_owned()
    };
    assert_eq!(song("Can I Kick It?"), "Can I Kick It？");
    assert_eq!(song("canyoufeelmy<3.tmpx"), "canyoufeelmy♥.tmpx");
    assert_eq!(song("100% Dundee"), "100⁒ Dundee");
    assert_eq!(song("What's $ [Live], ..."), "What's $ [Live], ...");
}

#[test]
fn shortens_long_names() {
    let mut song = song();
    song.set("TITLE", ["ü".repeat(300)]);
    let name = Naming::default().name(&song).unwrap();
    assert!(name.is_shortened);
    let file = name.path.file_name().unwrap();
    assert!((230..=240).contains(&file.len()));
    assert!(!Naming::default().name(&self::song()).unwrap().is_shortened);
}

#[test]
fn finds_names_that_phones_cant_tell_apart() {
    let paths = ["a/Lost", "a/b", "A/lost", "a/é", "a/E\u{301}"];
    let groups = collisions(paths.map(Path::new));
    assert_eq!(groups, [vec![0, 2], vec![3, 4]]);
}

#[test]
fn covers_go_next_to_the_discs() {
    let folder = |songs: &[&'static str]| album_folder(songs.iter().map(Path::new));
    assert_eq!(folder(&["a/b/1", "a/b/2"]), Path::new("a/b"));
    assert_eq!(
        folder(&["a/b/Disc 01/1", "a/b/Disc 02/1"]),
        Path::new("a/b")
    );
    assert_eq!(folder(&["a/b/Disc 02/1"]), Path::new("a/b"));
    assert_eq!(folder(&["a/bc/1", "a/b/1"]), Path::new("a"));
    assert_eq!(folder(&["1"]), Path::new(""));
}

proptest! {
    /// Nothing in a tag may lead out of the library.
    #[test]
    fn names_stay_in_the_library(artist in ".{1,300}", album in ".{1,20}", title in ".*") {
        let mut song = song();
        song.set("ALBUMARTIST", [artist]);
        song.set("ALBUM", [album]);
        song.set("TITLE", [title]);
        if let Ok(name) = Naming::default().name(&song) {
            let parts: Vec<_> = name.path.components().collect();
            prop_assert_eq!(parts.len(), 3);
            for part in parts {
                prop_assert!(matches!(part, std::path::Component::Normal(_)));
                prop_assert!(part.as_os_str().len() <= 240);
                prop_assert!(!part.as_os_str().to_str().unwrap().contains(char::is_control));
            }
        }
    }

    #[test]
    fn any_template_is_fine_or_an_error(template in ".*") {
        let _ = template.parse::<Template>();
    }
}
