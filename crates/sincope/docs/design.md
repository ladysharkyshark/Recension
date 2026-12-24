# Design

## Priorities

1. Correct
2. Fast
3. Easy to understand, through layers that cost nothing at run time

## Layers

Each layer only uses the ones above it.

| Layer | What it is | State |
|---|---|---|
| `math` | Sine and Bessel functions that run at compile time | done |
| `window` | How a filter fades out | done |
| `filter` | From "keep up to 20 kHz" to a curve | done |
| `fft` | From samples to frequencies and back, private | done |
| `table` | The curve as rows of `f32`, one row per position between input samples, or as gains for an FFT | done |
| `kernel` | The inner loops, private | done |
| `stage` | Samples flowing through one filter: any ratio, halving the rate, or very steep | done |
| `quality` | How clean a conversion should be | done |
| `convert` | One or two stages in a row, from one sample rate to another | done |
| `channels` | Stereo and more | done |

## Customizing it

Behaviour is chosen when compiling, so there is nothing to decide in the inner loops:

```rust
let mut mono = Resampler::<44_100, 48_000>::new();
let mut live = Resampler::<44_100, 48_000, LowLatency>::new();
let mut stereo = Channels::<_, 2>::new(mono.clone());
```

- **Const generics** set the sample rates and the number of channels. A conversion without filters is a compile error.
- **Types** set the quality. `Quality` is a trait, so you can write your own, and `convert!` builds the filters for it.
- **Feature flags** cover the environment: `std` for detecting the CPU at run time.

An earlier sketch had a name for each conversion, such as `Cd48k`. The rates themselves are easier to read, and there is nothing to look up.

`convert!` makes a new type for each custom quality. That can't be avoided: Rust only lets a crate implement `Convert` for `Full` if it owns one of the two. The macro at least writes the type for you.

## Decisions

- **`f32` only** to start with.
- **Safe loops that LLVM vectorizes.** Hand-written SIMD only once those stop improving. The only `unsafe` is the call to the AVX2 version, after checking that the CPU has it.
- **Stable Rust.** Nightly features are fine where they help, but nothing measured so far needs one.
- **Algebraic float operations** in the inner loops (`f32::algebraic_add`). They let LLVM reorder sums, which is where most of the speed comes from. In exchange, results may differ in the last bits between CPUs or chunk sizes.
- **Two qualities.** *Full* is the default, because it suits files best: it is clean across the whole band, and fast. *LowLatency* is for live audio, and clean up to 20 kHz. See [Latency](#latency).
- **No code from soxr**, which is LGPL. It is only used for comparison.

## Latency

This is how far the output lags behind the input, at most, if samples come in one by one:

| From | To | *LowLatency* | *Full* |
|---|---|---|---|
| 44.1 kHz | 48 kHz | 1.1 ms | 97 ms |
| 48 kHz | 44.1 kHz | 1.1 ms | 97 ms |
| 88.2 kHz | 44.1 kHz | 1.1 ms | 41 ms |
| 88.2 kHz | 48 kHz | | 44 ms |
| 96 kHz | 48 kHz | 0.6 ms | 37 ms |
| 176.4 kHz | 44.1 kHz | 1.2 ms | 41 ms |
| 176.4 kHz | 48 kHz | | 20 ms |
| 192 kHz | 48 kHz | 0.7 ms | 38 ms |
| 48 kHz | 16 kHz | | 47 ms |

- *LowLatency* only waits for the samples after an output that its filter needs. From 44.1 to 48 kHz, that is 46 samples, or 1 ms.
- *Full* waits for two whole blocks, because it converts both with one FFT. From 44.1 to 48 kHz, that is about 4,400 samples. One block at a time would halve the latency, and nearly double the work.
- Audio usually comes in chunks, and the length of a chunk comes on top.
- For files, latency doesn't matter. The output still starts with the first sample.

A test in [`tests/convert.rs`](../tests/convert.rs) checks these numbers.

## Conversions

| From | To | *LowLatency* | *Full* |
|---|---|---|---|
| 44.1 kHz | 48 kHz | 160 filter rows | one FFT |
| 48 kHz | 44.1 kHz | 147 filter rows | one FFT |
| 96 or 88.2 kHz | half | one halving | one FFT |
| 88.2 or 176.4 kHz | 48 kHz | not built in | one FFT |
| 48 kHz | 16 kHz | not possible, there is nothing up to 20 kHz | one FFT |
| 192 or 176.4 kHz | a quarter | two halvings | one halving, then one FFT |

*Full* needs 41 to 66 KB for each channel, 40 KB of stack and 110 KB of tables for each pair of rates. *LowLatency* needs 0.4 to 33 KB for each channel.
