//! Plans changes to imaginary copies, and carries them out.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use proptest::prelude::*;
use recension_core::file::{FileKind, Stamp};
use recension_core::library::{Library, Unreadable};
use recension_core::lossy::{
    Action, Error, Existing, Leftover, Made, Method, Note, Picture, Plan, Settings, Situation, plan,
};
use recension_core::tags::Tags;
use recension_core::track::{Audio, Codec, Track};

/// A library and its copy, without any real files.
#[derive(Clone, Default)]
struct World {
    songs: BTreeMap<PathBuf, Track>,
    damaged: Vec<Unreadable>,
    files: HashMap<PathBuf, Stamp>,
    unreadable_folders: Vec<PathBuf>,
    copy: HashMap<PathBuf, Stamp>,
    made: HashMap<PathBuf, Made>,
    settings: Settings,
    trash: Vec<PathBuf>,
    clock: i64,
}

impl World {
    /// Songs are stereo FLAC files, and say in their title where they started.
    fn new(files: &[&str]) -> Self {
        let mut world = Self::default();
        for file in files {
            world.add(file);
        }
        world
    }

    fn now(&mut self) -> i64 {
        self.clock += 1;
        self.clock
    }

    fn add(&mut self, file: &str) {
        let time = self.now();
        let stamp = Stamp {
            size: 1000 + time.cast_unsigned(),
            modified: time,
            changed: time,
        };
        self.files.insert(file.into(), stamp);
        if FileKind::of(Path::new(file)) == FileKind::Audio {
            let mut tags = Tags::default();
            tags.push("TITLE", file);
            let codec = match file.rsplit('.').next().unwrap() {
                "mp3" => Codec::Mp3,
                "opus" => Codec::Opus,
                "wv" => Codec::WavPack,
                "wav" => Codec::Pcm,
                _ => Codec::Flac,
            };
            let audio = Audio {
                codec,
                sample_rate: 44_100,
                bit_depth: Some(16),
                channels: 2,
                duration: Duration::from_secs(180),
                md5: None,
                has_picture: false,
                has_stray_id3: false,
            };
            let path = PathBuf::from(file);
            self.songs.insert(path.clone(), Track { path, audio, tags });
        }
    }

    fn remove(&mut self, file: &str) {
        self.files.remove(Path::new(file)).unwrap();
        self.songs.remove(Path::new(file));
    }

    fn rename(&mut self, from: &str, to: &str) {
        let mut stamp = self.files.remove(Path::new(from)).unwrap();
        stamp.changed = self.now();
        self.files.insert(to.into(), stamp);
        if let Some(mut song) = self.songs.remove(Path::new(from)) {
            song.path = to.into();
            self.songs.insert(to.into(), song);
        }
    }

    /// Makes a copy with the same time.
    fn duplicate(&mut self, from: &str, to: &str) {
        self.files.insert(to.into(), self.files[Path::new(from)]);
        let mut song = self.song(from).clone();
        song.path = to.into();
        self.songs.insert(to.into(), song);
    }

    fn damage(&mut self, file: &str) {
        self.songs.remove(Path::new(file)).unwrap();
        self.damaged.push(Unreadable {
            path: file.into(),
            error: "broken".into(),
        });
    }

    fn song(&mut self, file: &str) -> &mut Track {
        self.songs.get_mut(Path::new(file)).unwrap()
    }

    fn try_plan(&self) -> Result<Plan, Error> {
        let others = self.files.keys().filter(|file| {
            !self.songs.contains_key(*file) && !self.damaged.iter().any(|d| d.path == **file)
        });
        let library = Library::new(
            self.songs.values().cloned().collect(),
            others.cloned().collect(),
            self.damaged.clone(),
        );
        plan(&Situation {
            library: &library,
            files: &self.files,
            unreadable_folders: &self.unreadable_folders,
            copy: &self.copy,
            made: &self.made,
            settings: self.settings,
        })
    }

    fn plan(&self) -> Plan {
        self.try_plan().unwrap()
    }

