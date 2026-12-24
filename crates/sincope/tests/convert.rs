//! Checks every conversion at every quality, from the outside.

mod common;

use common::{Random, assert_chunks_make_no_difference, assert_close, convert, measure};
use sincope::{Channels, Full, LowLatency, Resampler, convert::Convert, quality::Quality};
use std::f64::consts::PI;

sincope::convert! {
    /// Made with the macro, from outside of the crate.
    struct Speech: Full;

    32_000 => 16_000;
    48_000 => 32_000;
}

/// Calls `$check::<FROM, TO, Quality>()` for all of them.
macro_rules! for_all {
    ($check:ident) => {
        for_all!($check, LowLatency);
        for_all!($check, Full);
        $check::<88_200, 48_000, Full>();
        $check::<176_400, 48_000, Full>();
        $check::<48_000, 16_000, Full>();
        $check::<32_000, 16_000, Speech>();
        $check::<48_000, 32_000, Speech>();
    };
    ($check:ident, $quality:ty) => {
        $check::<44_100, 48_000, $quality>();
        $check::<48_000, 44_100, $quality>();
        $check::<88_200, 44_100, $quality>();
        $check::<96_000, 48_000, $quality>();
        $check::<176_400, 44_100, $quality>();
        $check::<192_000, 48_000, $quality>();
    };
}

#[test]
fn chunks_make_no_difference() {
    fn check<const FROM: u32, const TO: u32, Q: Convert<FROM, TO, Stage: 'static> + 'static>() {
        assert_chunks_make_no_difference(|| Box::new(Resampler::<FROM, TO, Q>::new()));
    }
    for_all!(check);
}

#[test]
fn lengths_are_exact() {
    fn check<const FROM: u32, const TO: u32, Q: Convert<FROM, TO>>() {
        let mut resampler = Resampler::<FROM, TO, Q>::new();
        for len in (0..300).chain([5000, 44_100]) {
            let expected = (len as u64 * u64::from(TO)).div_ceil(u64::from(FROM));
            let output = convert(&mut resampler, &vec![0.1; len]);
            assert_eq!(
                output.len() as u64,
                expected,
                "{FROM} to {TO}, {len} samples"
            );
        }
    }
    for_all!(check);
}

/// These numbers are in the documentation, in `quality.rs` and `design.md`.
#[test]
fn latency_is_as_documented() {
    fn check<const FROM: u32, const TO: u32, Q: Convert<FROM, TO>>(documented: f64) {
        let mut resampler = Resampler::<FROM, TO, Q>::new();
        let mut output = [0.0; 10_000];
        let (mut written, mut worst) = (0, 0.0_f64);
        for consumed in 1..=30_000 {
            let progress = resampler.process(&[0.1], &mut output);
            assert_eq!(progress.consumed, 1);
            if progress.written > 0 {
                let now = f64::from(consumed) / f64::from(FROM);
                worst = worst.max(now - written as f64 / f64::from(TO));
            }
            written += progress.written;
        }
        let latency = 1000.0 * worst;
        assert!(
            latency <= documented && latency > 0.8 * documented,
            "{FROM} to {TO}: {latency:.2} ms, but the documentation says {documented} ms"
        );
    }

    check::<44_100, 48_000, LowLatency>(1.1);
    check::<48_000, 44_100, LowLatency>(1.1);
    check::<88_200, 44_100, LowLatency>(1.1);
    check::<96_000, 48_000, LowLatency>(0.6);
    check::<176_400, 44_100, LowLatency>(1.2);
    check::<192_000, 48_000, LowLatency>(0.7);

    check::<44_100, 48_000, Full>(97.0);
    check::<48_000, 44_100, Full>(97.0);
    check::<88_200, 44_100, Full>(41.0);
    check::<96_000, 48_000, Full>(37.0);
    check::<176_400, 44_100, Full>(41.0);
    check::<192_000, 48_000, Full>(38.0);
    check::<88_200, 48_000, Full>(44.0);
    check::<176_400, 48_000, Full>(20.0);
    check::<48_000, 16_000, Full>(47.0);
}

