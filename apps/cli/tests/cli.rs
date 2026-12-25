//! Runs the real program on a small library.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use recension_engine::core::names::DEFAULT_TEMPLATE;
use recension_testkit::flac::Flac;
use recension_testkit::musicbrainz::{FIRST, SECOND, album, save_answers, write_new_album};
use serde_json::{Value, json};
use tempfile::TempDir;

struct Home(TempDir);

impl Home {
    fn empty() -> Self {
        Self(TempDir::new().unwrap())
    }

    /// Settings and three files: a good one, a bad one, and one that isn't FLAC.
    fn with_music() -> Self {
        let home = Self::empty();
        let music = home.path().join("music");
        home.write(".config/recension/config.toml", b"library = '~/music'");
        let good = [
            "TITLE=Jóga",
            "ARTIST=Björk",
            "ALBUM=Homogenic",
            "ALBUMARTIST=Björk",
            "TRACKNUMBER=2",
            "DATE=1997-09-22",
            "MUSICBRAINZ_TRACKID=r",
            "MUSICBRAINZ_ALBUMID=b",
        ];
        home.write(
            "music/Homogenic/02.flac",
            &Flac::default().comments(good).build(),
        );
        home.write("music/Homogenic/02.lrc", b"[00:01.00]All these accidents");
        home.write("music/Homogenic/cover.jpg", b"");
        let bad = Flac::default()
            .comments(["TITLE=don't \x1b[31mpanic"])
            .build();
        home.write("music/01.flac", &bad);
        home.write("music/broken.flac", b"nonsense");
        assert!(music.exists());
        home
    }

    fn path(&self) -> &Path {
        self.0.path()
    }

    fn write(&self, path: &str, content: &[u8]) {
        let path = self.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_recension"));
        command.args(args).env_clear().env("HOME", self.path());
        // Tests must not ask the real MusicBrainz.
        command.env("HTTPS_PROXY", "http://127.0.0.1:1");
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    /// What it prints, if it works.
    fn ask(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.ask(args)).unwrap()
    }

    /// What it complains about.
    fn fail(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(!output.status.success(), "{output:?}");
        String::from_utf8(output.stderr).unwrap()
    }

    /// Types `input` at the prompt. Returns stdout and stderr.
    fn type_in(&self, input: &str) -> (String, String) {
        let mut program = self
            .command(&[])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = program.stdin.take().unwrap();
        stdin.write_all(input.as_bytes()).unwrap();
        drop(stdin);
        let output = program.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let text = |bytes| String::from_utf8(bytes).unwrap();
        (text(output.stdout), text(output.stderr))
    }
}

#[test]
fn explains_how_to_start() {
    let home = Home::empty();
    let error = home.fail(&["albums"]);
    assert!(error.contains(".config/recension/config.toml"), "{error}");
    assert!(error.contains("library = "), "{error}");

    let home = Home::with_music();
    assert!(home.fail(&["albums"]).contains("do a scan first"));
}

#[test]
fn scans_and_lists() {
    let home = Home::with_music();
    assert_eq!(home.ask(&["scan"]), "5 files: 5 new, 0 changed, 0 gone\n");
    assert_eq!(home.ask(&["s"]), "5 files: 0 new, 0 changed, 0 gone\n");
    assert_eq!(
        home.ask(&["scan", "--full"]),
        "5 files: 0 new, 5 changed, 0 gone\n"
    );
    assert_eq!(
        home.ask(&["albums", "bjork"]),
        "a1  Björk  1997  Homogenic  1 track\n1 album\n"
    );
    assert_eq!(home.ask(&["tracks", "-p", "cover"]).lines().count(), 2);
    let unreadable = home.ask(&["tracks", "--problem", "unreadable"]);
    assert!(unreadable.starts_with("Couldn't read broken.flac: "));
    assert!(unreadable.ends_with("\n0 tracks\n"));
}

#[test]
fn shows_details() {
    let home = Home::with_music();
    home.ask(&["scan"]);
    let album = home.ask(&["show", "a1"]);
    assert!(album.contains("Covers    Homogenic/cover.jpg\n"), "{album}");
    assert!(album.contains("\nt1  02  Jóga"), "{album}");
    let track = home.ask(&["show", "t1"]);
    assert!(
        track.contains("Lyrics files    Homogenic/02.lrc\n"),
        "{track}"
    );
    assert!(track.contains("\nALBUMARTIST=Björk\n"), "{track}");
    assert_eq!(home.fail(&["show", "t9"]), "recension: there is no t9\n");
}