    /// Does everything, and panics if that would lose something.
    fn run(&mut self) -> Plan {
        let plan = self.plan();
        for action in &plan.actions {
            match action {
                Action::Move {
                    from,
                    to,
                    origin,
                    existing,
                } => {
                    self.make_room(to, *existing);
                    let stamp = self.copy.remove(from).expect("there's something to move");
                    let mut made = self.made.remove(from).unwrap();
                    made.origin = origin.clone();
                    self.copy.insert(to.clone(), stamp);
                    self.made.insert(to.clone(), made);
                }
                Action::Make {
                    output,
                    origin,
                    existing,
                    ..
                } => {
                    self.make_room(output, *existing);
                    let time = self.now();
                    let stamp = Stamp {
                        size: 100,
                        modified: time,
                        changed: time,
                    };
                    let origin = origin.clone();
                    self.copy.insert(output.clone(), stamp);
                    self.made.insert(output.clone(), Made { origin, stamp });
                }
                Action::Delete(file) => {
                    let made = self.made.remove(file).expect("we made it");
                    assert_ne!(made.origin.method, Method::Copy, "{file:?} may be the last");
                    assert_eq!(self.copy.remove(file), Some(made.stamp), "{file:?} changed");
                }
                Action::Trash(file, _) => {
                    self.made.remove(file);
                    self.copy.remove(file).expect("there's something to trash");
                    self.trash.push(file.clone());
                }
            }
        }
        for file in &plan.forget {
            assert!(!self.copy.contains_key(file));
            self.made.remove(file).expect("we remember it");
        }
        plan
    }

    fn make_room(&mut self, file: &Path, existing: Existing) {
        match existing {
            Existing::None => assert!(!self.copy.contains_key(file), "{file:?} is in the way"),
            Existing::Replace => {
                assert_eq!(self.copy.get(file), Some(&self.made[file].stamp));
            }
            Existing::Trash => {
                self.copy.remove(file).expect("there's something to trash");
                self.trash.push(file.to_owned());
            }
        }
    }

    fn copied(&self) -> Vec<&str> {
        let mut files: Vec<_> = self.copy.keys().map(|f| f.to_str().unwrap()).collect();
        files.sort_unstable();
        files
    }
}

/// What gets made, and from what.
fn makes(plan: &Plan) -> Vec<(&str, &str, Method)> {
    plan.actions
        .iter()
        .filter_map(|action| match action {
            Action::Make { output, origin, .. } => Some((
                origin.source.to_str().unwrap(),
                output.to_str().unwrap(),
                origin.method,
            )),
            _ => None,
        })
        .collect()
}

fn picture(plan: &Plan) -> &Picture {
    match &plan.actions[..] {
        [Action::Make { picture, .. }, ..] => picture,
        other => panic!("{other:?}"),
    }
}

fn note(plan: &Plan) -> &Note {
    match &plan.notes[..] {
        [(_, note)] => note,
        other => panic!("{other:?}"),
    }
}

#[test]
fn treats_each_kind_of_file_differently() {
    let files = ["a/1.flac", "a/2.wav", "a/3.mp3", "a/1.lrc", "a/Cover.JPG"];
    let mut world = World::new(&files);
    world.add("a/back.png");
    world.add("a/rip.log");
    let plan = world.run();
    assert_eq!(
        makes(&plan),
        [
            ("a/1.lrc", "a/1.lrc", Method::Copy),
            ("a/1.flac", "a/1.opus", Method::Opus),
            ("a/2.wav", "a/2.opus", Method::Opus),
            ("a/3.mp3", "a/3.mp3", Method::Copy),
            ("a/Cover.JPG", "a/Cover.avif", Method::Avif),
            ("a/rip.log", "a/rip.log", Method::Copy),
        ]
    );
    assert_eq!(plan.notes, []);
    assert_eq!(world.plan().actions, []);
}

/// `tb` deleted the whole copy.
#[test]
fn refuses_an_empty_library() {
    let mut world = World::new(&["1.flac"]);
    world.run();
    world.remove("1.flac");
    assert_eq!(world.try_plan(), Err(Error::EmptyLibrary));
}

/// `tb` skipped it, because it was newer than the source.
#[test]
fn makes_a_cut_off_file_again() {
    let mut world = World::new(&["1.flac"]);
    world.run();
    world.copy.get_mut(Path::new("1.opus")).unwrap().size -= 50;
    let plan = world.run();
    assert_eq!(makes(&plan).len(), 1);
    assert_eq!(world.plan().actions, []);
}

/// `tb` only compared the size of copied files.
#[test]
fn notices_an_edit_of_the_same_size() {
    let mut world = World::new(&["1.lrc", "2.flac"]);
    world.run();
    let time = world.now();
    let stamp = world.files.get_mut(Path::new("1.lrc")).unwrap();
    (stamp.modified, stamp.changed) = (time, time);
    assert_eq!(makes(&world.run()), [("1.lrc", "1.lrc", Method::Copy)]);

    // Even if the program hides it.
    world.files.get_mut(Path::new("1.lrc")).unwrap().changed = time + 1;
    assert_eq!(makes(&world.run()), [("1.lrc", "1.lrc", Method::Copy)]);
}

