//! Makes small covers from generated ones.

use std::collections::BTreeMap;
use std::fs;
use std::io::Cursor;
use std::path::Path;

use image::codecs::jpeg::JpegEncoder;
use image::{ImageEncoder, ImageFormat, Rgb, RgbImage};
use recension_engine::Engine;
use recension_engine::config::{Config, FirstPage, Theme};
use recension_engine::core::names::DEFAULT_TEMPLATE;
use recension_engine::covers::Error;
use recension_engine::scan::Options;
use recension_testkit::flac::Flac;
use tempfile::TempDir;

const RED: Rgb<u8> = Rgb([200, 0, 0]);
const BLUE: Rgb<u8> = Rgb([0, 0, 200]);

/// A library with one album.
struct Setup {
    folder: TempDir,
    engine: Engine,
}

impl Setup {
    fn new(files: &[(&str, &[u8])]) -> Self {
        let folder = TempDir::new().unwrap();
        let config = Config {
            library: folder.path().join("music"),
            index: folder.path().join("index.db"),
            covers: folder.path().join("covers"),
            musicbrainz: folder.path().join("musicbrainz"),
            last_page: folder.path().join("last-page"),
            name_template: DEFAULT_TEMPLATE.to_owned(),
            name_replacements: BTreeMap::new(),
            trash_originals: false,
            import: folder.path().join("import"),
            data: folder.path().join("data"),
            first_page: FirstPage::default(),
            theme: Theme::default(),
            lossy_copy: None,
            lossy_bitrate: 96,
            countries: Vec::new(),
        };
        let setup = Self {
            folder,
            engine: Engine::new(config).unwrap(),
        };
        for (name, content) in files {
            setup.write(name, content);
        }
        setup
    }

    /// Changes a file and scans.
    fn write(&self, name: &str, content: &[u8]) {
        let music = self.folder.path().join("music");
        fs::create_dir_all(&music).unwrap();
        fs::write(music.join(name), content).unwrap();
        self.engine.scan(Options::default()).finish().unwrap();
    }

    fn get(&self, size: u32) -> Result<Option<RgbImage>, Error> {
        let library = self.engine.library().unwrap();
        let sources = library.cover_sources(&library.albums()[0]);
        self.engine.covers(&library).unwrap().get(&sources, size)
    }

    /// The colour in the middle, and the size.
    fn look(&self) -> (Rgb<u8>, (u32, u32)) {
        let picture = self.get(100).unwrap().expect("a picture");
        let (width, height) = picture.dimensions();
        (*picture.get_pixel(width / 2, height / 2), (width, height))
    }

    fn cached(&self) -> usize {
        fs::read_dir(self.folder.path().join("covers")).map_or(0, Iterator::count)
    }
}

fn png(width: u32, height: u32, color: Rgb<u8>) -> Vec<u8> {
    let mut content = Cursor::new(Vec::new());
    RgbImage::from_pixel(width, height, color)
        .write_to(&mut content, ImageFormat::Png)
        .unwrap();
    content.into_inner()
}

/// JPEG changes colours a little.
fn assert_looks(setup: &Setup, color: Rgb<u8>, size: (u32, u32)) {
    let (found, found_size) = setup.look();
    let is_close = found.0.iter().zip(color.0).all(|(&a, b)| a.abs_diff(b) < 5);
    assert!(is_close, "expected {color:?}, but got {found:?}");
    assert_eq!(found_size, size);
}

#[test]
fn makes_covers_smaller_but_never_larger() {
    let song = Flac::default().build();
    let cover = png(400, 200, RED);
    let setup = Setup::new(&[("1.flac", &song), ("cover.png", &cover)]);
    assert_looks(&setup, RED, (100, 50));
    assert_eq!(setup.get(1000).unwrap().unwrap().dimensions(), (400, 200));
    // Something this thin would otherwise disappear.
    setup.write("cover.png", &png(1, 3000, BLUE));
    assert_looks(&setup, BLUE, (1, 100));
}

#[test]
fn works_while_the_library_is_away() {
    let setup = Setup::new(&[
        ("1.flac", &Flac::default().build()),
        ("cover.png", &png(400, 400, RED)),
    ]);
    setup.look();
    let music = setup.folder.path().join("music");
    fs::rename(&music, setup.folder.path().join("away")).unwrap();
    assert_looks(&setup, RED, (100, 100));
    // It can still make smaller ones, but not larger ones.
    assert_eq!(setup.get(50).unwrap().unwrap().dimensions(), (50, 50));
    assert!(matches!(setup.get(1000), Err(Error::Io(_))));
}

