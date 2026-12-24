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
| `table` | The curve as rows of `f32`, one row per position between input samples | done |
| `kernel` | The inner loops, private | done |
| `stage` | Samples flowing through one filter: any ratio, or halving the rate | done |
| `converter` | One or more stages in a row, from one sample rate to another | |

## Customizing it

Behaviour is chosen when compiling, so there is nothing to decide in the inner loops. This is a direction, not a finished interface:

```rust
let mut resampler = Resampler::<Cd48k, Fast>::new();
```

- **Types** pick the conversion and the quality preset. Both are traits, so you can write your own.
- **Const generics** set the ratio and the filter length inside a stage.
- **Feature flags** cover the environment: `std` for detecting the CPU at run time, `alloc` for ratios that are only known at run time.

## Decisions

- **`f32` only** to start with.
- **Safe loops that LLVM vectorizes.** Hand-written SIMD only once those stop improving. The only `unsafe` is the call to the AVX2 version, after checking that the CPU has it.
- **Stable Rust.** Nightly features are fine where they help, but nothing measured so far needs one.
- **Algebraic float operations** in the inner loops (`f32::algebraic_add`). They let LLVM reorder sums, which is where most of the speed comes from. In exchange, results may differ in the last bits between CPUs or chunk sizes.
- **Two presets.** *Fast* is clean up to 20 kHz. *Full* is clean across the whole band and needs about twice the work for 44.1 to 48 kHz.
- **No code from soxr**, which is LGPL. It is only used for comparison.

## Conversions for Recension

| From | To | Stages |
|---|---|---|
| 44.1 kHz | 48 kHz | 160 filter rows |
| 96 or 88.2 kHz | half | one halving |
| 192 or 176.4 kHz | a quarter | two halvings |
