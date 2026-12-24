//! How long each conversion takes, for one second of mono audio.
//!
//! ```sh
//! cargo bench -p sincope
//! ```
//!
//! Criterion compares every run with the previous one and reports what changed.

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use sincope::{
    filter::{Response, WindowedSinc},
    stage::{Halve, Polyphase, Stage},
    table::{HalfBand, Table},
};
use std::hint::black_box;

const fn filter(rate: f64, stopband: f64) -> WindowedSinc {
    Response {
        passband: 20_000.0,
        stopband,
        attenuation: 125.0,
    }
    .design(rate)
}

const UP: WindowedSinc = filter(44_100.0, 24_100.0);
const HALF: WindowedSinc = filter(96_000.0, 28_000.0);
static UP_TABLE: Table<160, { UP.taps() }> = Table::new(&UP);
static HALF_BAND: HalfBand<{ HALF.pairs() }> = HalfBand::new(&HALF);

/// Repeatable noise (xorshift). The values don't affect the speed, but silence
/// might.
fn noise(len: usize) -> Vec<f32> {
    let mut state = 1_u64;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state as f64 / u64::MAX as f64 - 0.5) as f32
        })
        .collect()
}

fn bench(criterion: &mut Criterion, name: &str, rate: usize, mut stage: impl Stage) {
    let input = noise(rate);
    let mut output = vec![0.0; stage.output_len(input.len())];

    let mut group = criterion.benchmark_group("convert");
    group.throughput(Throughput::Elements(rate as u64));
    group.bench_function(name, |bencher| {
        bencher.iter(|| {
            let progress = stage.process(black_box(&input), &mut output);
            stage.finish(&mut output[progress.written..]);
            black_box(&output);
        });
    });
    group.finish();
}

fn conversions(criterion: &mut Criterion) {
    let up = Polyphase::<160, 147, _>::new(&UP_TABLE);
    bench(criterion, "44.1 to 48 kHz", 44_100, up);

    let half = Halve::new(&HALF_BAND);
    bench(criterion, "96 to 48 kHz", 96_000, half);
}

criterion_group!(benches, conversions);
criterion_main!(benches);
