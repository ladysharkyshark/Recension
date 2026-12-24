# How sincope works

This guide grows with the crate. Sections 1 to 6 cover how a filter is designed, and 7 to 9 how it is used.

## 1. Samples describe a smooth curve

Digital audio is a list of numbers, but it stands for a smooth curve that passes through all of them. As long as the sound contains nothing above half the sample rate, exactly one such curve exists. That is the [sampling theorem](https://en.wikipedia.org/wiki/Nyquist%E2%80%93Shannon_sampling_theorem). Half the sample rate is called the Nyquist frequency: 22.05 kHz for CDs.

So changing the sample rate means working out the height of that curve at new positions.

## 2. Computing one output sample

![Input samples as dots, with the filter curve centred between two of them](figures/interpolation.svg)

Centre a special curve on the position you want. Multiply every input sample by the height of the curve at that spot, and add up the results. That sum is the output sample.

The special curve is [`sinc`](https://en.wikipedia.org/wiki/Sinc_function):

```math
\operatorname{sinc}(x) = \frac{\sin(\pi x)}{\pi x}
```

It is 1 at its centre and 0 at every other whole number. If the output lands exactly on an input sample, that sample is therefore returned unchanged. Anywhere in between, the neighbours all contribute.

In the code: `sinc` in [`math.rs`](../src/math.rs).

Read more: [Theory of ideal bandlimited interpolation](https://ccrma.stanford.edu/~jos/resample/Theory_Ideal_Bandlimited_Interpolation.html).

## 3. The curve is also a filter

![The music's spectrum, with a mirror image of it above 22.05 kHz](figures/images.svg)

Sampled audio contains mirror images of the music above the Nyquist frequency. You can't hear them at 44.1 kHz, because nothing above 22.05 kHz is played back. But 48 kHz audio reaches up to 24 kHz, so part of the first image would become real sound.

Going the other way has the opposite problem. 96 kHz audio can hold frequencies that 48 kHz can't, and those would fold down into the audible range. This is called [aliasing](https://en.wikipedia.org/wiki/Aliasing).

Both are solved by removing everything above some frequency. `sinc` already does that, and stretching it moves the frequency. With a bandwidth `b` between 0 and 1:

```math
h(t) = b \cdot \operatorname{sinc}(b\,t)
```

This keeps the lowest `b` of the band. The factor in front keeps the volume the same, because a curve that is stretched wider would otherwise add up to more.

In the code: `WindowedSinc::bandwidth` in [`filter.rs`](../src/filter.rs).

Read more: [Sinc filter](https://en.wikipedia.org/wiki/Sinc_filter).

## 4. Cutting it off: the window

`sinc` goes on forever, and we need it to stop. Chopping it off leaves a sharp edge that lets unwanted frequencies through. Multiplying it by a window fades it out instead.

![The ideal curve and a windowed one](figures/windowed-sinc.svg)

There are many windows to choose from:

![Hann, Blackman-Harris and Kaiser windows](figures/windows.svg)

sincope uses the Kaiser window by default, because it can be adjusted. Its parameter `β` sets how strongly unwanted frequencies are removed:

```math
w(t) = \frac{I_0\left(\beta\sqrt{1 - t^2}\right)}{I_0(\beta)}
```

`I₀` is a [modified Bessel function](https://en.wikipedia.org/wiki/Bessel_function). For our purposes, it is just a smooth function that grows quickly and is easy to compute.

In the code: [`window.rs`](../src/window.rs).

Read more: [Window function](https://en.wikipedia.org/wiki/Window_function) and [Kaiser window](https://ccrma.stanford.edu/~jos/sasp/Kaiser_Window.html).

## 5. How long does it have to be?

![Flat up to 20 kHz, then a steep fall, then below -125 dB](figures/response.svg)

No real filter switches from "keep" to "remove" at a single frequency. It needs a transition, and a narrower transition takes a longer filter. Kaiser worked out how long:

```math
N - 1 \approx \frac{A - 7.95}{2.285 \, \Delta\omega}
```

- `N` is the number of input samples used for each output sample.
- `A` is how much quieter the removed frequencies should be, in dB.
- `Δω` is the width of the transition, in radians per sample.

The work per output sample is proportional to `N`, so the transition decides the speed. The filter in the picture goes from 20 to 24.1 kHz. Ending at 22.05 kHz instead would halve the transition and double the work.

Why 24.1 kHz is enough for 44.1 to 48 kHz: the mirror image of a frequency `f` is at `44.1 - f`. Everything up to 20 kHz has its image at 24.1 kHz or above, so all of those are removed. Only frequencies between 20 and 22.05 kHz leave an image behind, and that image is above 22.05 kHz, where it can't be heard.

The two formulas are estimates, so sincope aims a little higher and [tests the finished filter](../tests/response.rs). Short filters are the furthest off, so they get an extra 3 dB. The length is rounded up to a whole sample, which also helps by several dB.

In the code: `Response::design` in [`filter.rs`](../src/filter.rs).

Read more: [SciPy's `kaiser_beta`](https://docs.scipy.org/doc/scipy/reference/generated/scipy.signal.kaiser_beta.html) and [windowed-sinc filters](https://dspguide.com/ch16/2.htm).

## 6. Doing it while compiling

Rust can run a `const fn` while it compiles, but `sin` and square roots aren't available there. Two tricks replace them:

- **Sine** uses its [Taylor series](https://en.wikipedia.org/wiki/Taylor_series), after moving the angle to within a quarter turn of zero, where the series is very accurate.
- **Bessel** also has a series, and it only contains even powers of its input. The square root in the Kaiser window is squared again straight away, so it never has to be computed:

```math
I_0(\sqrt{y}) = \sum_{k=0}^{\infty} \frac{(y/4)^k}{(k!)^2}
```

In the code: [`math.rs`](../src/math.rs).

## 7. The table: only the heights we need

![The filter curve with three sets of dots on it](figures/rows.svg)

The curve is smooth, but input samples are exactly one step apart. For any one output, only a handful of points on the curve matter. Shift the output a little, and they slide along to a different handful.

How many different shifts are there? Written in lowest terms, 48000 / 44100 is 160 / 147. Every 147 input samples become 160 output samples, and then everything repeats. So there are 160 different shifts, and the table has one row for each. No position is ever rounded.

Splitting a filter into rows like this is called a polyphase filter.

Each row is then divided by its own sum. The weights should add up to 1, so that a constant input stays constant, but rounding and the window leave them slightly off.

In the code: [`table.rs`](../src/table.rs).

Read more: [Polyphase decomposition](https://ccrma.stanford.edu/~jos/sasp/Polyphase_Decomposition.html), by Julius O. Smith.

## 8. Walking through the input

Each output is `147 / 160` of an input sample further along than the one before. The code keeps two whole numbers, the input sample and the row:

```text
row   += 147
start += row / 160     (whole samples to move on)
row    = row % 160     (what is left over)
```

A fraction like 0.91875 would be rounded slightly on every step, and long files would drift. Whole numbers don't.

In the code: `advance` in [`stage.rs`](../src/stage.rs).

## 9. Joining chunks

![Input samples in two chunks, with the filter covering the end of one and the start of the next](figures/chunks.svg)

Audio usually arrives in chunks. An output near the start of a chunk needs samples from the end of the previous one, so a stage remembers the last few.

An output near the *end* of a chunk needs samples that haven't arrived yet, so it has to wait for the next call. That is why the output lags behind slightly, and why `finish` is needed at the end.

In the code: `compute` and `remember` in [`stage.rs`](../src/stage.rs).

## 10. Halving the rate

![Filter weights where every second one is zero](figures/half-band.svg)

From 96 to 48 kHz, the ratio is 1 / 2, so there is only one row. Something else helps here. If the cutoff is exactly a quarter of the input's sample rate, the curve crosses zero at every second sample. Those samples can be skipped.

The other weights are the same on both sides. Two samples with the same weight can be added first and multiplied once:

```text
a * w + b * w = (a + b) * w
```

That leaves 27 multiplications per output instead of 102.

For this to work, the passband and stopband have to be equally far from the cutoff. Keeping everything up to 20 kHz means removing everything from 28 kHz. Whatever is between 24 and 28 kHz folds down to between 20 and 24 kHz, above what the filter promises to keep clean.

In the code: `HalfBand` in [`table.rs`](../src/table.rs) and `Halve` in [`stage.rs`](../src/stage.rs).

Read more: [Half-band filter](https://en.wikipedia.org/wiki/Half-band_filter), on Wikipedia.

## 11. Many at a time

A CPU can multiply 4 or 8 pairs of `f32` with one instruction. The loops are arranged so that LLVM can use that.

**Any ratio.** After 160 outputs, the rows start over, exactly 147 input samples further. So output 0, 160, 320 and so on all use row 0. The loop computes eight of those together, and loads each weight once instead of eight times:

```text
output    0 = row 0 · input[   0..]
output  160 = row 0 · input[ 147..]
output  320 = row 0 · input[ 294..]
...
output 1120 = row 0 · input[1029..]
```

**Halving.** All outputs use the same weights, so 64 neighbours are computed together. The input is first split into even and odd samples, because neighbours in memory are the quickest to load.

Both reorder additions. Floating-point results depend on the order, in the last bits, so compilers normally leave it alone. [`algebraic_add`](https://doc.rust-lang.org/std/primitive.f32.html#algebraic-operators) gives permission.

**Newer CPUs.** A program for any x86-64 CPU can only use instructions from 2003, with 4 numbers at a time. AVX2 has 8. The loops are compiled for both, and the crate picks one when it runs.

In the code: [`kernel.rs`](../src/kernel.rs).

## 12. A quarter of the rate, in two steps

From 192 to 48 kHz, it is cheaper to halve twice than to do it at once. The first filter can be very short, because the second one cleans up after it.

After the first step the rate is 96 kHz, and frequencies are mirrored around 48 kHz. To end up below 20 kHz, one has to start above 76 kHz. So the first filter keeps everything up to 20 kHz, removes everything from 76 kHz, and is free to do anything in between:

| | Keep up to | Remove from | Pairs of weights |
|---|---|---|---|
| 192 to 96 kHz | 20 kHz | 76 kHz | 8 |
| 96 to 48 kHz | 20 kHz | 28 kHz | 26 |

In the code: `first_response` in [`quality.rs`](../src/quality.rs) and `Chain` in [`stage.rs`](../src/stage.rs).

Read more: [Optimizing the half-band filters in multistage decimation and interpolation](https://www.dsprelated.com/showarticle/903.php), on DSPRelated.

## 13. Very steep filters, with frequencies instead of samples

`Full` has to go from keeping everything to removing everything within about 2 kHz. That takes a long filter: 362 weights from 96 to 48 kHz. Multiplying each output with all of them is slow, however well the loop is written.

A filter is much simpler for frequencies than for samples: keep this one, remove that one. That is one multiplication for each frequency, and the length of the filter doesn't matter. So `Spectral`:

1. turns a block of samples into the same number of frequencies
2. multiplies each frequency with the filter's gain
3. turns them back into samples

The [fast Fourier transform](https://en.wikipedia.org/wiki/Cooley%E2%80%93Tukey_FFT_algorithm) (FFT) does steps 1 and 3 quickly.

**Changing the rate** happens between the steps. A block covers the same time before and after, so a different rate just means a different number of samples:

| | Samples in | Samples out |
|---|---|---|
| 96 to 48 kHz | 2048 | 1024 |
| 44.1 to 48 kHz | 2352 | 2560 |

Going down, step 3 leaves out the highest frequencies. The filter has removed them already. Going up, it adds higher ones that are zero.

**Blocks have wrong ends.** An FFT treats a block as if it repeats forever, so near the start, the filter reaches around to the end. Those samples are dropped, and blocks overlap to make up for it:

![Three overlapping blocks, where only the middle parts are kept](figures/blocks.svg)

**Two blocks at once.** An FFT works with complex numbers, which have two parts. Audio only needs one, so the second part holds the next block. They never mix, because the filter is symmetric.

**How the FFT gets its speed.** It splits a long transform into many tiny ones, in several passes. Transforms of four are the best deal, because they need no multiplication except for joining them. So 2048 is 4 · 4 · 4 · 4 · 4 · 2. The lengths for 44.1 kHz also need other sizes: 2352 is 4 · 4 · 3 · 7 · 7, and 2560 is 4 · 4 · 4 · 4 · 2 · 5.

In the code: [`fft.rs`](../src/fft.rs), `Spectrum` in [`table.rs`](../src/table.rs) and `Spectral` in [`stage.rs`](../src/stage.rs).

Read more: [FFT convolution](https://www.dspguide.com/ch18/2.htm), from the DSP guide, [Overlap-save](https://en.wikipedia.org/wiki/Overlap%E2%80%93save_method), on Wikipedia, and [the Stockham FFT](http://wwwa.pikara.ne.jp/okojisan/otfft-en/stockham1.html).