#[test]
fn tags_cannot_control_the_terminal() {
    let home = Home::with_music();
    home.ask(&["scan"]);
    for command in [&["tracks"][..], &["show", "t2"], &["show", "a2"]] {
        let text = home.ask(command);
        assert!(text.contains("[31mpanic"), "{text}");
        assert!(!text.contains('\x1b'), "{text}");
    }
}

#[test]
fn prints_json() {
    let home = Home::with_music();
    home.ask(&["scan"]);

    let tracks = home.json(&["tracks", "--json"]);
    assert_eq!(tracks["tracks"].as_array().unwrap().len(), 2);
    assert_eq!(tracks["tracks"][0]["id"], "t1");
    assert_eq!(tracks["tracks"][0]["path"], "Homogenic/02.flac");
    assert_eq!(tracks["tracks"][1]["title"], "don't \x1b[31mpanic");
    assert_eq!(tracks["unreadable"][0]["path"], "broken.flac");

    let albums = home.json(&["albums", "--json", "-p", "cover"]);
    assert_eq!(albums["albums"].as_array().unwrap().len(), 1);
    assert_eq!(albums["albums"][0]["problems"][0]["kind"], "cover");

    let problems = home.json(&["problems", "--json"]);
    assert_eq!(problems["cover"], 1);
    assert_eq!(problems["unreadable"], 1);
}

#[test]
fn has_a_prompt() {
    let home = Home::with_music();
    let (out, errors) = home.type_in("s\n\na bjork\nt don't -p lyrics\nw t9\nnope\nw t1\nq\np\n");
    let expected = "Recension. Type h for help.\n\
        Nothing has been scanned yet. Type s to start.\n\
        5 files: 5 new, 0 changed, 0 gone\n\
        a1  Björk  1997  Homogenic  1 track\n\
        1 album\n\
        t2  -  -";
    assert!(out.starts_with(expected), "{out}");
    assert!(out.contains("\n1 track\nFile "), "{out}");
    assert!(!out.contains("mbid"), "it went on after q: {out}");
    assert!(errors.contains("there is no t9"), "{errors}");
    assert!(errors.contains("nope"), "{errors}");
}

/// The end of the input also ends the prompt, and a scan refreshes the lists.
#[test]
fn the_prompt_notices_new_files() {
    let home = Home::with_music();
    home.ask(&["scan"]);
    home.write("music/new.flac", &Flac::default().build());
    let (out, _) = home.type_in("t\ns\nt\n");
    assert!(out.contains("\n2 tracks\n"), "{out}");
    assert!(out.ends_with("\n3 tracks\n"), "{out}");
}

