//! From one sample rate to another. This is the part to use.
//!
//! [`Resampler`] picks the stages and filters for you, when your program
//! compiles. Asking for a conversion that doesn't exist is a compile error.
//!
//! | From | To | |
//! |---|---|---|
//! | 44.1 kHz | 48 kHz | |
//! | 48 kHz | 44.1 kHz | |
//! | 88.2 or 176.4 kHz | 44.1 kHz | much faster |
//! | 96 or 192 kHz | 48 kHz | much faster |
//! | 48 kHz | 16 kHz | for speech, [`Full`] only |
//!
//! For others, see [`convert!`](crate::convert!).

use crate::{
    quality::{Fast, Full, Quality},
    stage::{Progress, Stage},
};
use core::fmt;

/// Converts one channel from `FROM` to `TO` Hz.
///
/// ```
/// use sincope::Resampler;
///
/// let input = [0.0; 44_100];
/// let mut resampler = Resampler::<44_100, 48_000>::new();
///
/// let mut output = vec![0.0; resampler.output_len(input.len())];
/// let progress = resampler.process(&input, &mut output);
/// resampler.finish(&mut output[progress.written..]);
/// assert_eq!(output.len(), 48_000);
/// ```
///
/// The third parameter is the [`Quality`]. The default is [`Fast`], and
/// [`Full`] is a drop-in replacement:
///
/// ```
/// use sincope::{Full, Resampler};
///
/// let resampler = Resampler::<96_000, 48_000, Full>::new();
/// ```
///
/// For stereo and more, see [`Channels`](crate::Channels).
pub struct Resampler<const FROM: u32, const TO: u32, Q: Convert<FROM, TO> = Fast> {
    stage: Q::Stage,
}

/// A [`Quality`] that has filters for converting `FROM` one rate `TO` another.
///
/// Use [`convert!`](crate::convert!) to implement it, or do it by hand to use
/// your own [`Stage`].
#[diagnostic::on_unimplemented(
    message = "`{Self}` can't convert from {FROM} to {TO} Hz",
    label = "no filters for this conversion",
    note = "`Fast` keeps everything up to 20 kHz, so both rates must be above 40 kHz. `Full` has no such limit",
    note = "`sincope::convert!` adds other conversions"
)]
pub trait Convert<const FROM: u32, const TO: u32>: Quality {
    /// What does the work.
    type Stage: Stage;

    /// Start a new stream.
    fn stage() -> Self::Stage;
}

impl<const FROM: u32, const TO: u32, Q: Convert<FROM, TO>> Resampler<FROM, TO, Q> {
    /// Start a new stream.
    #[must_use]
    pub fn new() -> Self {
        Self { stage: Q::stage() }
    }

    /// The exact number of output samples for a whole stream of `input` samples.
    #[must_use]
    pub fn output_len(&self, input: usize) -> usize {
        self.stage.output_len(input)
    }

    /// Convert as much as possible.
    ///
    /// Stops when `input` runs out or `output` is full, whichever is first. Chunks
    /// can have any size, but from about 1300 samples it is fastest. [`Full`] always
    /// collects a few thousand samples before it writes any.
    pub fn process(&mut self, input: &[f32], output: &mut [f32]) -> Progress {
        self.stage.process(input, output)
    }

    /// Write what is left at the end of a stream, as if silence followed.
    ///
    /// Returns the number of samples written. Call it until it returns 0. After
    /// that, it is ready for the next stream.
    pub fn finish(&mut self, output: &mut [f32]) -> usize {
        self.stage.finish(output)
    }

    /// Forget everything, ready for a new stream.
    pub fn reset(&mut self) {
        self.stage.reset();
    }
}

impl<const FROM: u32, const TO: u32, Q: Convert<FROM, TO>> Stage for Resampler<FROM, TO, Q> {
    fn output_len(&self, input: usize) -> usize {
        self.stage.output_len(input)
    }

    fn process(&mut self, input: &[f32], output: &mut [f32]) -> Progress {
        self.stage.process(input, output)
    }

    fn finish(&mut self, output: &mut [f32]) -> usize {
        self.stage.finish(output)
    }

    fn reset(&mut self) {
        self.stage.reset();
    }
}

impl<const FROM: u32, const TO: u32, Q: Convert<FROM, TO>> Default for Resampler<FROM, TO, Q> {
    fn default() -> Self {
        Self::new()
    }
}

// Not derived, because that would require `Q` to be `Clone` and `Debug`.
impl<const FROM: u32, const TO: u32, Q> Clone for Resampler<FROM, TO, Q>
where
    Q: Convert<FROM, TO, Stage: Clone>,
{
    fn clone(&self) -> Self {
        Self {
            stage: self.stage.clone(),
        }
    }
}

impl<const FROM: u32, const TO: u32, Q: Convert<FROM, TO>> fmt::Debug for Resampler<FROM, TO, Q> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Resampler({FROM} to {TO} Hz)")
    }
}