/// `tb` only looked for newer sources.
#[test]
fn notices_an_older_replacement() {
    let mut world = World::new(&["1.flac", "1.lrc", "cover.png"]);
    world.run();
    for stamp in world.files.values_mut() {
        stamp.modified -= 100;
    }
    assert_eq!(makes(&world.run()).len(), 3);
}

/// `tb` encoded both to the same place, and the last one won.
#[test]
fn skips_files_that_would_get_the_same_name() {
    for other in ["1.opus", "1.wav", "1.OPUS"] {
        let mut world = World::new(&["1.flac", "2.flac"]);
        world.run();
        world.add(other);
        let plan = world.run();
        assert_eq!(plan.actions, [], "{other}");
        assert_eq!(plan.notes.len(), 2, "{other}");
        assert!(matches!(&plan.notes[0].1, Note::SameName(_)));
        // What was there before stays.
        assert_eq!(world.copied(), ["1.opus", "2.opus"]);
        world.remove(other);
        assert_eq!(world.plan().actions, []);
    }

    // Even if we didn't make it.
    let mut world = World::new(&["1.flac", "1.wav"]);
    world.copy.insert("1.opus".into(), Stamp::UNKNOWN);
    assert_eq!(world.plan().actions, []);
}

#[test]
fn encodes_again_if_anything_in_the_song_changes() {
    let mut world = World::new(&["1.flac"]);
    world.run();
    world.song("1.flac").tags.push("ARTIST", "a");
    assert_eq!(makes(&world.run()).len(), 1);
    world.song("1.flac").audio.md5 = Some([1; 16]);
    assert_eq!(makes(&world.run()).len(), 1);
    world.settings.bitrate = 128;
    assert_eq!(makes(&world.run()).len(), 1);
    // Something like `chmod -R` shouldn't cost hours.
    world.files.get_mut(Path::new("1.flac")).unwrap().changed += 1;
    world.copy.get_mut(Path::new("1.opus")).unwrap().changed += 1;
    assert_eq!(world.plan().actions, []);
}

#[test]
fn chooses_the_picture_for_songs() {
    let mut world = World::new(&["a/1.flac"]);
    assert_eq!(picture(&world.plan()), &Picture::None);
    world.song("a/1.flac").audio.has_picture = true;
    assert_eq!(picture(&world.run()), &Picture::Full);

    // With a cover in the folder, the song's picture can be small.
    world.add("a/cover.jpg");
    assert_eq!(picture(&world.run()), &Picture::Small);
    world.song("a/1.flac").audio.has_picture = false;
    let small = Picture::SmallOf("a/cover.jpg".into());
    assert_eq!(picture(&world.run()), &small);

    // A new cover also belongs into the songs.
    world.files.get_mut(Path::new("a/cover.jpg")).unwrap().size += 1;
    assert_eq!(makes(&world.run()).len(), 2);
}

#[test]
fn moves_what_it_made_when_the_source_moves() {
    let mut world = World::new(&["a/1.flac", "a/2.mp3", "a/1.lrc", "a/cover.jpg", "b/3.flac"]);
    world.run();
    let before = world.copy.clone();
    for (from, to) in [
        ("a/1.flac", "c/01.flac"),
        ("a/2.mp3", "c/02.mp3"),
        ("a/1.lrc", "c/01.lrc"),
        ("a/cover.jpg", "c/cover.jpg"),
    ] {
        world.rename(from, to);
    }
    let plan = world.run();
    assert_eq!(makes(&plan), []);
    assert_eq!(plan.removals(), 0);
    assert_eq!(
        world.copied(),
        [
            "b/3.opus",
            "c/01.lrc",
            "c/01.opus",
            "c/02.mp3",
            "c/cover.avif"
        ]
    );
    assert_eq!(
        world.copy[Path::new("c/01.opus")],
        before[Path::new("a/1.opus")]
    );
    assert_eq!(world.plan().actions, []);
}

#[test]
fn moves_only_one_file_for_each_source() {
    let mut world = World::new(&["1.flac"]);
    world.run();
    world.rename("1.flac", "2.flac");
    world.duplicate("2.flac", "3.flac");
    let plan = world.run();
    assert_eq!(makes(&plan).len(), 1);
    assert_eq!(world.copied(), ["2.opus", "3.opus"]);
}

