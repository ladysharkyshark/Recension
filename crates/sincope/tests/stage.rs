//! Checks what comes out of a stage against the definition, and measures it.

use sincope::{
    filter::{Response, WindowedSinc},
    stage::{Halve, Polyphase, Stage},
    table::{HalfBand, Table},
};
use std::f64::consts::PI;

const fn filter(rate: f64, stopband: f64) -> WindowedSinc {
    Response {
        passband: 20_000.0,
        stopband,
        attenuation: 125.0,
    }
    .design(rate)
}

const UP: WindowedSinc = filter(44_100.0, 24_100.0);
const DOWN: WindowedSinc = filter(48_000.0, 24_100.0);
const HALF: WindowedSinc = filter(96_000.0, 28_000.0);

static UP_TABLE: Table<160, { UP.taps() }> = Table::new(&UP);
static DOWN_TABLE: Table<147, { DOWN.taps() }> = Table::new(&DOWN);
static HALF_TABLE: Table<1, { HALF.taps() }> = Table::new(&HALF);
static HALF_BAND: HalfBand<{ HALF.pairs() }> = HalfBand::new(&HALF);

/// 44.1 to 48 kHz.
fn up() -> Polyphase<160, 147, { UP.taps() }> {
    Polyphase::new(&UP_TABLE)
}

/// 48 to 44.1 kHz.
fn down() -> Polyphase<147, 160, { DOWN.taps() }> {
    Polyphase::new(&DOWN_TABLE)
}

/// 96 to 48 kHz.
fn halve() -> Halve<{ HALF.pairs() }> {
    Halve::new(&HALF_BAND)
}

/// The same, the slow way.
fn half() -> Polyphase<1, 2, { HALF.taps() }> {
    Polyphase::new(&HALF_TABLE)
}

/// Repeatable random numbers (xorshift), from 0 to `u64::MAX`.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, end: usize) -> usize {
        (self.next() % end as u64) as usize
    }

    fn noise(&mut self, len: usize) -> Vec<f32> {
        (0..len)
            .map(|_| (self.next() as f64 / u64::MAX as f64 - 0.5) as f32)
            .collect()
    }
}

/// Convert everything in one go.
fn convert(stage: &mut impl Stage, input: &[f32]) -> Vec<f32> {
    let mut output = vec![f32::NAN; stage.output_len(input.len())];
    let progress = stage.process(input, &mut output);
    assert_eq!(progress.consumed, input.len());
    let finished = stage.finish(&mut output[progress.written..]);
    assert_eq!(progress.written + finished, output.len());
    assert_eq!(stage.finish(&mut [0.0; 8]), 0, "there must be nothing left");
    output
}

fn assert_close(actual: &[f32], expected: &[f32]) {
    assert_eq!(actual.len(), expected.len());
    for (i, (a, b)) in actual.iter().zip(expected).enumerate() {
        assert!((a - b).abs() < 1e-6, "sample {i} is {a}, expected {b}");
    }
}

/// The definition, computed slowly in `f64` with no table and no chunks: put the
/// curve on the output's position and add up every input sample below it.
fn by_definition(filter: &WindowedSinc, up: usize, down: usize, input: &[f32]) -> Vec<f32> {
    (0..(input.len() * up).div_ceil(down))
        .map(|i| {
            let position = (i * down) as f64 / up as f64;
            let reach = filter.reach() as i64 + 1;
            let centre = position as i64;
            let (mut sum, mut weights) = (0.0, 0.0);
            for j in centre - reach..=centre + reach {
                let weight = filter.at(j as f64 - position);
                weights += weight;
                let sample = usize::try_from(j).ok().and_then(|j| input.get(j));
                sum += weight * f64::from(*sample.unwrap_or(&0.0));
            }
            (sum / weights) as f32
        })
        .collect()
}

#[test]
fn matches_the_definition() {
    let input = Random(1).noise(5000);
    assert_close(
        &convert(&mut up(), &input),
        &by_definition(&UP, 160, 147, &input),
    );
    assert_close(
        &convert(&mut down(), &input),
        &by_definition(&DOWN, 147, 160, &input),
    );
    let expected = by_definition(&HALF, 1, 2, &input);
    assert_close(&convert(&mut half(), &input), &expected);
    assert_close(&convert(&mut halve(), &input), &expected);
}

