# sincope

Sample rate conversion for fixed ratios in pure Rust, with filters built at compile time.

It has no dependencies, needs no operating system and is meant to be fast. It can convert audio already, but the friendly interface is still missing.

- [How it works](docs/maths.md): the maths, with diagrams
- [Design](docs/design.md): the layers, and what was decided
- [Compared with the original](docs/from-dasp-fixed.md): what stayed and what changed from the interpolator this grew out of

## Speed

With a filter that is clean up to 20 kHz, sincope is faster than soxr. With one as steep as soxr's HQ setting, it is as fast from 44.1 to 48 kHz, and slower from 96 to 48 kHz. See [the measurements](docs/from-dasp-fixed.md#speed-next-to-soxr).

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
