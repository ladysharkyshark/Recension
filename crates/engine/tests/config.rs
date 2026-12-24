//! Changes real settings files.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use recension_engine::config::{self, Change, Config, FirstPage, Folders, Theme};
use recension_engine::{Engine, Error};
use tempfile::TempDir;

/// A home with a folder for music.
struct Home(TempDir);

impl Home {
    fn new() -> Self {
        let home = Self(TempDir::new().unwrap());
        fs::create_dir(home.path("music")).unwrap();
        home
    }

    /// The same, with settings.
    fn with(text: &str) -> Self {
        let home = Self::new();
        fs::create_dir_all(home.file().parent().unwrap()).unwrap();
        fs::write(home.file(), text).unwrap();
        home
    }

    fn path(&self, path: &str) -> PathBuf {
        self.0.path().join(path)
    }

    fn file(&self) -> PathBuf {
        self.path(".config/recension/config.toml")
    }

    fn text(&self) -> String {
        fs::read_to_string(self.file()).unwrap()
    }

    fn change(&self, change: &Change) -> Result<Config, Error> {
        let home = |name: &str| (name == "HOME").then(|| self.0.path().into());
        let folders = Folders::from_vars(home).unwrap();
        Config::change(&self.file(), &folders, change)
    }

    /// Checks that a change fails and does nothing.
    fn refuses(&self, change: &Change) -> Error {
        let before = fs::read(self.file()).ok();
        let error = self.change(change).unwrap_err();
        assert_eq!(fs::read(self.file()).ok(), before);
        error
    }
}

const DARK: Change = Change::Theme(Theme::Dark);

#[test]
fn starts_a_new_file() {
    let home = Home::new();
    let config = home.change(&Change::Library("~/music".into())).unwrap();
    assert_eq!(config.library, home.path("music"));
    assert_eq!(config.first_page, FirstPage::Albums);
    assert_eq!(config.theme, Theme::System);
    assert_eq!(home.text(), "library = \"~/music\"\n");
}

#[test]
fn keeps_everything_else_in_the_file() {
    let home = Home::with(
        "# My settings\n\n\
         theme   =  'light' # too bright?\n\
         library = '~/music'\n\
         # The end\n",
    );
    assert_eq!(home.change(&DARK).unwrap().theme, Theme::Dark);
    let page = Change::FirstPage(FirstPage::ToFix);
    assert_eq!(home.change(&page).unwrap().first_page, FirstPage::ToFix);
    assert_eq!(
        home.text(),
        "# My settings\n\n\
         theme   =  \"dark\" # too bright?\n\
         library = '~/music'\n\
         first-page = \"to-fix\"\n\
         # The end\n",
    );
}

#[test]
fn keeps_links_and_permissions() {
    let home = Home::new();
    let real = home.path("dotfiles/recension.toml");
    fs::create_dir(home.path("dotfiles")).unwrap();
    fs::write(&real, "library = '~/music'\n").unwrap();
    fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
    fs::create_dir_all(home.file().parent().unwrap()).unwrap();
    symlink("../../dotfiles/recension.toml", home.file()).unwrap();

    home.change(&DARK).unwrap();
    assert!(home.file().is_symlink());
    assert!(fs::read_to_string(&real).unwrap().contains("dark"));
    assert_eq!(real.metadata().unwrap().permissions().mode() & 0o777, 0o600);
}

#[test]
fn leaves_files_with_mistakes_alone() {
    for text in [
        "library = '~/music",
        "library = '~/music'\nlibary = 1",
        "library = 'music'",
    ] {
        let error = Home::with(text).refuses(&DARK);
        assert!(matches!(error, Error::Config(_)), "{error}");
    }
}

#[test]
fn can_correct_the_mistake() {
    let home = Home::with("library = '~/music'\ntheme = 'drak'\n");
    assert_eq!(home.change(&DARK).unwrap().theme, Theme::Dark);
}

#[test]
fn needs_a_library_first() {
    let error = Home::new().refuses(&DARK);
    let expected = |error: &Error| matches!(error, Error::Config(config::Error::NoLibrary(_)));
    assert!(expected(&error), "{error}");
}

#[test]
fn refuses_unusable_libraries() {
    let home = Home::with("library = '~/music'\n");
    let refuses = |library: &Path| home.refuses(&Change::Library(library.to_owned()));
    let error = refuses(Path::new("~/musci"));
    assert!(matches!(error, Error::Config(config::Error::NotAFolder(_))));
    // The index would be inside it.
    assert!(matches!(refuses(Path::new("~")), Error::InsideLibrary(_)));
}

#[test]
fn sets_up_the_lossy_copy() {
    let home = Home::with("library = '~/music'\n");
    fs::create_dir(home.path("phone")).unwrap();
    assert_eq!(home.change(&DARK).unwrap().lossy_bitrate, 96);
    let config = home.change(&Change::LossyCopy("~/phone".into())).unwrap();
    assert_eq!(config.lossy_copy, Some(home.path("phone")));
    let config = home.change(&Change::LossyBitrate(128)).unwrap();
    assert_eq!(config.lossy_bitrate, 128);
    assert!(
        home.text()
            .ends_with("lossy-copy = \"~/phone\"\nlossy-bitrate = 128\n")
    );

    let error = home.refuses(&Change::LossyBitrate(9));
    assert!(matches!(error, Error::Config(config::Error::Bitrate(9))));
    let error = home.refuses(&Change::LossyCopy("~/fone".into()));
    assert!(matches!(error, Error::Config(config::Error::NotAFolder(_))));
    let error = home.refuses(&Change::LossyCopy("~/music/phone".into()));
    assert!(matches!(error, Error::Lossy(_)), "{error}");
}

#[test]
fn starts_with_the_last_page_if_asked_to() {
    let home = Home::with("library = '~/music'");
    let engine = |page| {
        let config = home.change(&Change::FirstPage(page)).unwrap();
        Engine::new(config).unwrap()
    };
    let tracks = engine(FirstPage::Tracks);
    tracks.remember_page(FirstPage::Artists).unwrap();
    assert_eq!(tracks.first_page(), FirstPage::Tracks);
    // Nothing is written unless it's needed.
    assert!(!home.path(".local/state").exists());

    let last = engine(FirstPage::Last);
    assert_eq!(last.first_page(), FirstPage::Albums);
    last.remember_page(FirstPage::Artists).unwrap();
    assert_eq!(last.first_page(), FirstPage::Artists);
    fs::write(&last.config().last_page, "nonsense").unwrap();
    assert_eq!(last.first_page(), FirstPage::Albums);
}
