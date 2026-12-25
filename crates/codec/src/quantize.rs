//! Turns samples into whole numbers.

/// Rounds samples to a bit depth.
///
/// Rounding alone distorts quiet sounds. Dither is a little noise that turns the
/// distortion into a steady hiss, far quieter than any recording's own. This is the
/// plain triangular kind: the sum of two random numbers, each half a step up or down.
///
/// The noise is the same every time, so the same song always gives the same file.
pub(crate) struct Quantizer {
    /// How many steps there are from 0 to 1.
    scale: f64,
    /// Where the random numbers are, or `None` without dither.
    random: Option<u64>,
}

impl Quantizer {
    pub(crate) fn new(bit_depth: u8, has_dither: bool) -> Self {
        Self {
            scale: scale(bit_depth),
            random: has_dither.then_some(0),
        }
    }

    /// Replaces the content of `output`. Samples that are too loud become as loud as
    /// possible.
    pub(crate) fn quantize(&mut self, samples: &[f32], output: &mut Vec<i32>) {
        let scale = self.scale;
        let round = |value: f64| {
            let value = value.round_ties_even().clamp(-scale, scale - 1.0);
            #[expect(clippy::cast_possible_truncation, reason = "it's a small whole number")]
            let value = value as i32;
            value
        };
        output.clear();
        let samples = samples.iter().map(|&sample| f64::from(sample) * scale);
        if let Some(random) = &mut self.random {
            output.extend(samples.map(|sample| round(sample + noise(random))));
        } else {
            output.extend(samples.map(round));
        }
    }
}

/// Whether all samples fit into this bit depth the way they are. Many 24-bit files have
/// only 16 real bits.
pub(crate) fn fits(samples: &[f32], bit_depth: u8) -> bool {
    let scale = scale(bit_depth);
    samples.iter().all(|&sample| {
        let value = f64::from(sample) * scale;
        value.fract() == 0.0 && (-scale..scale).contains(&value)
    })
}

fn scale(bit_depth: u8) -> f64 {
    f64::from(bit_depth - 1).exp2()
}

/// A random number between -1 and 1, where those in the middle are the most likely.
///
/// The random part is [SplitMix64](https://prng.di.unimi.it/splitmix64.c), which is in
/// the public domain.
fn noise(state: &mut u64) -> f64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut bits = *state;
    bits = (bits ^ bits >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    bits = (bits ^ bits >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
    bits ^= bits >> 31;
    #[expect(clippy::cast_possible_truncation, reason = "these are the two halves")]
    let (first, second) = (bits as u32, (bits >> 32) as u32);
    (f64::from(first) - f64::from(second)) / 32_f64.exp2()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quantize(samples: &[f32], has_dither: bool) -> Vec<i32> {
        let mut output = Vec::new();
        Quantizer::new(16, has_dither).quantize(samples, &mut output);
        output
    }

    #[test]
    fn keeps_whole_numbers() {
        let numbers: Vec<i32> = (-32768..32768).collect();
        #[expect(clippy::cast_precision_loss, reason = "they fit")]
        let samples: Vec<_> = numbers.iter().map(|&n| n as f32 / 32768.0).collect();
        assert_eq!(quantize(&samples, false), numbers);
        assert!(fits(&samples, 16));
        assert!(!fits(&samples, 15));
        assert!(!fits(&[1.0], 16));
    }

    #[test]
    fn never_wraps_around() {
        for has_dither in [false, true] {
            assert_eq!(quantize(&[1.0, 1.5], has_dither), [32767; 2]);
            assert_eq!(quantize(&[-1.5, -9.0], has_dither), [-32768; 2]);
        }
    }

    /// With this kind of dither, neither the average of the error nor its power depend on
    /// the sound. The power is a quarter of a step: 1/6 for the dither, 1/12 for rounding.
    #[test]
    fn dither_makes_the_error_independent_of_the_sound() {
        for value in [0.0, 0.1, 0.25, 0.5, 0.9, 1234.4] {
            let samples = vec![value / 32768.0; 1 << 20];
            let count = f64::from(1 << 20);
            let errors = quantize(&samples, true)
                .into_iter()
                .map(|output| f64::from(output) - f64::from(value));
            let mean = errors.clone().sum::<f64>() / count;
            let power = errors.map(|error| error * error).sum::<f64>() / count;
            assert!(mean.abs() < 0.003, "{value}: {mean}");
            assert!((power - 0.25).abs() < 0.003, "{value}: {power}");
        }
    }
}
