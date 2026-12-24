//! Sample rate conversion for fixed ratios, with filters built at compile time.
//!
//! The crate is being built in layers. Each one only uses the layers above it:
//!
//! | Layer | Question it answers | State |
//! |---|---|---|
//! | `math` | How do we compute sines and Bessel functions at compile time? | done |
//! | [`window`] | How does the filter fade out? | done |
//! | [`filter`] | Which frequencies stay, and which go? | done |
//! | `table` | What are the actual numbers to multiply with? | next |
//! | `stage` | How do samples flow through one filter? | later |
//! | `converter` | How do I get from 44.1 kHz to 48 kHz? | later |
//!
//! Everything so far is a `const fn`, so a filter can be designed while your
//! program compiles and costs nothing when it starts:
//!
//! ```
//! use sincope::filter::{Response, WindowedSinc};
//!
//! const FILTER: WindowedSinc = Response {
//!     passband: 20_000.0,
//!     stopband: 24_100.0,
//!     attenuation: 125.0,
//! }
//! .design(44_100.0);
//!
//! // The filter reaches 46 samples to each side of the one being computed.
//! const REACH: usize = FILTER.reach();
//! assert_eq!(REACH, 46);
//! ```
//!
//! For the ideas behind it, start with the
//! [maths guide](https://github.com/ladysharkyshark/Recension/blob/master/crates/sincope/docs/maths.md).
#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

pub mod filter;
mod math;
pub mod window;
