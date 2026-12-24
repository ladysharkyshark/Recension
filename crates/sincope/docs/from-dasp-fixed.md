# Compared with the original

sincope grew out of the sinc interpolator in `dasp-fixed` (`interpolate/sinc/simd.rs`). This page tracks what stayed and what changed, one layer at a time.

## Filter design

### The same

| Idea | Original | sincope |
|---|---|---|
| The curve | `bandwidth * a.sin() / a` | `bandwidth * sinc(bandwidth * t)`, the same formula |
| Fading it out | `sinc * weight` | the same |
| Window range | -1 to 1, with 0 in the centre | the same |
| Hann and Blackman-Harris | | the same coefficients |
| Distance to each end | `DEPTH` | `half_width` |

### Different

**The window gets the right input.** The original computed `π·t / DEPTH` and passed it to a function that multiplied by π again. The window faded out and came back twice:

![Three humps before, one after](figures/original-window.svg)

This was the biggest cause of the lost treble: a 20 kHz tone came out 2.9 dB too quiet. A test now checks that every window only ever fades from the centre out.

**You say what you want, and get the length.** The original always used 64 samples to each side. `Response` takes the frequencies to keep and remove, and works out the rest. For 44.1 to 48 kHz, 46 samples to each side are enough. Downsampling gets the longer filters it needs automatically.

**The Kaiser window is new.** Blackman-Harris always gives the same attenuation. Kaiser can be set to exactly what is needed, so the filter is no longer than it has to be.

**Windows are an enum, not a trait.** On stable Rust, trait methods can't be called while compiling, and the tables are built then.

**No standard library.** Sine and Bessel functions are written out as `const fn`.

## The table

### The same

| Idea | Original | sincope |
|---|---|---|
| Work out the weights in advance | `bank` | `Table` |
| One row per position between two samples | `num_phases` | `ROWS` |
| Row length as a const generic | `WINDOW_SIZE` | `TAPS` |

### Different

**160 exact rows instead of 1024 rounded ones.** The original picked the nearest of 1024 positions, which is never quite right for 44.1 to 48 kHz. That rounding was the biggest source of noise at most frequencies. The ratio only ever needs 160, so now every position is exact. The table shrinks from 1 MB to 59 KB, which also fits in the CPU's cache.

**Every row adds up to 1.** The original's rows were slightly off, each by a different amount.

**It holds `f32` and is built while compiling.** The original built a `Vec<f64>` every time one was created.

## Converting

### The same

| Idea | Original | sincope |
|---|---|---|
| Multiply a stretch of input with a row, and add it up | `simd_dot_product` | `dot`, and `block` for eight at once |
| Silence before the start and after the end | | the same |

### Different

**Chunks join up.** The original kept its position between calls to `process`, but not the samples, so every chunk started with silence next to it. A stage remembers them. A test cuts the same input up at random 200 times and expects the same output.

**The position is two whole numbers** instead of an `f64` that is added to for every sample, so it can't drift.

**No SIMD code.** The original used `std::simd`. These are plain loops, and `algebraic_add` allows LLVM to vectorize them. In measurements, they were faster than the same thing written with `std::simd`.

**Eight outputs at once.** The original computed one output at a time and vectorized within it, adding up the lanes at the end. `block` computes eight outputs that share a row, so there is nothing to add up and each weight is loaded once.

**Halving has its own loop.** It skips the weights that are zero.

**Long filters use an FFT.** The original always multiplied samples with weights. For `Full`, sincope works with frequencies instead, which makes it two to three times faster.

**It finds out what the CPU can do.** The original was compiled for one kind of CPU. sincope uses AVX2 if it is there.

**One channel at a time.** The original took all channels together and returned them interleaved. A stage handles one, which keeps it simple. `Channels` is a layer on top that does what the original did.

**The rates are part of the type.** The original took the ratio as an `f64` when created. `Resampler<44_100, 48_000>` knows it while compiling, and picks the fastest stages for it.

### The result

44.1 to 48 kHz, using tones up to 20 kHz:

| | Original | sincope |
|---|---|---|
| Largest change in level | -2.9 dB | under 0.0001 dB |
| Unwanted signal at 1 kHz | -88 dB | -141 dB |
| Unwanted signal at 20 kHz | -48 dB | -128 dB |

## Speed, next to soxr

soxr's HQ setting uses a steeper filter than `LowLatency` does. Steeper means longer, so comparing the two directly isn't fair. This compares them with about the same filter edges. It is the time for one minute of mono audio on one core, with soxr 0.1.3.

On a laptop with a Ryzen 7 7840HS:

| | sincope | soxr |
|---|---|---|
| 44.1 to 48 kHz, `LowLatency` | 8.1 ms | 15.5 ms |
| 44.1 to 48 kHz, `Full` | 5.3 ms | 16.3 ms |
| 96 to 48 kHz, `LowLatency` | 4.2 ms | 13.7 ms |
| 96 to 48 kHz, `Full` | 8.2 ms | 13.7 ms |

On a cloud server (Xeon), also without AVX2:

| | sincope | sincope without AVX2 | soxr |
|---|---|---|---|
| 44.1 to 48 kHz, `LowLatency` | 16 ms | 25 ms | 33 ms |
| 44.1 to 48 kHz, `Full` | 12 ms | 18 ms | 32 ms |
| 96 to 48 kHz, `LowLatency` | 9 ms | 16 ms | 29 ms |
| 96 to 48 kHz, `Full` | 17 ms | 21 ms | 27 ms |

- **`LowLatency`** is clean up to 20 kHz. Up to there, both are equally clean. Above it, unwanted signals get through.
- **`Full`** is about as steep as soxr HQ, and also keeps the range above 20 kHz clean. From 44.1 to 48 kHz, its FFT is even faster than `LowLatency`.
- soxr's 32-bit code uses SSE, which handles 4 numbers at a time, like sincope without AVX2. So the last two columns compare the two without the help of newer instructions.
