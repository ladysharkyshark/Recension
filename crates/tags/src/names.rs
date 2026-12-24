//! What the tags are called in ID3 and MP4.
//!
//! The names on the left are the ones in FLAC. The others follow [Picard][picard],
//! and names that aren't here stay the same in every format.
//!
//! [picard]: https://picard-docs.musicbrainz.org/en/appendices/tag_mapping.html

/// Names with four letters are ID3 frames and MP4 atoms. Longer ones are the
/// description of a `TXXX` frame, or a name in iTunes' own namespace.
#[rustfmt::skip]
const NAMES: &[(&str, &str, &str)] = &[
    ("TITLE",                     "TIT2", "©nam"),
    ("TITLESORT",                 "TSOT", "sonm"),
    ("SUBTITLE",                  "TIT3", "SUBTITLE"),
    ("ARTIST",                    "TPE1", "©ART"),
    ("ARTISTSORT",                "TSOP", "soar"),
    ("ALBUM",                     "TALB", "©alb"),
    ("ALBUMSORT",                 "TSOA", "soal"),
    ("ALBUMARTIST",               "TPE2", "aART"),
    ("ALBUMARTISTSORT",           "TSO2", "soaa"),
    ("TRACKNUMBER",               "TRCK", "trkn"),
    ("DISCNUMBER",                "TPOS", "disk"),
    ("DISCSUBTITLE",              "TSST", "DISCSUBTITLE"),
    ("COMPOSER",                  "TCOM", "©wrt"),
    ("COMPOSERSORT",              "TSOC", "soco"),
    ("CONDUCTOR",                 "TPE3", "CONDUCTOR"),
    ("LYRICIST",                  "TEXT", "LYRICIST"),
    ("REMIXER",                   "TPE4", "REMIXER"),
    ("DATE",                      "TDRC", "©day"),
    ("ORIGINALDATE",              "TDOR", "ORIGINALDATE"),
    ("RELEASEDATE",               "TDRL", "RELEASEDATE"),
    ("GENRE",                     "TCON", "©gen"),
    ("GROUPING",                  "TIT1", "©grp"),
    ("MOOD",                      "TMOO", "MOOD"),
    ("BPM",                       "TBPM", "tmpo"),
    ("INITIALKEY",                "TKEY", "initialkey"),
    ("LANGUAGE",                  "TLAN", "LANGUAGE"),
    ("COMPILATION",               "TCMP", "cpil"),
    ("ITUNESADVISORY",            "ITUNESADVISORY", "rtng"),
    ("COMMENT",                   "COMM", "©cmt"),
    ("DESCRIPTION",               "DESCRIPTION", "desc"),
    ("LYRICS",                    "USLT", "©lyr"),
    ("WORK",                      "WORK", "©wrk"),
    ("MOVEMENTNAME",              "MVNM", "©mvn"),
    ("MEDIA",                     "TMED", "MEDIA"),
    ("LABEL",                     "TPUB", "LABEL"),
    ("ISRC",                      "TSRC", "ISRC"),
    ("COPYRIGHT",                 "TCOP", "cprt"),
    ("LICENSE",                   "WCOP", "LICENSE"),
    ("WEBSITE",                   "WOAR", "WEBSITE"),
    ("ENCODEDBY",                 "TENC", "©enc"),
    ("ENCODER",                   "ENCODER", "©too"),
    ("ENCODERSETTINGS",           "TSSE", "ENCODERSETTINGS"),
    ("RELEASECOUNTRY",            "MusicBrainz Album Release Country", "MusicBrainz Album Release Country"),
    ("RELEASESTATUS",             "MusicBrainz Album Status", "MusicBrainz Album Status"),
    ("RELEASETYPE",               "MusicBrainz Album Type", "MusicBrainz Album Type"),
    ("MUSICBRAINZ_ALBUMID",       "MusicBrainz Album Id", "MusicBrainz Album Id"),
    ("MUSICBRAINZ_ALBUMARTISTID", "MusicBrainz Album Artist Id", "MusicBrainz Album Artist Id"),
    ("MUSICBRAINZ_ARTISTID",      "MusicBrainz Artist Id", "MusicBrainz Artist Id"),
    ("MUSICBRAINZ_DISCID",        "MusicBrainz Disc Id", "MusicBrainz Disc Id"),
    ("MUSICBRAINZ_RELEASEGROUPID", "MusicBrainz Release Group Id", "MusicBrainz Release Group Id"),
    ("MUSICBRAINZ_RELEASETRACKID", "MusicBrainz Release Track Id", "MusicBrainz Release Track Id"),
    ("MUSICBRAINZ_TRACKID",       "UFID", "MusicBrainz Track Id"),
    ("MUSICBRAINZ_WORKID",        "MusicBrainz Work Id", "MusicBrainz Work Id"),
    ("ACOUSTID_ID",               "Acoustid Id", "Acoustid Id"),
    ("ACOUSTID_FINGERPRINT",      "Acoustid Fingerprint", "Acoustid Fingerprint"),
];

/// ID3 and MP4 store these pairs as one.
pub(crate) const PAIRS: [(&str, &str); 2] =
    [("TRACKNUMBER", "TRACKTOTAL"), ("DISCNUMBER", "DISCTOTAL")];

/// Which of the two other formats is meant.
#[derive(Clone, Copy)]
pub(crate) enum Format {
    Id3,
    Mp4,
}

impl Format {
    fn pick(self, row: &(&'static str, &'static str, &'static str)) -> &'static str {
        match self {
            Self::Id3 => row.1,
            Self::Mp4 => row.2,
        }
    }

    /// What the tag that FLAC calls `name` is called here, if it isn't the same.
    pub(crate) fn own(self, name: &str) -> Option<&'static str> {
        let row = NAMES.iter().find(|row| row.0.eq_ignore_ascii_case(name))?;
        Some(self.pick(row))
    }

    /// The opposite of [`own`](Self::own).
    pub(crate) fn common(self, own: &str) -> Option<&'static str> {
        // Programs disagree about the case of long names. For short ones, it matters.
        let is_same = |row: &&_| {
            let listed: &str = self.pick(row);
            listed == own || own.chars().count() > 4 && listed.eq_ignore_ascii_case(own)
        };
        NAMES.iter().find(is_same).map(|row| row.0)
    }
}

/// Turns a name from another format into one that FLAC allows.
pub(crate) fn allowed(name: &str) -> String {
    let allow = |c| {
        if matches!(c, ' '..='<' | '>'..='}') {
            c
        } else {
            '_'
        }
    };
    name.chars().map(allow).collect()
}
