//! Sample rate conversion for fixed ratios, with filters built at compile time.
//!
//! ```
//! use sincope::Resampler;
//!
//! let input = [0.0; 44_100];
//! let mut resampler = Resampler::<44_100, 48_000>::new();
//!
//! let mut output = vec![0.0; resampler.output_len(input.len())];
//! let progress = resampler.process(&input, &mut output);
//! resampler.finish(&mut output[progress.written..]);
//! assert_eq!(output.len(), 48_000);
//! ```
//!
//! Everything is chosen by types, so it is settled when your program compiles:
//!
//! - [`Resampler`] has the sample rates and the quality. [`Full`] is the default,
//!   and [`LowLatency`] is for live audio.
//! - [`Channels`] converts stereo and more.
//! - [`convert!`] adds other rates, or your own [quality](quality::Quality).
//!
//! # Layers
//!
//! Each layer only uses the ones below it. You can use any of them directly.
//!
//! | Layer | Question it answers |
//! |---|---|
//! | [`Channels`] | What about stereo? |
//! | [`mod@convert`] | How do I get from 44.1 kHz to 48 kHz? |
//! | [`quality`] | How clean should it be? |
//! | [`stage`] | How do samples flow through one filter? |
//! | `kernel` | How do we multiply and add as fast as possible? |
//! | [`table`] | What are the actual numbers to multiply with? |
//! | `fft` | What if the filter is very long? |
//! | [`filter`] | Which frequencies stay, and which go? |
//! | [`window`] | How does the filter fade out? |
//! | `math` | How do we compute sines and Bessel functions at compile time? |
//!
//! For the ideas behind it, start with the
//! [maths guide](https://github.com/ladysharkyshark/Recension/blob/master/crates/sincope/docs/maths.md).
//!
//! # Features
//!
//! - `std` (on by default) checks for AVX2 at run time, and uses it. Without it,
//!   the crate needs no standard library.
#![no_std]
#![deny(unsafe_code)] // Only `kernel` may, to call functions built for newer CPUs.

#[cfg(any(test, feature = "std"))]
extern crate std;

// Runs the examples in the readme as tests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;

mod channels;
pub mod convert;
mod fft;
pub mod filter;
mod kernel;
mod math;
pub mod quality;
pub mod stage;
pub mod table;
pub mod window;

pub use channels::Channels;
pub use convert::Resampler;
pub use quality::{Full, LowLatency};
pub use stage::{Progress, Stage};
