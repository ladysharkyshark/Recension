//! Shared by the tests.
#![allow(dead_code, reason = "not every test uses all of it")]

use sincope::stage::Stage;
use std::f64::consts::PI;

/// Repeatable random numbers (xorshift), from 0 to `u64::MAX`.
pub struct Random(pub u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn below(&mut self, end: usize) -> usize {
        (self.next() % end as u64) as usize
    }

    pub fn noise(&mut self, len: usize) -> Vec<f32> {
        (0..len)
            .map(|_| (self.next() as f64 / u64::MAX as f64 - 0.5) as f32)
            .collect()
    }
}

/// Convert everything in one go.
pub fn convert(stage: &mut impl Stage, input: &[f32]) -> Vec<f32> {
    let mut output = vec![f32::NAN; stage.output_len(input.len())];
    let progress = stage.process(input, &mut output);
    assert_eq!(progress.consumed, input.len());
    let finished = stage.finish(&mut output[progress.written..]);
    assert_eq!(progress.written + finished, output.len());
    assert_eq!(stage.finish(&mut [0.0; 8]), 0, "there must be nothing left");
    output
}

pub fn assert_close(actual: &[f32], expected: &[f32]) {
    assert_eq!(actual.len(), expected.len());
    for (i, (a, b)) in actual.iter().zip(expected).enumerate() {
        assert!((a - b).abs() < 1e-6, "sample {i} is {a}, expected {b}");
    }
}

/// Converts a tone and measures the result: the change in level, and the level
/// of everything that isn't the tone. Both are in dB, relative to the tone.
pub fn measure(stage: &mut impl Stage, from: f64, to: f64, frequency: f64) -> (f64, f64) {
    let angle = |i: usize, rate: f64| 2.0 * PI * frequency / rate * i as f64;
    let input: Vec<f32> = (0..from as usize / 4)
        .map(|i| (0.5 * angle(i, from).sin()) as f32)
        .collect();
    let output = convert(stage, &input);

    // Fit a sine and a cosine to the middle, then see what they don't explain.
    let middle = || (output.len() / 4..output.len() * 3 / 4).map(|i| (i, f64::from(output[i])));
    let (mut ss, mut sc, mut cc, mut ys, mut yc) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (i, y) in middle() {
        let (s, c) = angle(i, to).sin_cos();
        ss += s * s;
        sc += s * c;
        cc += c * c;
        ys += y * s;
        yc += y * c;
    }
    let determinant = ss * cc - sc * sc;
    let a = (ys * cc - yc * sc) / determinant;
    let b = (yc * ss - ys * sc) / determinant;
    let rest: f64 = middle()
        .map(|(i, y)| {
            let (s, c) = angle(i, to).sin_cos();
            (y - a * s - b * c).powi(2)
        })
        .sum::<f64>()
        / middle().count() as f64;

    let level = 20.0 * (a.hypot(b) / 0.5).log10();
    (level, 10.0 * (rest / 0.125).log10())
}

/// Cuts the same input up in random ways, and expects the same output.
pub fn assert_chunks_make_no_difference(new: impl Fn() -> Box<dyn Stage>) {
    let mut random = Random(2);
    let input = random.noise(12_000);
    let expected = {
        let mut stage = new();
        let mut output = vec![0.0; stage.output_len(input.len())];
        let progress = stage.process(&input, &mut output);
        stage.finish(&mut output[progress.written..]);
        output
    };

    for _ in 0..200 {
        let mut stage = new();
        let mut output = Vec::new();
        let mut rest = &input[..];
        let largest = 1 + random.below(400);
        while !rest.is_empty() {
            // Both sizes are random, and either may be 0.
            let chunk = &rest[..random.below(largest + 1).min(rest.len())];
            let mut buffer = vec![0.0; random.below(largest + 1)];
            let progress = stage.process(chunk, &mut buffer);
            output.extend_from_slice(&buffer[..progress.written]);
            rest = &rest[progress.consumed..];
        }
        loop {
            let mut buffer = vec![0.0; 1 + random.below(50)];
            let written = stage.finish(&mut buffer);
            output.extend_from_slice(&buffer[..written]);
            if written == 0 {
                break;
            }
        }
        assert_close(&output, &expected);
    }
}
