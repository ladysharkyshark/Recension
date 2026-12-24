//! Sample rate conversion for fixed ratios, with filters built at compile time.
//!
//! The crate is being built in layers. Each one only uses the layers above it:
//!
//! | Layer | Question it answers | State |
//! |---|---|---|
//! | `math` | How do we compute sines and Bessel functions at compile time? | done |
//! | [`window`] | How does the filter fade out? | done |
//! | [`filter`] | Which frequencies stay, and which go? | done |
//! | [`table`] | What are the actual numbers to multiply with? | done |
//! | `kernel` | How do we multiply and add as fast as possible? | done |
//! | [`stage`] | How do samples flow through one filter? | done |
//! | `converter` | How do I get from 44.1 kHz to 48 kHz? | later |
//!
//! Filters and tables are designed by `const fn`s, so it can all happen while
//! your program compiles and cost nothing when it starts:
//!
//! ```
//! use sincope::{
//!     filter::{Response, WindowedSinc},
//!     stage::{Polyphase, Stage},
//!     table::Table,
//! };
//!
//! const FILTER: WindowedSinc = Response {
//!     passband: 20_000.0,
//!     stopband: 24_100.0,
//!     attenuation: 125.0,
//! }
//! .design(44_100.0);
//! const TAPS: usize = FILTER.taps();
//! static TABLE: Table<160, TAPS> = Table::new(&FILTER);
//!
//! // 44.1 to 48 kHz: 147 samples become 160.
//! let mut stage = Polyphase::<160, 147, TAPS>::new(&TABLE);
//!
//! let input = [0.0; 44_100];
//! let mut output = [0.0; 48_000];
//! let progress = stage.process(&input, &mut output);
//! let finished = stage.finish(&mut output[progress.written..]);
//! assert_eq!(progress.written + finished, 48_000);
//! ```
//!
//! For the ideas behind it, start with the
//! [maths guide](https://github.com/ladysharkyshark/Recension/blob/master/crates/sincope/docs/maths.md).
#![no_std]
#![deny(unsafe_code)] // Only `kernel` may, to call functions built for newer CPUs.

#[cfg(any(test, feature = "std"))]
extern crate std;

pub mod filter;
mod kernel;
mod math;
pub mod stage;
pub mod table;
pub mod window;
