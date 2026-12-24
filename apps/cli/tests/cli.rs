//! Runs the real program on a small library.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use recension_testkit::flac::Flac;
use serde_json::Value;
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
        format!("library     {library}\nfirst-page  {page}\ntheme       {theme}\n")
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
