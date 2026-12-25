//! Recension's rules, without any I/O.
//!
//! Something else finds and reads the files. This crate takes the results and
//! works out what they mean:
//!
//! | Module | Question it answers |
//! |---|---|
//! | [`convert`] | Which songs in the library should have another format? |
//! | [`file`](mod@file) | What kind of file is this, judging by its name? |
//! | [`tags`] | What do a file's tags say? |
//! | [`track`] | What do we know about one audio file? |
//! | [`problem`] | What is missing or wrong? |
//! | [`import`] | Where do the files of a new album go? |
//! | [`library`] | Which tracks form an album, and which ones match a search? |
//! | [`lossy`] | What has to change in the lossy copy? |
//! | [`lyrics`] | Which lyrics does a song get? |
//! | [`names`] | What is a song's file called? |
//! | [`text`] | When do two pieces of text count as the same? |
//!
//! [`Library::new`](library::Library::new) is the way in.
#![forbid(unsafe_code)]

pub mod convert;
pub mod file;
pub mod import;
pub mod library;
pub mod lossy;
pub mod lyrics;
pub mod names;
pub mod problem;
pub mod tags;
pub mod text;
pub mod track;
