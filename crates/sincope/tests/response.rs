//! Measures what designed filters really do to each frequency.

use sincope::filter::{Response, WindowedSinc};
use std::f64::consts::PI;

/// Points per input sample. The curve is continuous, and this is how finely we
/// look at it. 160 is also the number of positions 44.1 to 48 kHz uses.
const DETAIL: usize = 160;

/// The right half of the curve, from the centre out. The left half is the same.
fn sample(filter: &WindowedSinc) -> Vec<f64> {
    (0..=filter.reach() * DETAIL)
        .map(|i| filter.at(i as f64 / DETAIL as f64))
        .collect()
}

/// The gain at `frequency`, as a plain factor: a Fourier transform of the curve.
fn gain(curve: &[f64], frequency: f64, sample_rate: f64) -> f64 {
    let step = 2.0 * PI * frequency / sample_rate / DETAIL as f64;
    let half: f64 = (1..curve.len())
        .map(|i| curve[i] * (step * i as f64).cos())
        .sum();
    (curve[0] + 2.0 * half) / DETAIL as f64
}

fn decibels(gain: f64) -> f64 {
    20.0 * gain.abs().log10()
}

/// Every conversion the music library needs, a full-band one, and a range of
/// attenuations.
const CASES: [(f64, Response); 11] = [
    (44_100.0, response(20_000.0, 24_100.0, 125.0)),
    (44_100.0, response(20_000.0, 22_050.0, 125.0)),
    (88_200.0, response(20_000.0, 24_100.0, 125.0)),
    (96_000.0, response(20_000.0, 28_000.0, 125.0)),
    (192_000.0, response(20_000.0, 76_000.0, 125.0)),
    (44_100.0, response(20_000.0, 24_100.0, 51.0)),
    (44_100.0, response(20_000.0, 24_100.0, 80.0)),
    (44_100.0, response(20_000.0, 24_100.0, 100.0)),
    (44_100.0, response(20_000.0, 24_100.0, 110.0)),
    (44_100.0, response(20_000.0, 24_100.0, 140.0)),
    (44_100.0, response(20_000.0, 24_100.0, 160.0)),
];

const fn response(passband: f64, stopband: f64, attenuation: f64) -> Response {
    Response {
        passband,
        stopband,
        attenuation,
    }
}

#[test]
fn keeps_the_passband() {
    for (rate, response) in CASES {
        let curve = sample(&response.design(rate));
        for i in 0..=200 {
            let frequency = response.passband * f64::from(i) / 200.0;
            let gain = gain(&curve, frequency, rate);
            // The curve strays equally far from 1 here and from 0 up there.
            let error = decibels(gain - 1.0);
            assert!(
                error < -response.attenuation,
                "{response:?}: error is {error} dB at {frequency} Hz"
            );
        }
    }
}

#[test]
fn removes_the_stopband() {
    for (rate, response) in CASES {
        let curve = sample(&response.design(rate));
        for i in 0..=1000 {
            // Up to twice the sample rate. Images appear well above it.
            let frequency = response.stopband + 2.0 * rate * f64::from(i) / 1000.0;
            let level = decibels(gain(&curve, frequency, rate));
            assert!(
                level < -response.attenuation,
                "{response:?}: {level} dB at {frequency} Hz"
            );
        }
    }
}

#[test]
fn halves_the_level_at_the_cutoff() {
    for (rate, response) in CASES {
        let curve = sample(&response.design(rate));
        let cutoff = (response.passband + response.stopband) / 2.0;
        assert!((gain(&curve, cutoff, rate) - 0.5).abs() < 0.001);
    }
}

/// Kaiser's estimate is worst for short filters that only have weights at whole
/// samples, such as the first step from 192 to 48 kHz. This tries many.
#[test]
fn short_filters_remove_enough_too() {
    let rate = 192_000.0;
    for attenuation in (52..=160).step_by(6).map(f64::from) {
        for stopband in (22_000..80_000).step_by(1900).map(f64::from) {
            let filter = response(20_000.0, stopband, attenuation).design(rate);
            let weights: Vec<f64> = (0..=filter.reach()).map(|i| filter.at(i as f64)).collect();
            let sum = weights[0] + 2.0 * weights[1..].iter().sum::<f64>();
            for i in 0..=300 {
                // Look more closely near the edge, where it is worst.
                let part = f64::from(i) / 300.0;
                let frequency = stopband + (rate / 2.0 - stopband) * part * part;
                let step = 2.0 * PI * frequency / rate;
                let half: f64 = (1..weights.len())
                    .map(|i| weights[i] * (step * i as f64).cos())
                    .sum();
                let level = decibels((weights[0] + 2.0 * half) / sum);
                assert!(
                    level < -attenuation,
                    "stopband {stopband}: {level:.1} dB at {frequency:.0} Hz, not -{attenuation}"
                );
            }
        }
    }
}
