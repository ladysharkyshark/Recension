//! Mixes surround down to stereo, with the same amounts as `opusenc`.

use std::f32::consts::FRAC_1_SQRT_2;

use crate::Error;

/// How much of a channel goes to the left and to the right.
type Amount = [f32; 2];

const LEFT: Amount = [1.0, 0.0];
const RIGHT: Amount = [0.0, 1.0];
const CENTER: Amount = [FRAC_1_SQRT_2, FRAC_1_SQRT_2];
const LOW: Amount = [FRAC_1_SQRT_2, FRAC_1_SQRT_2];
const SURROUND_LEFT: Amount = [0.866, 0.5];
const SURROUND_RIGHT: Amount = [0.5, 0.866];
const BACK_CENTER: Amount = [0.6123, 0.6123];

/// Turns any number of channels into `N`, which is 1 or 2.
pub(crate) struct Mixer<const N: usize> {
    /// Missing if there's nothing to do.
    amounts: Option<Vec<Amount>>,
}

impl<const N: usize> Mixer<N> {
    pub(crate) fn new(channels: u8) -> Result<Self, Error> {
        if usize::from(channels) == N {
            return Ok(Self { amounts: None });
        }
        // The order is the same in WAV and FLAC files.
        #[rustfmt::skip]
        let mut amounts = match channels {
            3 => vec![LEFT, RIGHT, CENTER],
            4 => vec![LEFT, RIGHT, SURROUND_LEFT, SURROUND_RIGHT],
            5 => vec![LEFT, RIGHT, CENTER, SURROUND_LEFT, SURROUND_RIGHT],
            6 => vec![LEFT, RIGHT, CENTER, LOW, SURROUND_LEFT, SURROUND_RIGHT],
            7 => vec![LEFT, RIGHT, CENTER, LOW, BACK_CENTER, SURROUND_LEFT, SURROUND_RIGHT],
            8 => vec![
                LEFT, RIGHT, CENTER, LOW,
                SURROUND_LEFT, SURROUND_RIGHT, SURROUND_LEFT, SURROUND_RIGHT,
            ],
            _ => return Err(Error::Channels(channels)),
        };
        // If every channel is as loud as possible, the result just fits.
        let sum: f32 = amounts.iter().map(|amount| amount[0]).sum();
        for amount in amounts.as_flattened_mut() {
            *amount /= sum;
        }
        Ok(Self {
            amounts: Some(amounts),
        })
    }

    /// Replaces the content of `frames`.
    pub(crate) fn mix(&self, samples: &[f32], frames: &mut Vec<[f32; N]>) {
        frames.clear();
        let Some(amounts) = &self.amounts else {
            frames.extend_from_slice(samples.as_chunks().0);
            return;
        };
        frames.extend(samples.chunks_exact(amounts.len()).map(|channels| {
            let mut frame = [0.0; N];
            for (sample, amount) in channels.iter().zip(amounts) {
                for (mixed, amount) in frame.iter_mut().zip(amount) {
                    *mixed += sample * amount;
                }
            }
            frame
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_gets_too_loud() {
        for channels in 3..=8 {
            let mut frames = Vec::new();
            let mixer = Mixer::<2>::new(channels).unwrap();
            mixer.mix(&vec![1.0; channels.into()], &mut frames);
            let [[left, right]] = frames[..] else {
                panic!("{frames:?}");
            };
            assert!((left - 1.0).abs() < 1e-6, "{channels}: {left}");
            assert!((right - 1.0).abs() < 1e-6, "{channels}: {right}");
        }
    }

    #[test]
    fn keeps_left_and_right_apart() {
        let mut frames = Vec::new();
        Mixer::<2>::new(6)
            .unwrap()
            .mix(&[1.0, 0.0, 0.0, 0.0, 0.0, 0.0], &mut frames);
        assert!(frames[0][0] > 0.2);
        assert_eq!(frames[0][1].to_bits(), 0);

        Mixer::<2>::new(2).unwrap().mix(&[1.0, 0.5], &mut frames);
        assert_eq!(frames, [[1.0, 0.5]]);
        assert!(Mixer::<2>::new(9).is_err());
    }
}