#[test]
fn deletes_only_what_it_encoded() {
    let files = ["1.flac", "2.mp3", "3.flac", "cover.jpg", "keep.flac"];
    let mut world = World::new(&files);
    world.run();
    for file in &files[..4] {
        world.remove(file);
    }
    world.copy.insert("strange.opus".into(), Stamp::UNKNOWN);
    // Someone has changed this one.
    world.copy.get_mut(Path::new("3.opus")).unwrap().size += 1;
    let plan = world.run();
    // The picture in `keep.opus` came from the cover.
    assert_eq!(makes(&plan), [("keep.flac", "keep.opus", Method::Opus)]);
    assert_eq!(
        plan.actions[1..],
        [
            Action::Delete("1.opus".into()),
            Action::Trash("2.mp3".into(), Leftover::Copied),
            Action::Trash("3.opus".into(), Leftover::Unknown),
            Action::Delete("cover.avif".into()),
            Action::Trash("strange.opus".into(), Leftover::Unknown),
        ]
    );
    assert!(plan.removes_a_lot());
}

#[test]
fn trashes_unknown_files_in_the_way() {
    let mut world = World::new(&["1.flac"]);
    world.copy.insert("1.opus".into(), Stamp::UNKNOWN);
    let plan = world.run();
    assert_eq!(world.trash, [Path::new("1.opus")]);
    assert_eq!(plan.removals(), 1);
    assert!(plan.removes_a_lot());
}

#[test]
fn trashes_a_copy_whose_original_is_gone() {
    let mut world = World::new(&["1.opus"]);
    world.run();
    world.remove("1.opus");
    world.add("1.flac");
    world.run();
    assert_eq!(world.trash, [Path::new("1.opus")]);
}

#[test]
fn keeps_everything_from_folders_it_cannot_read() {
    let mut world = World::new(&["a/1.flac", "a/2.mp3", "b/3.flac"]);
    world.run();
    world.copy.insert("a/strange".into(), Stamp::UNKNOWN);
    world.remove("a/1.flac");
    world.remove("a/2.mp3");
    world.unreadable_folders.push("a".into());
    assert_eq!(world.plan().actions, []);

    // The same song elsewhere may be a copy, so this can't be a move.
    let mut world = World::new(&["a/1.flac"]);
    world.run();
    world.rename("a/1.flac", "b/1.flac");
    world.unreadable_folders.push("a".into());
    assert_eq!(makes(&world.run()).len(), 1);
    assert_eq!(world.copied(), ["a/1.opus", "b/1.opus"]);
}

#[test]
fn moves_nothing_that_is_still_needed() {
    // The source is there, but skipped.
    let mut world = World::new(&["1.flac"]);
    world.run();
    world.add("1.wav");
    world.duplicate("1.flac", "2.flac");
    assert_eq!(makes(&world.run()).len(), 1);
    assert_eq!(world.copied(), ["1.opus", "2.opus"]);

    // Something else takes the old name.
    let mut world = World::new(&["1.flac"]);
    world.run();
    world.rename("1.flac", "2.flac");
    world.add("1.wav");
    assert_eq!(makes(&world.run()).len(), 2);
    assert_eq!(world.copied(), ["1.opus", "2.opus"]);
}

#[test]
fn keeps_the_copy_of_a_damaged_song() {
    let mut world = World::new(&["1.flac", "2.flac"]);
    world.run();
    world.damage("1.flac");
    let plan = world.plan();
    assert_eq!(plan.actions, []);
    assert_eq!(note(&plan), &Note::Unreadable("broken".into()));

    // An `.m4a` file can be lossy or lossless. This one was lossy.
    let mut world = World::new(&["1.m4a"]);
    world.song("1.m4a").audio.codec = Codec::Aac;
    world.run();
    world.damage("1.m4a");
    assert_eq!(world.plan().actions, []);
}

#[test]
fn mentions_what_it_cannot_encode() {
    let mut world = World::new(&["1.wv"]);
    let plan = world.plan();
    assert_eq!(makes(&plan), [("1.wv", "1.wv", Method::Copy)]);
    assert_eq!(note(&plan), &Note::NotEncoded);

    world = World::new(&["1.flac"]);
    world.song("1.flac").audio.sample_rate = 32_000;
    let plan = world.plan();
    assert_eq!(plan.actions, []);
    assert_eq!(note(&plan), &Note::SampleRate(32_000));

    world.song("1.flac").audio.sample_rate = 96_000;
    world.song("1.flac").audio.channels = 9;
    assert_eq!(note(&world.plan()), &Note::Channels(9));
}

