# sincope

Fast audio resampling between fixed sample rates, in pure Rust. The filters are built when your program compiles.

```sh
cargo add sincope
```

```rust
use sincope::Resampler;

let input = vec![0.0_f32; 44_100];
let mut resampler = Resampler::<44_100, 48_000>::new();

let mut output = vec![0.0; resampler.output_len(input.len())];
let progress = resampler.process(&input, &mut output);
resampler.finish(&mut output[progress.written..]);
assert_eq!(output.len(), 48_000);
```

- **Clean.** Unwanted signals stay below -125 dB, and the level of what you keep changes by less than 0.0001 dB. Tests check both for every built-in conversion.
- **Fast.** One minute of mono audio from 44.1 to 48 kHz takes 5 ms on a laptop. See [Speed](#speed).
- **Small.** It has no dependencies, never allocates, and needs no operating system.

## Conversions

| From | To |
|---|---|
| 44.1, 88.2, 96, 176.4 or 192 kHz | 48 kHz |
| 48, 88.2 or 176.4 kHz | 44.1 kHz |
| 48 kHz | 16 kHz |

Others are a few lines with `convert!`:

```rust
use sincope::{Full, Resampler, convert};

convert! {
    /// For speech recognition.
    pub struct Speech: Full;

    48_000 => 8_000;
    32_000 => 16_000;
}

let mut resampler = Resampler::<32_000, 16_000, Speech>::new();
```

The rates have to be known when compiling, and their ratio has to be fairly simple. If yours are only known at run time, or change while playing, use something like [rubato](https://crates.io/crates/rubato) instead.

## Live audio

By default, the output lags up to 97 ms behind the input. In a file, that doesn't matter. For live audio, `LowLatency` brings it down to about 1 ms. In exchange, it is only clean up to 20 kHz, and has fewer conversions built in:

```rust
use sincope::{LowLatency, Resampler};

let mut resampler = Resampler::<44_100, 48_000, LowLatency>::new();
```

`Channels` converts stereo and more.

## Speed

This is the time for one minute of mono audio on one core of a Ryzen 7 7840HS. soxr is set to about the same steepness:

| | sincope | soxr 0.1.3 |
|---|---|---|
| 44.1 to 48 kHz | 5.3 ms | 16.3 ms |
| 96 to 48 kHz | 8.2 ms | 13.7 ms |

More in [the measurements](docs/from-dasp-fixed.md#speed-next-to-soxr).

### Why it can be faster than soxr

sincope solves a smaller problem. 44.1 to 48 kHz is exactly 147 to 160, so 2352 input samples last as long as 2560 output samples. sincope takes the FFT of one length, applies the filter, and goes back with the other length. That changes the rate and filters in one step.

soxr also has to handle ratios where no such pair of lengths exists. So it uses a more general route for 44.1 to 48 kHz: an FFT that doubles the rate, and then a polyphase filter. For 96 to 48 kHz, it only needs FFTs too, and the difference is smaller.

[soxr](https://sourceforge.net/projects/soxr/) can also do things that sincope can't:

- Convert between any two rates, chosen at run time, or changing while playing
- Work in `f64`, for more precision than `f32` can hold
- Use filters that aren't symmetric, such as minimum phase

## Features

- `std` (on by default): uses AVX2 if the CPU has it. Without it, the crate needs no standard library, and AVX2 is only used if you compile for it.

It needs Rust 1.98 or newer.

## How it works

- [The maths](docs/maths.md), with diagrams
- [Design](docs/design.md): the layers, and what was decided

## Benchmarks

`cargo bench -p sincope` compares with your previous run. In [the repository](https://github.com/ladysharkyshark/Recension), `.github/scripts/compare-benchmarks.sh origin/master` compares with another commit, as CI does for every pull request.

## Licence

Either [MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), whichever you prefer.
