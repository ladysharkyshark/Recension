# sincope

Sample rate conversion for fixed ratios in pure Rust, with filters built at compile time.

```rust
let mut resampler = Resampler::<44_100, 48_000>::new();

let mut output = vec![0.0; resampler.output_len(input.len())];
let progress = resampler.process(&input, &mut output);
resampler.finish(&mut output[progress.written..]);
```

It has no dependencies, needs no operating system and is meant to be fast. It isn't published yet.

- `Resampler<44_100, 48_000, Full>` is cleaner above 20 kHz, and faster for these two rates. It needs more memory, and isn't meant for live audio
- `Channels` converts stereo and more
- `convert!` adds other rates and qualities:

```rust
convert! {
    /// For speech recognition.
    pub struct Speech: Full;

    48_000 => 8_000;
    32_000 => 16_000;
}

let mut resampler = Resampler::<32_000, 16_000, Speech>::new();
```

More about it:

- [How it works](docs/maths.md): the maths, with diagrams
- [Design](docs/design.md): the layers, and what was decided
- [Compared with the original](docs/from-dasp-fixed.md): what stayed and what changed from the interpolator this grew out of

## Speed

`Fast` and `Full` are both quicker than soxr with an equally steep filter, on both machines measured so far. See [the measurements](docs/from-dasp-fixed.md#speed-next-to-soxr).

## Benchmarks

```sh
cargo bench -p sincope
```

This compares with your previous run. To compare with another commit, as CI does for every pull request:

```sh
.github/scripts/compare-benchmarks.sh origin/master
```

## Features

- `std` (on by default): uses AVX2 if the CPU has it. Without it, the crate needs no standard library, and AVX2 is only used if you compile for it.

## Licence

Either [MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), whichever you prefer.