#[test]
fn prepares_covers() {
    let setup = Setup::new(&[
        ("1.flac", &Flac::default().build()),
        ("cover.png", &png(400, 400, RED)),
    ]);
    let library = setup.engine.library().unwrap();
    let sources = library.cover_sources(&library.albums()[0]);
    setup
        .engine
        .covers(&library)
        .unwrap()
        .prepare(&sources, 100)
        .unwrap();
    assert_eq!(setup.cached(), 2);
    fs::remove_file(setup.folder.path().join("music/cover.png")).unwrap();
    setup
        .engine
        .covers(&library)
        .unwrap()
        .prepare(&sources, 100)
        .unwrap();
    assert_looks(&setup, RED, (100, 100));
}

#[test]
fn notices_a_new_cover_and_forgets_the_old_one() {
    let setup = Setup::new(&[
        ("1.flac", &Flac::default().build()),
        ("cover.png", &png(400, 400, RED)),
    ]);
    setup.look();
    setup.write("cover.png", &png(300, 300, BLUE));
    assert_looks(&setup, BLUE, (100, 100));
    assert_eq!(setup.cached(), 4);

    let other = setup.folder.path().join("covers/notes.txt");
    fs::write(&other, "not ours").unwrap();
    let library = setup.engine.library().unwrap();
    setup.engine.covers(&library).unwrap().clean().unwrap();
    assert_eq!(setup.cached(), 3);
    assert!(other.exists());
    assert_looks(&setup, BLUE, (100, 100));
}

#[test]
fn repairs_its_own_files() {
    let setup = Setup::new(&[
        ("1.flac", &Flac::default().build()),
        ("cover.png", &png(400, 400, RED)),
    ]);
    setup.look();
    for file in fs::read_dir(setup.folder.path().join("covers")).unwrap() {
        fs::write(file.unwrap().path(), "damaged").unwrap();
    }
    assert_looks(&setup, RED, (100, 100));
}

#[test]
fn falls_back_to_the_picture_in_a_track() {
    let song = Flac::default().image(3, &png(200, 200, BLUE)).build();
    let setup = Setup::new(&[("1.flac", &song)]);
    assert_looks(&setup, BLUE, (100, 100));
    setup.write("cover.jpg", b"damaged");
    assert_looks(&setup, BLUE, (100, 100));
    setup.write("cover.jpg", &png(200, 200, RED));
    assert_looks(&setup, RED, (100, 100));
}

#[test]
fn reports_damage_and_absence() {
    let setup = Setup::new(&[("1.flac", &Flac::default().build())]);
    assert!(setup.get(100).unwrap().is_none());
    setup.write("cover.jpg", b"");
    assert!(matches!(setup.get(100), Err(Error::Image(_))));
    assert_eq!(setup.cached(), 0);
}

/// A small file can claim to be a picture that doesn't fit into memory.
#[test]
fn refuses_enormous_covers() {
    let mut cover = png(1, 1, RED);
    // The width and height come after the signature and the start of the chunk.
    cover[16..24].copy_from_slice(&[0, 0, 0xea, 0x60, 0, 0, 0xea, 0x60]);
    let checksum = crc32(&cover[12..29]);
    cover[29..33].copy_from_slice(&checksum.to_be_bytes());
    let setup = Setup::new(&[("1.flac", &Flac::default().build()), ("cover.png", &cover)]);
    let error = setup.get(100).unwrap_err();
    assert!(
        matches!(&error, Error::Image(image::ImageError::Limits(_))),
        "{error}"
    );
}

fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg())
        })
    })
}

/// Photos of covers are often stored sideways, with a note to turn them.
#[test]
fn turns_covers_the_right_way_up() {
    let mut cover = Vec::new();
    let mut encoder = JpegEncoder::new(&mut cover);
    let turn = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
    encoder.set_exif_metadata(turn.to_vec()).unwrap();
    encoder
        .encode_image(&RgbImage::from_pixel(80, 40, RED))
        .unwrap();
    let setup = Setup::new(&[("1.flac", &Flac::default().build()), ("cover.jpg", &cover)]);
    assert_looks(&setup, RED, (40, 80));
}

#[test]
fn leaves_the_library_alone() {
    let setup = Setup::new(&[
        ("1.flac", &Flac::default().build()),
        ("cover.png", &png(400, 400, RED)),
    ]);
    let names = |folder: &Path| {
        let files = fs::read_dir(folder).unwrap();
        let mut names: Vec<_> = files.map(|file| file.unwrap().file_name()).collect();
        names.sort();
        names
    };
    let music = setup.folder.path().join("music");
    let before = names(&music);
    setup.look();
    let library = setup.engine.library().unwrap();
    setup.engine.covers(&library).unwrap().clean().unwrap();
    assert_eq!(names(&music), before);
}
