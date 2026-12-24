//! How good a conversion should be, and what that costs.
//!
//! Every conversion between two rates has the same problem. The lower rate can
//! only hold frequencies up to half of it, its *Nyquist frequency*. A filter
//! can't go from keeping everything to removing everything at one exact point.
//! It needs some room, and less room means a longer, slower filter.
//!
//! A [`Quality`] says where that room is:
//!
//! - [`Fast`] keeps everything up to 20 kHz clean. Unwanted frequencies can end
//!   up above that, where nearly nobody hears them.
//! - [`Full`] allows no unwanted frequencies at all. It takes a bit longer, and
//!   its output lags further behind.
//!
//! You can write your own, and use [`convert!`](crate::convert!) to build its
//! filters.

use crate::filter::Response;

/// A quality to convert with.
///
/// ```
/// use sincope::quality::{Folding, Passband, Profile, Quality};
///
/// /// For speech.
/// struct Phone;
///
/// impl Quality for Phone {
///     const PROFILE: Profile = Profile {
///         passband: Passband::Hz(7_000.0),
///         folding: Folding::AbovePassband,
///         attenuation: 80.0,
///     };
/// }
/// ```
pub trait Quality {
    /// What the filters should do.
    const PROFILE: Profile;
}

/// Clean up to 20 kHz, and fast.
///
/// Frequencies above 20 kHz may be mirrored to somewhere else above 20 kHz.
#[derive(Clone, Copy, Debug, Default)]
pub struct Fast;

impl Quality for Fast {
    const PROFILE: Profile = Profile {
        passband: Passband::Hz(20_000.0),
        folding: Folding::AbovePassband,
        attenuation: 125.0,
    };
}

/// Clean everywhere, and a bit slower.
///
/// Keeps 90.7% of what the lower rate can hold: up to 20 kHz at 44.1 kHz, and
/// 21.8 kHz at 48 kHz. From there it fades out, and nothing is mirrored.
#[derive(Clone, Copy, Debug, Default)]
pub struct Full;

impl Quality for Full {
    const PROFILE: Profile = Profile {
        passband: Passband::OfNyquist(20_000.0 / 22_050.0),
        folding: Folding::Nowhere,
        attenuation: 125.0,
    };
}

/// Describes a [`Quality`], for any pair of sample rates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Profile {
    /// Frequencies to keep as they are.
    pub passband: Passband,
    /// Where unwanted frequencies may end up.
    pub folding: Folding,
    /// How much quieter unwanted frequencies become everywhere else, in dB.
    pub attenuation: f64,
}

/// The highest frequency to keep.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Passband {
    /// The same for all rates.
    Hz(f64),
    /// A part of the highest frequency that the lower rate can hold, from 0 to 1.
    OfNyquist(f64),
}

/// Where unwanted frequencies may end up.
///
/// Changing the rate mirrors frequencies around the lower rate's Nyquist
/// frequency. From 96 to 48 kHz, 25 kHz comes out as 23 kHz.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Folding {
    /// Above the passband. That gives the filter twice as much room.
    AbovePassband,
    /// Nowhere.
    Nowhere,
}

impl Profile {
    const fn passband(self, rate: f64) -> f64 {
        match self.passband {
            Passband::Hz(hz) => hz,
            Passband::OfNyquist(part) => part * rate / 2.0,
        }
    }

    /// The filter for converting `from` one rate `to` another, in Hz.
    ///
    /// # Panics
    ///
    /// If the lower rate can't hold the whole passband. For example, 16 kHz audio
    /// has nothing above 8 kHz, so [`Fast`] can't promise 20 kHz.
    #[must_use]
    pub const fn response(self, from: u32, to: u32) -> Response {
        let rate = if from < to { from } else { to } as f64;
        let passband = self.passband(rate);
        assert!(
            passband < rate / 2.0,
            "this quality keeps higher frequencies than the lower sample rate can hold. \
             Use a lower passband, or one relative to the rate, as in `Full`"
        );
        Response {
            passband,
            stopband: match self.folding {
                Folding::AbovePassband => rate - passband,
                Folding::Nowhere => rate / 2.0,
            },
            attenuation: self.attenuation,
        }
    }

    /// The filter for an extra step in between: `from` one rate to `middle`,
    /// when it will be converted `to` a lower rate after that.
    ///
    /// It has a lot of room, because the next filter removes everything above
    /// what the last rate can hold. Only what is mirrored to below that matters.
    #[must_use]
    pub const fn first_response(self, middle: u32, to: u32) -> Response {
        let keep = match self.folding {
            Folding::AbovePassband => self.passband(to as f64),
            Folding::Nowhere => to as f64 / 2.0,
        };
        Response {
            passband: keep,
            stopband: middle as f64 - keep,
            attenuation: self.attenuation,
        }
    }

    /// The filter for a last step: from `middle` to the final rate, when the rate
    /// was first doubled with the filter `first`.
    ///
    /// That one left nothing above its stopband, so there is a lot of room.
    #[must_use]
    pub const fn last_response(self, first: Response, middle: u32) -> Response {
        Response {
            stopband: middle as f64 - first.stopband,
            ..first
        }
    }
}