#[test]
fn stops_quietly_when_nobody_reads() {
    let home = Home::with_music();
    for number in 0..3000 {
        home.write(&format!("music/x/{number}.flac"), b"");
    }
    home.ask(&["scan"]);
    let mut program = home
        .command(&["tracks"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(program.stdout.take());
    let output = program.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
}

#[test]
fn changes_settings() {
    let home = Home::empty();
    fs::create_dir_all(home.path().join("my music")).unwrap();
    assert!(home.fail(&["config"]).contains("no music folder yet"));
    let shown = home.ask(&["config", "library", "~/my music"]);
    let library = home.path().join("my music");
    let expected = |page, theme| {
        let library = library.display();
        format!(
            "library          {library}\nfirst-page       {page}\n\
             theme            {theme}\nlossy-copy       -\nlossy-bitrate    96\n\
             name-template    {DEFAULT_TEMPLATE}\ntrash-originals  false\n\
             countries        US XW\n"
        )
    };
    assert_eq!(shown, expected("albums", "system"));

    let (out, errors) = home.type_in("c first-page to-fix\nc theme purple\n");
    assert!(out.ends_with(&expected("to-fix", "system")), "{out}");
    assert!(errors.contains("system, light, dark"), "{errors}");
    assert_eq!(home.ask(&["config"]), expected("to-fix", "system"));

    assert!(
        home.fail(&["config", "library", "~/none"])
            .contains("no folder at")
    );
    assert_eq!(home.ask(&["config"]), expected("to-fix", "system"));
}

/// The prompt splits at spaces, and has to use the new folder from then on.
#[test]
fn the_prompt_can_switch_libraries() {
    let home = Home::with_music();
    home.write("other music/1.flac", &Flac::default().build());
    let (out, _) = home.type_in("s\nc library ~/other music\ns\nt\n");
    assert!(out.contains("1 file: 1 new, 0 changed, 5 gone"), "{out}");
    assert!(out.ends_with("\n1 track\n"), "{out}");
}

/// Music that can be encoded, and an empty folder for the copy.
fn home_with_lossy_copy() -> Home {
    let home = Home::empty();
    let config = b"library = '~/music'\nlossy-copy = '~/phone'";
    home.write(".config/recension/config.toml", config);
    let song = Flac::default().sound(&[0; 2000]);
    home.write("music/a/1.flac", &song.build());
    home.write("music/a/1.lrc", b"[00:01.00]La");
    fs::create_dir(home.path().join("phone")).unwrap();
    home
}

#[test]
fn syncs_after_asking() {
    let home = home_with_lossy_copy();
    let copy = home.path().join("phone/a/1.opus");
    let plan = "2 files: 2 new, 0 changed, 0 gone\n\
        encode  a/1.opus\n\
        copy    a/1.lrc\n\
        The lossy copy: 1 to encode, 1 to copy\n";
    let mut lines: Vec<_> = plan.lines().collect();
    lines[1..3].sort_unstable();
    let dry_run = home.ask(&["sync", "--dry-run"]);
    let mut dry_lines: Vec<_> = dry_run.lines().collect();
    dry_lines[1..3].sort_unstable();
    assert_eq!(dry_lines, lines);
    assert!(!copy.exists());

    // There's no one to say yes.
    let mut command = home.command(&["sync"]);
    let output = command.stdin(Stdio::null()).output().unwrap();
    assert!(!output.status.success(), "{output:?}");
    assert!(!copy.exists());
    let (_, errors) = home.type_in("y\nn\n");
    assert_eq!(errors, "nothing changed\n");
    assert!(!copy.exists());

    let (out, errors) = home.type_in("y\ny\n");
    assert!(out.contains("Continue? [y/N] "), "{out}");
    assert!(
        out.ends_with("The lossy copy: 1 encoded, 1 copied\n"),
        "{out}"
    );
    assert_eq!(errors, "");
    assert!(copy.exists());
    let out = home.ask(&["sync", "--yes"]);
    assert!(out.ends_with("\nThe lossy copy is up to date.\n"), "{out}");
}

#[test]
fn a_sync_asks_twice_if_something_looks_wrong() {
    let home = home_with_lossy_copy();
    home.write("phone/holiday.jpg", b"beach");
    let error = home.fail(&["sync", "--yes"]);
    assert!(error.contains("without --yes"), "{error}");
    let (out, _) = home.type_in("y\ny\nn\n");
    assert!(
        out.contains("trash   holiday.jpg (Recension didn't put it there)\n"),
        "{out}"
    );
    assert!(
        out.contains("This removes 1 of the 1 file in the lossy copy.\n"),
        "{out}"
    );
    assert!(out.contains("Are you sure? [y/N] "), "{out}");
    assert!(!home.path().join("phone/a").exists());
    assert!(home.path().join("phone/holiday.jpg").exists());

    let (out, _) = home.type_in("y\ny\ny\n");
    assert!(
        out.contains("1 encoded, 1 copied, 1 moved to the trash"),
        "{out}"
    );
    let trash = home.path().join(".local/share/Trash/files/holiday.jpg");
    assert_eq!(fs::read(trash).unwrap(), b"beach");
}

#[test]
fn a_sync_says_what_failed() {
    let home = home_with_lossy_copy();
    let mut damaged = Flac::default().sound(&[0; 2000]).build();
    damaged.truncate(damaged.len() - 100);
    home.write("music/a/2.flac", &damaged);
    let output = home.run(&["sync", "--yes"]);
    assert!(!output.status.success());
    let out = String::from_utf8(output.stdout).unwrap();
    assert!(
        out.contains("Couldn't update a/2.opus: the file is damaged"),
        "{out}"
    );
    assert!(out.ends_with("1 encoded, 1 copied, 1 failed\n"), "{out}");
}

#[test]
fn a_sync_needs_a_folder() {
    let home = Home::with_music();
    let error = home.fail(&["sync"]);
    assert!(error.contains("recension config lossy-copy"), "{error}");
}

/// Writes Homogenic without a release ID.
fn write_homogenic(home: &Home, folder: &str, titles: &[&str]) {
    for (index, song) in album(titles).iter().enumerate() {
        home.write(&format!("{folder}/{}.flac", index + 1), song);
    }
}

fn homogenic() -> Home {
    let home = Home::empty();
    home.write(".config/recension/config.toml", b"library = '~/music'");
    write_homogenic(&home, "music/H", &["Hunter", "Jóga"]);
    home.ask(&["scan"]);
    save_answers(&home.path().join(".cache/recension/musicbrainz"));
    home
}

#[test]
fn finds_releases_and_lets_you_choose() {
    let home = homogenic();
    let found = home.ask(&["match"]);
    let expected = "a1  Björk  Homogenic  1997-09-22, US, CD, One Little \u{fffd}[31mIndian TPLP 71  \
        check this: 2 editions fit equally well\n\
        1 album without a release in the files: 1 found, 1 of them to check\n";
    assert_eq!(found, expected);

    let link = format!("https://musicbrainz.org/release/{SECOND}");
    let chosen = home.ask(&["release", "a1", &link]);
    assert!(chosen.contains("1. 1997-09-22, JP, CD"), "{chosen}");
    assert!(chosen.ends_with("\nNumber 1: chosen by you\n"), "{chosen}");
    // A new search doesn't change that.
    assert!(home.ask(&["match"]).contains(", JP, CD"));
    assert!(home.ask(&["match", "a1"]).contains("1. 1997-09-22, JP, CD"));

    let undone = home.ask(&["release", "a1", "--undo"]);
    assert!(undone.contains("1. 1997-09-22, US, CD"), "{undone}");
    assert!(home.ask(&["match"]).contains(", US, CD"));
}

#[test]
fn prefers_the_countries_in_the_settings() {
    let home = homogenic();
    let settings = home.ask(&["config", "countries", "jp", "DE"]);
    assert!(settings.contains("countries        JP DE\n"), "{settings}");
    assert!(home.ask(&["match"]).contains(", JP, CD"));
    let error = home.fail(&["config", "countries", "Japan"]);
    assert!(error.contains("two-letter codes"), "{error}");
}

#[test]
fn compares_a_folder_outside_the_library() {
    let home = homogenic();
    write_homogenic(&home, "new music", &["Hunter", "Joga"]);
    let result = home.ask(&["match", "~/new", "music"]);
    assert!(
        result.starts_with("Homogenic by Björk, 2 tracks\n"),
        "{result}"
    );
    assert!(result.contains("your file says Joga\n"), "{result}");
    // Nothing is remembered about it.
    let picks = home.json(&["match", "--json"]);
    assert_eq!(picks["albums"].as_array().unwrap().len(), 1);
    assert!(home.fail(&["match", "~/.config"]).contains("no music"));
}

#[test]
fn prints_releases_as_json() {
    let home = homogenic();
    let picks = home.json(&["match", "--json"]);
    assert_eq!(picks["albums"][0]["id"], "a1");
    assert_eq!(picks["albums"][0]["verdict"], "check");
    assert_eq!(picks["albums"][0]["release"]["id"], FIRST);
    let editions = home.json(&["match", "a1", "--json"]);
    let releases = &editions["albums"][0]["releases"];
    assert_eq!(releases.as_array().unwrap().len(), 2);
    assert_eq!(releases[1]["countries"], json!(["JP"]));
    assert_eq!(releases[1]["reasons"][0], "same 2 tracks");
}

#[test]
fn explains_what_it_needs_to_match() {
    let home = homogenic();
    assert!(home.fail(&["match", "t1"]).contains("t1 is a track"));
    assert!(home.fail(&["match", "a9"]).contains("there is no a9"));
    let error = home.fail(&["release", "a1", "https://example.com"]);
    assert!(
        error.contains("https://musicbrainz.org/release/"),
        "{error}"
    );
    assert!(!home.run(&["release", "a1"]).status.success());
}

/// Two songs with lyrics and a cover, so that nothing has to go online.
fn new_music() -> Home {
    let home = homogenic();
    fs::remove_dir_all(home.path().join("music/H")).unwrap();
    home.write("music/other.flac", &Flac::default().build());
    write_new_album(&home.path().join("new music"));
    home
}

const NEW_FILES: [&str; 5] = [
    "01 - Hunter.flac",
    "01 - Hunter.lrc",
    "02 - Jóga.flac",
    "02 - Jóga.lrc",
    "cover.png",
];

#[test]
fn imports_after_asking() {
    let home = new_music();
    let album = home.path().join("music/Björk/Homogenic");
    let plan = home.ask(&["import", "--dry-run", "~/new", "music"]);
    assert!(plan.contains("1. Homogenic by Björk, 2 songs"), "{plan}");
    assert!(plan.contains("check this: 2 editions"), "{plan}");
    for name in NEW_FILES {
        let line = format!("   new    Björk/Homogenic/{name}\n");
        assert!(plan.contains(&line), "{line}{plan}");
    }
    assert!(plan.contains("tag    ARTIST: Bjork → Björk\n"), "{plan}");
    assert!(
        !plan.contains("BARCODE") && !plan.contains("MEDIA"),
        "{plan}"
    );
    assert!(
        plan.contains("keep   COMMENT: from example.com\n"),
        "{plan}"
    );
    assert!(plan.contains("rip.log\n"), "{plan}");
    assert!(plan.contains("1 album to import: 5 new files"), "{plan}");
    let all = home.ask(&["import", "--dry-run", "--tags", "~/new music"]);
    assert!(all.contains("tag    MEDIA: - → CD\n"), "{all}");
    let removed = ["import", "-n", "--remove-tag", "comment", "~/new music"];
    let removed = home.ask(&removed);
    let line = "tag    COMMENT: from example.com → removed\n";
    assert!(removed.contains(line), "{removed}");

    let (_, errors) = home.type_in("i ~/new music\nn\n");
    assert_eq!(errors, "nothing changed\n");
    assert!(!album.exists());

    // Take the other edition instead.
    let (out, errors) = home.type_in("i ~/new music\n1\n2\ny\n");
    assert_eq!(errors, "", "{out}");
    assert!(out.ends_with("Imported Homogenic\n"), "{out}");
    let names = fs::read_dir(&album).unwrap();
    let mut names: Vec<_> = names.map(|file| file.unwrap().file_name()).collect();
    names.sort();
    assert_eq!(names, NEW_FILES);
    assert!(home.path().join("new music/0.flac").exists());
    let albums = home.json(&["albums", "--json"]);
    assert!(albums.to_string().contains(SECOND), "{albums}");
}

#[test]
fn an_import_leaves_out_what_is_not_clear() {
    let home = new_music();
    let out = home.ask(&["import", "--yes", "~/new music"]);
    assert!(out.ends_with("Imported Homogenic\n"), "{out}");
    let output = home.run(&["import", "--yes", "~/new music"]);
    assert!(!output.status.success());
    let out = String::from_utf8(output.stdout).unwrap();
    assert!(out.contains("? it's already in the library\n"), "{out}");

    let (out, errors) = home.type_in("i ~/new music\nwhat\nr\ny\n");
    assert_eq!(errors, "", "{out}");
    assert!(out.contains("trash  Björk/Homogenic/cover.png"), "{out}");
    assert!(out.ends_with("Imported Homogenic\n"), "{out}");
    let trash = home.path().join(".local/share/Trash/files");
    assert_eq!(fs::read_dir(trash).unwrap().count(), 5);
}

#[test]
fn an_import_without_a_release_keeps_the_tags() {
    let home = new_music();
    fs::remove_file(home.path().join("new music/1.flac")).unwrap();
    // A track is missing.
    let error = home.fail(&["import", "--yes", "~/new music"]);
    assert!(error.contains("nothing to import"), "{error}");
    let (out, errors) = home.type_in("i ~/new music\no\ny\n");
    assert_eq!(errors, "", "{out}");
    let song = home.path().join("music/Bjork/Homogenic/01 - Hunter.flac");
    assert!(song.exists(), "{out}");
}

#[test]
fn explains_what_it_cannot_import() {
    let home = new_music();
    let error = home.fail(&["import", "~/music"]);
    assert!(
        error.contains("shares a folder with the library"),
        "{error}"
    );
    assert!(home.fail(&["import", "~/none"]).contains("couldn't read"));
    assert!(!home.run(&["import"]).status.success());
    let out = home.ask(&["import", "--give-up"]);
    assert_eq!(out, "Nothing is left of the interrupted import.\n");
}

/// One loud second.
fn hi_res(title: &str) -> Vec<u8> {
    let song = Flac {
        sample_rate: 96_000,
        bit_depth: 24,
        channels: 1,
        ..Flac::default()
    };
    let samples: Vec<_> = (0..96_000).map(|n| (n % 200 - 100) * 50_000).collect();
    let tags = [format!("TITLE={title}"), format!("ALBUM={title}")];
    song.comments(tags).sound(&samples).build()
}

#[test]
fn converts_after_asking() {
    let home = Home::with_music();
    let old = hi_res("Loud");
    home.write("music/Loud/1.flac", &old);
    home.write("music/More/1.flac", &hi_res("More"));
    home.ask(&["scan"]);
    let file = home.path().join("music/Loud/1.flac");

    let plan = home.ask(&["convert", "--dry-run"]);
    let line = "Loud by unknown\n   1 song: FLAC, 24-bit, 96 kHz, mono → 16-bit, 48 kHz\n";
    assert!(plan.contains(line), "{plan}");
    assert!(plan.contains("2 albums to convert: 2 songs"), "{plan}");
    let (_, errors) = home.type_in("v\nn\n");
    assert_eq!(errors, "nothing changed\n");
    assert_eq!(fs::read(&file).unwrap(), old);

    let albums = home.ask(&["albums", "loud"]);
    let id = albums.split_whitespace().next().unwrap();
    // The scan comes with a new album, which moves the others.
    home.write("music/0/1.flac", &hi_res("Another"));
    let out = home.ask(&["convert", "--yes", id]);
    assert!(out.ends_with("Converted Loud by unknown\n"), "{out}");
    assert!(!out.contains("Another") && !out.contains("More"), "{out}");
    let trash = home.path().join(".local/share/Trash/files/1.flac");
    assert_eq!(fs::read(trash).unwrap(), old);
    let left = home.ask(&["tracks", "--problem", "format"]);
    assert!(left.ends_with("\n2 tracks\n"), "{left}");
    assert_eq!(
        home.fail(&["convert", "a99"]),
        "recension: there is no a99\n"
    );
}

#[test]
fn does_not_undo_an_edit_after_converting() {
    let home = Home::with_music();
    home.write("music/Loud/1.flac", &hi_res("Loud"));
    home.ask(&["scan"]);
    let albums = home.ask(&["albums", "loud"]);
    let id = albums.split_whitespace().next().unwrap();

    let input = format!("e {id} -y --set MOOD=Calm\nv {id} -y\nu\n");
    let (out, errors) = home.type_in(&input);
    assert_eq!(errors, "", "{out}");
    let error = "Couldn't undo the changes to Loud: Loud/1.flac: it has just been changed\n";
    assert!(out.ends_with(error), "{out}");
    let library = home.json(&["tracks", "loud", "--json"]);
    let song = library["tracks"][0]["id"].as_str().unwrap();
    let shown = home.ask(&["show", song]);
    assert!(
        shown.contains("Calm") && shown.contains("16-bit"),
        "{shown}"
    );
}

/// The tags of a song, in the order of the file.
fn tags(home: &Home, id: &str) -> String {
    home.ask(&["show", id])
}

#[test]
fn fixes_after_asking() {
    let home = homogenic();
    let samples = [100, -100].repeat(44_100);
    for (index, title) in ["Hunter", "Jóga"].iter().enumerate() {
        let tags = [
            format!("TITLE={title}"),
            format!("TRACKNUMBER={}", index + 1),
            "ARTIST=Bjork".to_owned(),
            "ALBUM=Homogenic".to_owned(),
        ];
        let tags = tags.into_iter().chain([format!(
            "MUSICBRAINZ_RELEASEGROUPID={}",
            recension_testkit::musicbrainz::GROUP
        )]);
        let song = Flac::default().comments(tags).sound(&samples);
        home.write(&format!("music/H/{}.flac", index + 1), &song.build());
    }
    let song = home.path().join("music/H/1.flac");
    let before = fs::read(&song).unwrap();
    home.ask(&["scan"]);

    let plan = home.ask(&["fix", "mbid", "--dry-run"]);
    assert!(plan.contains("tag    ARTIST: Bjork → Björk\n"), "{plan}");
    assert!(plan.contains("release  1997-09-22, US"), "{plan}");
    assert!(!plan.contains('\x1b'), "{plan}");
    assert!(
        plan.ends_with("\n1 album to change: new tags for 2 songs\n"),
        "{plan}"
    );
    let kept = home.ask(&["fix", "mbid", "a1", "-n", "--keep", "artist", "--tags"]);
    assert!(!kept.contains("tag    ARTIST:"), "{kept}");
    assert!(kept.contains("MEDIA: - → CD\n"), "{kept}");
    let (_, errors) = home.type_in("f mbid\nn\n");
    assert_eq!(errors, "nothing changed\n");
    assert_eq!(fs::read(&song).unwrap(), before);

    // Take the other edition instead, and go back.
    let (out, errors) = home.type_in("f mbid a1\n1\n2\ny\na -p mbid\nu\nu\n");
    assert_eq!(errors, "there's nothing to undo\n", "{out}");
    assert!(out.contains("Changed Homogenic\n"), "{out}");
    assert!(out.ends_with("Undid the changes to Homogenic\n"), "{out}");
    assert!(tags(&home, "t1").contains("Bjork"));

    let out = home.ask(&["fix", "mbid", "--yes"]);
    assert!(out.ends_with("Changed Homogenic\n"), "{out}");
    assert!(tags(&home, "t1").contains(FIRST));
    let out = home.ask(&["fix", "mbid"]);
    assert!(out.ends_with("There's nothing to change.\n"), "{out}");
    assert_eq!(home.ask(&["fix", "tags"]), "There's nothing to fix.\n");
    assert!(home.fail(&["fix", "format"]).contains("lyrics, cover"));
    assert!(home.fail(&["fix", "a9"]).contains("there is no a9"));
}

#[test]
fn edits_tags_lyrics_and_covers() {
    let home = new_music();
    home.ask(&["import", "--yes", "~/new music"]);
    let library = home.json(&["tracks", "hunter", "--json"]);
    let song = library["tracks"][0]["id"].as_str().unwrap();

    let genres = ["--set", "GENRE=Trip hop", "--set", "GENRE=Pop"];
    let changes = [&["edit", song, "--remove", "comment", "-y"], &genres[..]].concat();
    let out = home.ask(&changes);
    assert!(out.contains("GENRE: - → Trip hop; Pop\n"), "{out}");
    assert!(
        out.contains("COMMENT: from example.com → removed\n"),
        "{out}"
    );
    assert!(out.ends_with("Changed Homogenic\n"), "{out}");

    let (out, errors) = home.type_in(&format!(
        "e {song}\nGENRE+=Dream pop\nA\u{e4}=1\nCOMMENT=mine\ny\n"
    ));
    assert_eq!(errors, "", "{out}");
    assert!(out.contains("GENRE: Trip hop; Pop → Trip hop; Pop; Dream pop"));
    assert!(out.contains("a tag can't have the name"), "{out}");
    let shown = tags(&home, song);
    assert!(
        shown.contains("Dream pop") && shown.contains("mine"),
        "{shown}"
    );

    home.write("my lyrics.lrc", b"[00:00.20]My own");
    let input = format!("e {song} -y --lyrics ~/my lyrics.lrc\nu\n");
    let (out, errors) = home.type_in(&input);
    assert_eq!(errors, "", "{out}");
    let file = "Björk/Homogenic/01 - Hunter.lrc";
    assert!(out.contains(&format!("   trash  {file}\n   new    {file}\n")));
    let lyrics = home.path().join("music").join(file);
    assert_eq!(fs::read(lyrics).unwrap(), b"[00:00.10]Hunter");
    let album = home.json(&["albums", "homogenic", "--json"]);
    let album = album["albums"][0]["id"].as_str().unwrap();
    let error = home.fail(&["edit", album, "-y", "--lyrics", "~/my lyrics.lrc"]);
    assert!(error.contains("a single track"), "{error}");
    let error = home.fail(&["edit", album, "-y", "--cover", "~/my lyrics.lrc"]);
    assert!(error.contains("my lyrics.lrc"), "{error}");
    let out = home.ask(&["edit", album, "-y", "--cover", "~/new music/cover.png"]);
    assert!(out.contains("trash  Björk/Homogenic/cover.png"), "{out}");
}