/// The highest frequency that has to be kept.
fn passband<const FROM: u32, const TO: u32, Q: Quality>() -> f64 {
    Q::PROFILE.response(FROM, TO).passband
}

#[test]
fn tones_come_through_clean() {
    fn check<const FROM: u32, const TO: u32, Q: Convert<FROM, TO>>() {
        let mut resampler = Resampler::<FROM, TO, Q>::new();
        for part in [0.005, 0.05, 0.2, 0.5, 0.8, 0.95, 0.9999] {
            let frequency = part * passband::<FROM, TO, Q>();
            let (level, rest) = measure(&mut resampler, f64::from(FROM), f64::from(TO), frequency);
            let what = format!("{FROM} to {TO}, {frequency:.0} Hz: {level:+.5} dB, rest {rest:.1}");
            assert!(level.abs() < 0.000_1, "{what}");
            assert!(rest < -125.0, "{what}");
        }
    }
    for_all!(check);
}

/// Plays tones that the lower rate can't hold, and checks where they end up.
#[test]
fn nothing_folds_into_the_part_to_keep_clean() {
    fn check<const FROM: u32, const TO: u32, Q: Convert<FROM, TO>>() {
        let (from, to) = (f64::from(FROM), f64::from(TO));
        let response = Q::PROFILE.response(FROM, TO);
        if response.stopband >= from / 2.0 {
            return; // The input can't hold a tone that high.
        }
        let mut resampler = Resampler::<FROM, TO, Q>::new();
        for i in 0..60 {
            let frequency =
                response.stopband + (from / 2.0 - response.stopband) * f64::from(i) / 60.0;
            // With two steps, more than one range ends up above the passband.
            let folded = (frequency - (frequency / to).round() * to).abs();
            if folded > response.passband && Q::PROFILE == LowLatency::PROFILE {
                continue;
            }
            let angle = 2.0 * PI * frequency / from;
            let input: Vec<f32> = (0..FROM / 4)
                .map(|i| (0.5 * (angle * f64::from(i)).sin()) as f32)
                .collect();
            let output = convert(&mut resampler, &input);
            let middle = &output[output.len() / 4..output.len() * 3 / 4];
            let power =
                middle.iter().map(|&y| f64::from(y).powi(2)).sum::<f64>() / middle.len() as f64;
            let level = 10.0 * (power / 0.125).log10();
            assert!(
                level < -125.0,
                "{FROM} to {TO}, {frequency:.0} Hz: {level:.1} dB"
            );
        }
    }
    for_all!(check);
}

#[test]
fn channels_stay_separate() {
    let mut random = Random(4);
    let (left, right) = (random.noise(20_000), random.noise(20_000));
    let frames: Vec<[f32; 2]> = left.iter().zip(&right).map(|(&l, &r)| [l, r]).collect();

    let one = Resampler::<44_100, 48_000>::new();
    let left = convert(&mut one.clone(), &left);
    let right = convert(&mut one.clone(), &right);

    let mut both = Channels::<_, 2>::new(one);
    for chunk in [1, 100, 5000, 20_000] {
        let mut output = Vec::new();
        let mut buffer = vec![[0.0; 2]; 6000];
        for mut rest in frames.chunks(chunk) {
            while !rest.is_empty() {
                let progress = both.process(rest, &mut buffer);
                output.extend_from_slice(&buffer[..progress.written]);
                rest = &rest[progress.consumed..];
            }
        }
        loop {
            let written = both.finish(&mut buffer[..7]);
            output.extend_from_slice(&buffer[..written]);
            if written == 0 {
                break;
            }
        }
        let (l, r): (Vec<f32>, Vec<f32>) = output.iter().map(|&[l, r]| (l, r)).unzip();
        assert_close(&l, &left);
        assert_close(&r, &right);
    }
}