/// The original interpolator lost samples between chunks.
#[test]
fn chunks_make_no_difference() {
    fn check(new: impl Fn() -> Box<dyn Stage>) {
        let mut random = Random(2);
        let input = random.noise(3000);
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
    check(|| Box::new(up()));
    check(|| Box::new(down()));
    check(|| Box::new(half()));
    check(|| Box::new(halve()));
}

#[test]
fn every_input_length_gives_the_exact_output_length() {
    // One stage for all of them, so this also checks that `finish` resets it.
    let (mut up, mut down, mut half, mut halve) = (up(), down(), half(), halve());
    for len in 0..500 {
        let input = vec![1.0; len];
        assert_eq!(convert(&mut up, &input).len(), (len * 160).div_ceil(147));
        assert_eq!(convert(&mut down, &input).len(), (len * 147).div_ceil(160));
        assert_eq!(convert(&mut half, &input).len(), len.div_ceil(2));
        assert_eq!(convert(&mut halve, &input).len(), len.div_ceil(2));
    }
}

#[test]
fn nothing_is_left_over_from_the_previous_stream() {
    fn check(mut stage: impl Stage + Clone) {
        let mut random = Random(3);
        let (first, second) = (random.noise(777), random.noise(777));
        let expected = convert(&mut stage.clone(), &second);

        convert(&mut stage, &first);
        assert_close(&convert(&mut stage, &second), &expected);

        let _ = stage.process(&first, &mut [0.0; 1000]);
        stage.reset();
        assert_close(&convert(&mut stage, &second), &expected);
    }
    check(up());
    check(halve());
}

/// One loud sample turns into the filter's own curve, centred on that sample.
#[test]
fn a_click_comes_out_as_the_filter() {
    let mut input = vec![0.0; 441];
    input[147] = 1.0;
    let output = convert(&mut up(), &input);
    let loudest = (0..output.len()).max_by(|&a, &b| output[a].total_cmp(&output[b]));
    assert_eq!(loudest, Some(160));
    for offset in 1..50 {
        let distance = offset as f64 * 147.0 / 160.0;
        assert!((f64::from(output[160 + offset]) - UP.at(distance)).abs() < 1e-6);
        assert!((output[160 + offset] - output[160 - offset]).abs() < 1e-6);
    }
}

#[test]
fn a_constant_stays_constant() {
    for output in [
        convert(&mut up(), &[0.5; 2000]),
        convert(&mut down(), &[0.5; 2000]),
        convert(&mut half(), &[0.5; 2000]),
        convert(&mut halve(), &[0.5; 2000]),
    ] {
        // The edges fade, because there is silence next to them.
        for sample in &output[100..output.len() - 100] {
            assert!((sample - 0.5).abs() < 1e-6);
        }
    }
}

/// Converts a tone and measures the result: the change in level, and the level
/// of everything that isn't the tone. Both are in dB, relative to the tone.
fn measure(stage: &mut impl Stage, from: f64, to: f64, frequency: f64) -> (f64, f64) {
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

#[test]
fn tones_come_through_clean() {
    fn check(stage: &mut impl Stage, from: f64, to: f64) {
        for frequency in [
            97.0, 997.0, 3001.0, 7001.0, 10_007.0, 13_001.0, 16_001.0, 19_001.0, 19_997.0,
        ] {
            let (level, rest) = measure(stage, from, to, frequency);
            println!("{from} to {to}, {frequency} Hz: level {level:+.5} dB, rest {rest:.1} dB");
            assert!(level.abs() < 0.000_1, "{level} dB at {frequency} Hz");
            assert!(rest < -125.0, "{rest} dB at {frequency} Hz");
        }
    }
    check(&mut up(), 44_100.0, 48_000.0);
    check(&mut down(), 48_000.0, 44_100.0);
    check(&mut half(), 96_000.0, 48_000.0);
    check(&mut halve(), 96_000.0, 48_000.0);
}

/// Frequencies that the lower rate can't hold, which would fold into the music.
#[test]
fn high_frequencies_do_not_fold_down() {
    for frequency in (28_000..48_000).step_by(499) {
        let angle = 2.0 * PI * f64::from(frequency) / 96_000.0;
        let input: Vec<f32> = (0..24_000)
            .map(|i| (0.5 * (angle * f64::from(i)).sin()) as f32)
            .collect();
        let output = convert(&mut halve(), &input);
        let middle = &output[3000..9000];
        let power = middle.iter().map(|&y| f64::from(y).powi(2)).sum::<f64>() / 6000.0;
        let level = 10.0 * (power / 0.125).log10();
        assert!(level < -125.0, "{level} dB at {frequency} Hz");
    }
}
