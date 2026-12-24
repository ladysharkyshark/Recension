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

## Still to come

- The table of filter rows: 160 exact positions instead of 1024 rounded ones
- Remembering samples between chunks
- The fast loops
