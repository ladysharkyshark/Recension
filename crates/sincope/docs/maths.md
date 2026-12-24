# How sincope works

This guide grows with the crate. For now it covers how a filter is designed. Running one comes next.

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

The two formulas are estimates, so sincope aims a little higher and [tests the finished filter](../tests/response.rs).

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