/// Adds conversions that aren't built in.
///
/// Name a quality of your own, one to copy, and the conversions it needs:
///
/// ```
/// use sincope::{Full, Resampler, convert};
///
/// convert! {
///     /// For speech recognition.
///     pub struct Speech: Full;
///
///     48_000 => 8_000;
///     32_000 => 16_000;
/// }
///
/// let resampler = Resampler::<32_000, 16_000, Speech>::new();
/// ```
///
/// It has to be a new type, because Rust doesn't let other crates add conversions
/// to [`Fast`] and [`Full`].
///
/// # Faster steps
///
/// By default, a conversion uses one table that works for any ratio. Often there
/// is a faster way, which you can name at the end:
///
/// | Steps | For | |
/// |---|---|---|
/// | `halve` | half the rate | needs [`Folding::AbovePassband`], as in [`Fast`] |
/// | `sharp_halve` | half the rate | best for steep filters, as in [`Full`] |
/// | `halve, halve` | a quarter | both as `halve` |
/// | `halve, sharp_halve` | a quarter | best for steep filters |
/// | `sharp_double, ratio` | any ratio | best for steep filters |
///
/// With two steps, write the rate in between as well. For `sharp_double`, that is
/// twice the first one.
///
/// [`Folding::AbovePassband`]: crate::quality::Folding::AbovePassband
///
/// ```
/// # use sincope::{Fast, convert};
/// convert! {
///     struct Mine: Fast;
///
///     96_000 => 48_000, halve;
///     192_000 => 96_000 => 48_000, halve, halve;
/// }
///
/// # use sincope::Full;
/// convert! {
///     struct Steep: Full;
///
///     64_000 => 32_000, sharp_halve;
///     32_000 => 64_000 => 48_000, sharp_double, ratio;
/// }
/// ```
///
/// # Your own quality
///
/// If you implement [`Quality`] yourself, add conversions one by one:
///
/// ```
/// use sincope::{
///     convert,
///     quality::{Folding, Passband, Profile, Quality},
/// };
///
/// struct Mine;
///
/// impl Quality for Mine {
///     const PROFILE: Profile = Profile {
///         passband: Passband::OfNyquist(0.8),
///         folding: Folding::AbovePassband,
///         attenuation: 100.0,
///     };
/// }
///
/// convert!(Mine: 48_000 => 32_000);
/// convert!(Mine: 96_000 => 48_000, halve);
/// ```
///
/// # Compile time
///
/// The table has one row for each step until the rates line up again. From 44.1 to
/// 48 kHz that is 160 rows. From 44.1 to 47.999 kHz it would be 47,999, which
/// takes very long to compile.
#[macro_export]
macro_rules! convert {
    // Define a quality, then add each conversion with the rules below.
    (
        $(#[$meta:meta])*
        $visibility:vis struct $name:ident: $like:ty;
        $($from:literal $(=> $to:literal)+ $(, $step:ident)*;)+
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Default)]
        $visibility struct $name;

        impl $crate::quality::Quality for $name {
            const PROFILE: $crate::quality::Profile =
                <$like as $crate::quality::Quality>::PROFILE;
        }

        $($crate::convert!($name: $from $(=> $to)+ $(, $step)*);)+
    };

    ($quality:ty: $from:literal => $to:literal) => {
        const _: () = {
            $crate::convert!(@ratio TABLE, Ratio, $from, $to,
                <$quality as $crate::quality::Quality>::PROFILE.response($from, $to));

            impl $crate::convert::Convert<$from, $to> for $quality {
                type Stage = Ratio;

                fn stage() -> Self::Stage {
                    Ratio::new(&TABLE)
                }
            }
        };
    };

    ($quality:ty: $from:literal => $to:literal, halve) => {
        const _: () = {
            $crate::convert!(@halve FILTER, Half, $from, $to,
                <$quality as $crate::quality::Quality>::PROFILE.response($from, $to));

            impl $crate::convert::Convert<$from, $to> for $quality {
                type Stage = Half;

                fn stage() -> Self::Stage {
                    Half::new(&FILTER)
                }
            }
        };
    };

    ($quality:ty: $from:literal => $middle:literal => $to:literal, halve, halve) => {
        const _: () = {
            $crate::convert!(@halve FIRST, First, $from, $middle,
                <$quality as $crate::quality::Quality>::PROFILE.first_response($middle, $to));
            $crate::convert!(@halve SECOND, Second, $middle, $to,
                <$quality as $crate::quality::Quality>::PROFILE.response($middle, $to));
            $crate::convert!(@chain $quality, $from, $to);
        };
    };

    ($quality:ty: $from:literal => $middle:literal => $to:literal, halve, ratio) => {
        const _: () = {
            $crate::convert!(@halve FIRST, First, $from, $middle,
                <$quality as $crate::quality::Quality>::PROFILE.first_response($middle, $to));
            $crate::convert!(@ratio SECOND, Second, $middle, $to,
                <$quality as $crate::quality::Quality>::PROFILE.response($middle, $to));
            $crate::convert!(@chain $quality, $from, $to);
        };
    };

    ($quality:ty: $from:literal => $to:literal, sharp_halve) => {
        const _: () = {
            $crate::convert!(@sharp SPECTRUM, Sharp, $from, $to, 1, 2, $from,
                <$quality as $crate::quality::Quality>::PROFILE.response($from, $to));

            impl $crate::convert::Convert<$from, $to> for $quality {
                type Stage = Sharp;

                fn stage() -> Self::Stage {
                    Sharp::new(&SPECTRUM)
                }
            }
        };
    };

    ($quality:ty: $from:literal => $middle:literal => $to:literal, halve, sharp_halve) => {
        const _: () = {
            $crate::convert!(@halve FIRST, First, $from, $middle,
                <$quality as $crate::quality::Quality>::PROFILE.first_response($middle, $to));
            $crate::convert!(@sharp SECOND, Second, $middle, $to, 1, 2, $middle,
                <$quality as $crate::quality::Quality>::PROFILE.response($middle, $to));
            $crate::convert!(@chain $quality, $from, $to);
        };
    };

    ($quality:ty: $from:literal => $middle:literal => $to:literal, sharp_double, ratio) => {
        const _: () = {
            const PROFILE: $crate::quality::Profile =
                <$quality as $crate::quality::Quality>::PROFILE;
            $crate::convert!(@sharp FIRST, First, $from, $middle, 2, 1, $middle,
                PROFILE.response($from, $to));
            $crate::convert!(@ratio SECOND, Second, $middle, $to,
                PROFILE.last_response(PROFILE.response($from, $to), $middle));
            $crate::convert!(@chain $quality, $from, $to);
        };
    };

    // A table and the stage that uses it.
    (@ratio $table:ident, $stage:ident, $from:literal, $to:literal, $response:expr) => {
        #[allow(long_running_const_eval)]
        static $table: $crate::table::Table<
            { $crate::convert::ratio($from, $to).0 },
            { $response.design($from as f64).taps() },
        > = $crate::table::Table::new(&$response.design($from as f64));

        type $stage = $crate::stage::Polyphase<
            { $crate::convert::ratio($from, $to).0 },
            { $crate::convert::ratio($from, $to).1 },
            { $response.design($from as f64).taps() },
        >;
    };

    (@halve $filter:ident, $stage:ident, $from:literal, $to:literal, $response:expr) => {
        const _: () = assert!($from == 2 * $to, "`halve` needs exactly half the rate");

        static $filter: $crate::table::HalfBand<{ $response.design($from as f64).pairs() }> =
            $crate::table::HalfBand::new(&$response.design($from as f64));

        type $stage = $crate::stage::Halve<{ $response.design($from as f64).pairs() }>;
    };

    (@sharp $spectrum:ident, $stage:ident, $from:literal, $to:literal,
        $up:literal, $down:literal, $rate:literal, $response:expr) => {
        const _: () = assert!($from * $up == $to * $down, "this needs exactly half or double the rate");

        #[allow(long_running_const_eval)]
        static $spectrum: $crate::table::Spectrum<$up, $down> =
            $crate::table::Spectrum::new(&$response.design($rate as f64));

        type $stage = $crate::stage::Spectral<$up, $down>;
    };

    (@chain $quality:ty, $from:literal, $to:literal) => {
        impl $crate::convert::Convert<$from, $to> for $quality {
            type Stage = $crate::stage::Chain<First, Second>;

            fn stage() -> Self::Stage {
                $crate::stage::Chain::new(First::new(&FIRST), Second::new(&SECOND))
            }
        }
    };
}

/// `to / from` in lowest terms.
#[doc(hidden)] // For `convert!`.
#[must_use]
pub const fn ratio(from: u32, to: u32) -> (usize, usize) {
    let (mut a, mut b) = (from, to);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    ((to / a) as usize, (from / a) as usize)
}

convert!(Fast: 44_100 => 48_000);
convert!(Fast: 48_000 => 44_100);
convert!(Fast: 88_200 => 44_100, halve);
convert!(Fast: 96_000 => 48_000, halve);
convert!(Fast: 176_400 => 88_200 => 44_100, halve, halve);
convert!(Fast: 192_000 => 96_000 => 48_000, halve, halve);

convert!(Full: 44_100 => 88_200 => 48_000, sharp_double, ratio);
convert!(Full: 48_000 => 96_000 => 44_100, sharp_double, ratio);
convert!(Full: 88_200 => 44_100, sharp_halve);
convert!(Full: 96_000 => 48_000, sharp_halve);
convert!(Full: 176_400 => 88_200 => 44_100, halve, sharp_halve);
convert!(Full: 192_000 => 96_000 => 48_000, halve, sharp_halve);
convert!(Full: 48_000 => 16_000);