#[test]
fn asks_again_above_a_tenth() {
    let files: Vec<_> = (0..20).map(|i| format!("{i}.flac")).collect();
    let mut world = World::new(&files.iter().map(String::as_str).collect::<Vec<_>>());
    assert!(!world.run().removes_a_lot());
    world.remove("0.flac");
    world.remove("1.flac");
    assert!(!world.plan().removes_a_lot());
    world.remove("2.flac");
    assert!(world.plan().removes_a_lot());
}

#[test]
fn forgets_what_is_gone_everywhere() {
    let mut world = World::new(&["1.flac", "2.flac"]);
    world.run();
    world.remove("1.flac");
    world.copy.remove(Path::new("1.opus"));
    let plan = world.run();
    assert_eq!(plan.actions, []);
    assert_eq!(plan.forget, [Path::new("1.opus")]);
    assert_eq!(world.made.len(), 1);
}

/// Something that happens between two runs.
#[derive(Clone, Debug)]
enum Event {
    Add(usize),
    Remove(usize),
    Rename(usize, usize),
    Tag(usize),
    TouchCopy(usize),
    Stranger(usize),
    HideFolder(bool),
    Run,
}

/// Names that get in each other's way.
const NAMES: [&str; 10] = [
    "a/1.flac",
    "a/1.wav",
    "a/1.opus",
    "a/1.lrc",
    "a/A.flac",
    "a/a.flac",
    "b/1.flac",
    "b/1.mp3",
    "b/cover.jpg",
    "b/cover.png",
];

fn event() -> impl Strategy<Value = Event> {
    let name = 0..NAMES.len();
    prop_oneof![
        4 => name.clone().prop_map(Event::Add),
        2 => name.clone().prop_map(Event::Remove),
        3 => (name.clone(), name.clone()).prop_map(|(from, to)| Event::Rename(from, to)),
        1 => name.clone().prop_map(Event::Tag),
        1 => name.clone().prop_map(Event::TouchCopy),
        1 => name.prop_map(Event::Stranger),
        1 => any::<bool>().prop_map(Event::HideFolder),
        4 => Just(Event::Run),
    ]
}

proptest! {
    /// `run` checks that nothing gets lost. This adds that a second run has
    /// nothing left to do, and that nobody else's file is ever deleted.
    #[test]
    fn survives_any_history(events in prop::collection::vec(event(), 1..40)) {
        // So that the library is never empty.
        let mut world = World::new(&["z.flac"]);
        let mut strangers = HashSet::new();
        for event in events.into_iter().chain([Event::Run]) {
            let exists = |world: &World, name| world.files.contains_key(Path::new(name));
            match event {
                Event::Add(i) => world.add(NAMES[i]),
                Event::Remove(i) if exists(&world, NAMES[i]) => world.remove(NAMES[i]),
                Event::Rename(from, to)
                    if exists(&world, NAMES[from])
                        && !exists(&world, NAMES[to])
                        // Otherwise it would be a different format.
                        && Path::new(NAMES[from]).extension() == Path::new(NAMES[to]).extension() =>
                {
                    world.rename(NAMES[from], NAMES[to]);
                }
                Event::Tag(i) => if let Some(song) = world.songs.get_mut(Path::new(NAMES[i])) {
                    song.tags.push("X", "x");
                },
                Event::TouchCopy(i) => {
                    let time = world.now();
                    if let Some(stamp) = world.copy.get_mut(Path::new(NAMES[i])) {
                        stamp.modified = time;
                    }
                }
                Event::Stranger(i) => {
                    let time = world.now();
                    let stamp = Stamp { size: 7, modified: time, changed: time };
                    if !world.copy.contains_key(Path::new(NAMES[i])) {
                        world.copy.insert(NAMES[i].into(), stamp);
                        strangers.insert(PathBuf::from(NAMES[i]));
                    }
                }
                Event::HideFolder(hidden) => {
                    world.unreadable_folders = if hidden { vec!["a".into()] } else { vec![] };
                }
                Event::Run => {
                    let kept: Vec<_> = strangers.iter().cloned().collect();
                    world.run();
                    prop_assert_eq!(world.plan().actions, vec![]);
                    for file in kept {
                        let is_there = world.copy.get(&file).is_some_and(|stamp| stamp.size == 7);
                        prop_assert!(is_there || world.trash.contains(&file), "lost {file:?}");
                    }
                }
                Event::Remove(_) | Event::Rename(..) => {}
            }
        }
    }
}
