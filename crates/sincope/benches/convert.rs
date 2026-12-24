//! How long each conversion takes, for one second of mono audio.
//!
//! ```sh
//! cargo bench -p sincope
//! ```
//!
//! Criterion compares every run with the previous one and reports what changed.

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use sincope::{Channels, Full, LowLatency, Resampler, convert::Convert};
use std::hint::black_box;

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

fn bench<const FROM: u32, const TO: u32, Q: Convert<FROM, TO>>(
    criterion: &mut Criterion,
    name: &str,
    chunk: usize,
) {
    let input = noise(FROM as usize);
    let mut output = vec![0.0; TO as usize];
    let mut resampler = Resampler::<FROM, TO, Q>::new();

    let mut group = criterion.benchmark_group("convert");
    group.throughput(Throughput::Elements(FROM.into()));
    group.bench_function(name, |bencher| {
        bencher.iter(|| {
            let mut written = 0;
            for chunk in black_box(&input).chunks(chunk) {
                let progress = resampler.process(chunk, &mut output[written..]);
                written += progress.written;
            }
            resampler.finish(&mut output[written..]);
            black_box(&output);
        });
    });
    group.finish();
}

fn conversions(criterion: &mut Criterion) {
    // Everything at once.
    bench::<44_100, 48_000, LowLatency>(criterion, "44.1 to 48 kHz", usize::MAX);
    bench::<96_000, 48_000, LowLatency>(criterion, "96 to 48 kHz", usize::MAX);
    bench::<192_000, 48_000, LowLatency>(criterion, "192 to 48 kHz", usize::MAX);
    bench::<44_100, 48_000, Full>(criterion, "44.1 to 48 kHz, full", usize::MAX);
    bench::<96_000, 48_000, Full>(criterion, "96 to 48 kHz, full", usize::MAX);

    // The usual size of a FLAC block, and a small one.
    bench::<44_100, 48_000, LowLatency>(criterion, "44.1 to 48 kHz, 4096 at a time", 4096);
    bench::<44_100, 48_000, LowLatency>(criterion, "44.1 to 48 kHz, 1024 at a time", 1024);
}

fn stereo(criterion: &mut Criterion) {
    let samples = noise(2 * 44_100);
    let (frames, _) = samples.as_chunks::<2>();
    let mut output = vec![[0.0; 2]; 48_000];
    let mut resampler = Channels::<_, 2>::new(Resampler::<44_100, 48_000>::new());

    let mut group = criterion.benchmark_group("convert");
    group.throughput(Throughput::Elements(2 * 44_100));
    group.bench_function("44.1 to 48 kHz, stereo", |bencher| {
        bencher.iter(|| {
            let progress = resampler.process(black_box(frames), &mut output);
            resampler.finish(&mut output[progress.written..]);
            black_box(&output);
        });
    });
    group.finish();
}

criterion_group!(benches, conversions, stereo);
criterion_main!(benches);
