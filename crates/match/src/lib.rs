//! Which release on MusicBrainz is this album?
//!
//! MusicBrainz calls every edition of an album a *release*, and all editions of
//! it together a *release group*. Finding the album is easy. Finding the edition
//! is not, because many editions have the same songs.
//!
//! | Module | What it does |
//! |---|---|
//! | [`files`] | Collects what an album's files say about it |
//! | [`release`] | Describes a release |
//! | [`compare`] | Compares the files with one release |
//! | [`pick`](mod@pick) | Compares them with many, and picks one |
//! | [`credits`] | Knows who made the songs, and their genres |
//! | [`preview`] | Shows what a release would change |
//! | [`tags`] | Knows the tags for each song on a release |
//!
//! Nothing here reads files or uses the network.
#![forbid(unsafe_code)]

pub mod compare;
pub mod credits;
pub mod files;
pub mod pick;
pub mod preview;
pub mod release;
pub mod tags;
mod title;

pub use compare::Comparison;
pub use credits::Credits;
pub use files::Files;
pub use pick::{Matches, Preferences, pick};
pub use release::Release;
pub use title::plain as plain_title;
