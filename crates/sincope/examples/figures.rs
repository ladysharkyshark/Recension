//! Draws the diagrams in `docs/figures` from the crate's own functions, so they
//! can't drift away from the code.
//!
//! ```sh
//! cargo run -p sincope --example figures
//! ```

use sincope::{
    filter::{Response, WindowedSinc},
    window::Window,
};
use std::{f64::consts::PI, fmt::Write, fs, io, path::Path};

const INK: &str = "#191919";
const MUTED: &str = "#666666";
const GRID: &str = "#e4e4e4";
const BLUE: &str = "#257de0";
const ORANGE: &str = "#f47230";
const AQUA: &str = "#00b894";

/// 44.1 to 48 kHz, clean up to 20 kHz.
const RATE: f64 = 44_100.0;
const FILTER: WindowedSinc = Response {
    passband: 20_000.0,
    stopband: 24_100.0,
    attenuation: 125.0,
}
.design(RATE);

/// A chart. Data coordinates go in and SVG comes out.
struct Plot {
    svg: String,
    x: (f64, f64),
    y: (f64, f64),
}

impl Plot {
    const SIZE: (f64, f64) = (680.0, 330.0);
    const LEFT: f64 = 58.0;
    const RIGHT: f64 = 660.0;
    const TOP: f64 = 48.0;
    const BOTTOM: f64 = 280.0;

    /// `summary` is read out by screen readers.
    fn new(title: &str, summary: &str, x: (f64, f64), y: (f64, f64)) -> Self {
        let (width, height) = Self::SIZE;
        let mut plot = Self {
            svg: format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {width} {height}\" \
                 width=\"{width}\" style=\"max-width:100%;height:auto\" role=\"img\" \
                 aria-label=\"{summary}\" font-family=\"system-ui, sans-serif\" font-size=\"12\">\n\
                 <rect width=\"{width}\" height=\"{height}\" rx=\"8\" fill=\"#ffffff\"/>\n"
            ),
            x,
            y,
        };
        plot.raw_text(
            16.0,
            26.0,
            "start",
            INK,
            "font-size=\"14\" font-weight=\"600\"",
            title,
        );
        plot
    }

    fn px(&self, x: f64) -> f64 {
        Self::LEFT + (x - self.x.0) / (self.x.1 - self.x.0) * (Self::RIGHT - Self::LEFT)
    }

    fn py(&self, y: f64) -> f64 {
        Self::BOTTOM - (y - self.y.0) / (self.y.1 - self.y.0) * (Self::BOTTOM - Self::TOP)
    }

    fn raw_text(&mut self, x: f64, y: f64, anchor: &str, fill: &str, extra: &str, text: &str) {
        writeln!(
            self.svg,
            "<text x=\"{x:.1}\" y=\"{y:.1}\" text-anchor=\"{anchor}\" fill=\"{fill}\" {extra}>{text}</text>"
        )
        .unwrap();
    }

    fn raw_line(&mut self, a: (f64, f64), b: (f64, f64), color: &str, extra: &str) {
        writeln!(
            self.svg,
            "<line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"{color}\" {extra}/>",
            a.0, a.1, b.0, b.1
        )
        .unwrap();
    }

    fn x_axis(&mut self, ticks: &[(f64, &str)], label: &str) {
        for (x, text) in ticks {
            let x = self.px(*x);
            self.raw_text(x, Self::BOTTOM + 18.0, "middle", MUTED, "", text);
        }
        let middle = f64::midpoint(Self::LEFT, Self::RIGHT);
        self.raw_text(middle, Self::BOTTOM + 38.0, "middle", MUTED, "", label);
    }

    fn y_axis(&mut self, ticks: &[(f64, &str)]) {
        for (y, text) in ticks {
            let y = self.py(*y);
            self.raw_line((Self::LEFT, y), (Self::RIGHT, y), GRID, "");
            self.raw_text(Self::LEFT - 8.0, y + 4.0, "end", MUTED, "", text);
        }
    }

    /// A shaded range on the x axis with a label at the top.
    fn band(&mut self, from: f64, to: f64, fill: &str, label: &str) {
        let (from, to) = (self.px(from), self.px(to));
        writeln!(
            self.svg,
            "<rect x=\"{from:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" fill=\"{fill}\"/>",
            Self::TOP,
            to - from,
            Self::BOTTOM - Self::TOP
        )
        .unwrap();
        self.raw_text(
            f64::midpoint(from, to),
            Self::TOP - 6.0,
            "middle",
            MUTED,
            "",
            label,
        );
    }

    fn curve(&mut self, color: &str, dashed: bool, f: impl Fn(f64) -> f64) {
        const STEPS: u32 = 600;
        let mut path = String::new();
        for i in 0..=STEPS {
            let x = self.x.0 + (self.x.1 - self.x.0) * f64::from(i) / f64::from(STEPS);
            let y = f(x).clamp(self.y.0, self.y.1);
            let command = if i == 0 { 'M' } else { 'L' };
            write!(path, "{command}{:.1} {:.1}", self.px(x), self.py(y)).unwrap();
        }
        let dash = if dashed {
            " stroke-dasharray=\"5 4\""
        } else {
            ""
        };
        writeln!(
            self.svg,
            "<path d=\"{path}\" fill=\"none\" stroke=\"{color}\" stroke-width=\"2\" \
             stroke-linejoin=\"round\"{dash}/>"
        )
        .unwrap();
    }

    /// A vertical line from zero with a dot on top.
    fn stem(&mut self, x: f64, y: f64, color: &str) {
        let (px, py, zero) = (self.px(x), self.py(y), self.py(0.0));
        self.raw_line((px, zero), (px, py), color, "stroke-width=\"2\"");
        writeln!(
            self.svg,
            "<circle cx=\"{px:.1}\" cy=\"{py:.1}\" r=\"4.5\" fill=\"{color}\" stroke=\"#ffffff\" stroke-width=\"1.5\"/>"
        )
        .unwrap();
    }

    fn dot(&mut self, x: f64, y: f64, color: &str) {
        let (x, y) = (self.px(x), self.py(y));
        writeln!(
            self.svg,
            "<circle cx=\"{x:.1}\" cy=\"{y:.1}\" r=\"4.5\" fill=\"{color}\" stroke=\"#ffffff\" stroke-width=\"1.5\"/>"
        )
        .unwrap();
    }

    fn marker(&mut self, x: f64, label: &str) {
        let x = self.px(x);
        self.raw_line(
            (x, Self::TOP),
            (x, Self::BOTTOM),
            MUTED,
            "stroke-dasharray=\"3 3\"",
        );
        self.raw_text(x + 6.0, Self::TOP + 12.0, "start", INK, "", label);
    }

    /// Entries from left to right, on the title's line.
    fn legend(&mut self, entries: &[(&str, &str, bool)]) {
        const SWATCH: f64 = 24.0;
        const GAP: f64 = 16.0;
        // SVG can't measure text, so go by the usual width of a letter.
        #[expect(clippy::cast_precision_loss, reason = "labels are short")]
        let width = |name: &str| name.chars().count() as f64 * 6.6;

        let total: f64 = entries
            .iter()
            .map(|(_, name, _)| SWATCH + width(name) + GAP)
            .sum();
        let mut x = Self::RIGHT - total + GAP;
        for (color, name, dashed) in entries {
            let dash = if *dashed {
                "stroke-width=\"2\" stroke-dasharray=\"5 4\""
            } else {
                "stroke-width=\"2\""
            };
            self.raw_line((x, 22.0), (x + SWATCH - 6.0, 22.0), color, dash);
            self.raw_text(x + SWATCH, 26.0, "start", INK, "", name);
            x += SWATCH + width(name) + GAP;
        }
    }

    fn save(mut self, name: &str) -> io::Result<()> {
        self.svg.push_str("</svg>\n");
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/figures");
        fs::create_dir_all(&folder)?;
        fs::write(folder.join(name), self.svg)
    }
}

const FRACTIONS: [(f64, &str); 3] = [(0.0, "0"), (0.5, "0.5"), (1.0, "1")];

fn windows() -> io::Result<()> {
    let mut plot = Plot::new(
        "Three windows",
        "Three bell-shaped curves, all 1 in the centre and near 0 at the ends. Hann is the widest and Kaiser the narrowest.",
        (-1.0, 1.0),
        (0.0, 1.05),
    );
    plot.y_axis(&FRACTIONS);
    plot.x_axis(
        &[(-1.0, "-1"), (0.0, "0"), (1.0, "1")],
        "position in the filter (t)",
    );
    plot.legend(&[
        (BLUE, "Hann", false),
        (ORANGE, "Blackman-Harris", false),
        (AQUA, "Kaiser, 125 dB", false),
    ]);
    plot.curve(BLUE, false, |t| Window::Hann.weight(t));
    plot.curve(ORANGE, false, |t| Window::BlackmanHarris.weight(t));
    plot.curve(AQUA, false, |t| Window::kaiser(125.0).weight(t));
    plot.save("windows.svg")
}

/// Shorter than a real filter, so that the fading is visible.
fn windowed_sinc() -> io::Result<()> {
    let filter = WindowedSinc {
        bandwidth: 1.0,
        half_width: 8.0,
        window: Window::kaiser(60.0),
    };
    let ideal = WindowedSinc {
        half_width: f64::INFINITY,
        window: Window::Rectangular,
        ..filter
    };
    let mut plot = Plot::new(
        "The ideal curve, and a windowed one (shortened)",
        "A tall central peak with ripples to each side. The ideal curve ripples on forever, while the windowed one fades to nothing 8 samples from the centre.",
        (-12.0, 12.0),
        (-0.3, 1.05),
    );
    plot.y_axis(&[(0.0, "0"), (0.5, "0.5"), (1.0, "1")]);
    plot.x_axis(
        &[
            (-12.0, "-12"),
            (-8.0, "-8"),
            (-4.0, "-4"),
            (0.0, "0"),
            (4.0, "4"),
            (8.0, "8"),
            (12.0, "12"),
        ],
        "distance from the centre (input samples)",
    );
    plot.legend(&[(ORANGE, "ideal", true), (BLUE, "windowed", false)]);
    plot.curve(ORANGE, true, |t| ideal.at(t));
    plot.curve(BLUE, false, |t| filter.at(t));
    plot.save("windowed-sinc.svg")
}

/// The filter's effect on `frequency`, in dB.
fn level(filter: &WindowedSinc, frequency: f64) -> f64 {
    const DETAIL: u32 = 64;
    let end = i32::try_from(filter.reach()).unwrap() * DETAIL.cast_signed();
    let sum: f64 = (-end..=end)
        .map(|i| {
            let t = f64::from(i) / f64::from(DETAIL);
            filter.at(t) * (2.0 * PI * frequency / RATE * t).cos()
        })
        .sum();
    20.0 * (sum.abs() / f64::from(DETAIL)).max(1e-12).log10()
}

fn response() -> io::Result<()> {
    let mut plot = Plot::new(
        "What the filter does to each frequency",
        "Flat at 0 dB up to 20 kHz, then a steep fall, then below -125 dB from 24.1 kHz up.",
        (0.0, 48.0),
        (-160.0, 10.0),
    );
    plot.band(0.0, 20.0, "#eef5fd", "kept");
    plot.band(20.0, 24.1, "#f1f1f1", "transition");
    plot.band(24.1, 48.0, "#fdf1ea", "removed");
    plot.y_axis(&[
        (0.0, "0 dB"),
        (-40.0, "-40"),
        (-80.0, "-80"),
        (-125.0, "-125"),
        (-160.0, "-160"),
    ]);
    plot.x_axis(
        &[
            (0.0, "0"),
            (10.0, "10"),
            (20.0, "20"),
            (24.1, "24.1"),
            (30.0, "30"),
            (40.0, "40"),
        ],
        "frequency (kHz)",
    );
    plot.curve(BLUE, false, |khz| level(&FILTER, khz * 1000.0));
    plot.save("response.svg")
}

/// One output sample being computed, with a short filter so it stays readable.
fn interpolation() -> io::Result<()> {
    const AT: f64 = 0.35;
    let filter = WindowedSinc {
        bandwidth: 1.0,
        half_width: 6.0,
        window: Window::kaiser(60.0),
    };
    let mut plot = Plot::new(
        "Computing one output sample",
        "Input samples as dots, with the filter curve centred on a point between two of them.",
        (-7.0, 7.5),
        (-0.8, 1.2),
    );
    plot.y_axis(&[(0.0, "0"), (1.0, "1")]);
    plot.x_axis(
        &[
            (-6.0, "-6"),
            (-3.0, "-3"),
            (0.0, "0"),
            (3.0, "3"),
            (6.0, "6"),
        ],
        "position (input samples)",
    );
    plot.legend(&[
        (ORANGE, "input samples", false),
        (BLUE, "filter curve", false),
    ]);
    for i in -7..=7 {
        let x = f64::from(i);
        plot.stem(x, 0.55 * (x * 0.9).sin() + 0.15 * (x * 2.1).cos(), ORANGE);
    }
    plot.curve(BLUE, false, |x| filter.at(x - AT));
    plot.marker(AT, "the output goes here");
    plot.save("interpolation.svg")
}

/// Where three rows of the table sit on the curve.
fn rows() -> io::Result<()> {
    let filter = WindowedSinc {
        bandwidth: 1.0,
        half_width: 5.0,
        window: Window::kaiser(60.0),
    };
    let mut plot = Plot::new(
        "One curve, a different row for each position",
        "The filter curve with three sets of dots on it. Each set is one sample apart, and each is shifted a bit further along.",
        (-5.0, 5.0),
        (-0.3, 1.05),
    );
    plot.y_axis(&[(0.0, "0"), (0.5, "0.5"), (1.0, "1")]);
    plot.x_axis(
        &[
            (-4.0, "-4"),
            (-2.0, "-2"),
            (0.0, "0"),
            (2.0, "2"),
            (4.0, "4"),
        ],
        "distance from the output (input samples)",
    );
    plot.legend(&[
        (BLUE, "row 0", false),
        (ORANGE, "row 40", false),
        (AQUA, "row 80", false),
    ]);
    plot.curve(MUTED, false, |t| filter.at(t));
    for (color, fraction) in [(BLUE, 0.0), (ORANGE, 0.25), (AQUA, 0.5)] {
        for tap in -4..=5 {
            let t = f64::from(tap) - fraction;
            plot.dot(t, filter.at(t), color);
        }
    }
    plot.save("rows.svg")
}

/// A sketch of how a stage joins two chunks.
fn chunks() -> io::Result<()> {
    const CELL: f64 = 36.0;
    let mut plot = Plot::new(
        "An output near the start of a chunk",
        "A row of input samples in two chunks. The filter covers the last three samples of the previous chunk and the first five of the new one.",
        (0.0, 1.0),
        (0.0, 1.0),
    );
    for i in 0..16_u32 {
        let x = 52.0 + f64::from(i) * CELL;
        let (fill, stroke) = match i {
            0..=2 => ("#f1f1f1", MUTED),
            3..=5 => ("#fdf1ea", ORANGE),
            _ => ("#eef5fd", BLUE),
        };
        writeln!(
            plot.svg,
            "<rect x=\"{x:.1}\" y=\"130\" width=\"{:.1}\" height=\"32\" rx=\"4\" fill=\"{fill}\" stroke=\"{stroke}\"/>",
            CELL - 4.0
        )
        .unwrap();
    }
    let at = |cell: f64| 50.0 + cell * CELL;
    let mut span = |from: f64, to: f64, y: f64, label: &str, below: bool| {
        let (from, to) = (at(from) + 2.0, at(to) - 2.0);
        let tick = if below { -6.0 } else { 6.0 };
        plot.raw_line((from, y), (to, y), INK, "");
        plot.raw_line((from, y), (from, y + tick), INK, "");
        plot.raw_line((to, y), (to, y + tick), INK, "");
        let text = if below { y + 18.0 } else { y - 8.0 };
        plot.raw_text(f64::midpoint(from, to), text, "middle", INK, "", label);
    };
    span(3.0, 11.0, 114.0, "samples for this output", false);
    span(0.0, 6.0, 176.0, "previous chunk", true);
    span(6.0, 16.0, 176.0, "new chunk", true);
    plot.raw_text(
        at(3.0) + 2.0,
        232.0,
        "start",
        MUTED,
        "",
        "The orange samples come from the stage's memory.",
    );
    plot.save("chunks.svg")
}

/// A schematic: the shape of the music is made up.
fn images() -> io::Result<()> {
    let music = |khz: f64| {
        if khz <= 21.0 {
            0.85 - 0.6 * (khz / 21.0).powi(2)
        } else {
            0.0
        }
    };
    let mut plot = Plot::new(
        "Why a filter is needed (sketch)",
        "The music sits between 0 and 21 kHz. A mirror image of it sits between 23.1 and 44.1 kHz, and part of that is below the new limit of 24 kHz.",
        (0.0, 44.1),
        (0.0, 1.0),
    );
    plot.y_axis(&[(0.0, "")]);
    plot.x_axis(
        &[
            (0.0, "0"),
            (10.0, "10"),
            (22.05, "22.05"),
            (30.0, "30"),
            (44.1, "44.1"),
        ],
        "frequency (kHz)",
    );
    plot.legend(&[(BLUE, "music", false), (ORANGE, "mirror image", true)]);
    plot.curve(BLUE, false, music);
    plot.curve(ORANGE, true, |khz| music(44.1 - khz));
    plot.marker(24.0, "48 kHz audio can hold up to here");
    plot.save("images.svg")
}

/// The window as the original interpolator computed it, against the fixed one.
fn original_window() -> io::Result<()> {
    let original = |t: f64| {
        // `new_ext` passed π·t/DEPTH to a function that multiplied by π itself.
        let t = PI * t;
        0.35875
            + 0.48829 * (PI * t).cos()
            + 0.14128 * (2.0 * PI * t).cos()
            + 0.01168 * (3.0 * PI * t).cos()
    };
    let mut plot = Plot::new(
        "The same window, before and after",
        "The original curve falls to zero and rises again, three humps in total. The fixed one has a single hump.",
        (-1.0, 1.0),
        (0.0, 1.05),
    );
    plot.y_axis(&FRACTIONS);
    plot.x_axis(
        &[(-1.0, "-1"), (0.0, "0"), (1.0, "1")],
        "position in the filter (t)",
    );
    plot.legend(&[(ORANGE, "dasp-fixed", true), (BLUE, "sincope", false)]);
    plot.curve(ORANGE, true, original);
    plot.curve(BLUE, false, |t| Window::BlackmanHarris.weight(t));
    plot.save("original-window.svg")
}

/// Two blocks of samples for the FFT, and which results are kept.
fn blocks() -> io::Result<()> {
    let mut plot = Plot::new(
        "Every block overlaps the next one",
        "Three overlapping blocks of input. The start and end of each block are wrong and dropped. The middles that are kept join up exactly.",
        (0.0, 1.0),
        (0.0, 1.0),
    );
    const EDGE: f64 = 45.0;
    const KEPT: f64 = 160.0;
    for (i, name) in ["block 1", "block 2", "block 3"].iter().enumerate() {
        let i = i as f64;
        let (x, y) = (20.0 + i * KEPT, 62.0 + i * 62.0);
        for (from, width, fill, stroke, label) in [
            (x, EDGE, "#f1f1f1", MUTED, "drop"),
            (x + EDGE, KEPT, "#eef5fd", BLUE, "keep"),
            (x + EDGE + KEPT, EDGE, "#f1f1f1", MUTED, "drop"),
        ] {
            writeln!(
                plot.svg,
                "<rect x=\"{from:.1}\" y=\"{y:.1}\" width=\"{width:.1}\" height=\"36\" fill=\"{fill}\" stroke=\"{stroke}\"/>"
            )
            .unwrap();
            plot.raw_text(from + width / 2.0, y + 22.0, "middle", INK, "", label);
        }
        plot.raw_text(
            x + 2.0 * EDGE + KEPT + 8.0,
            y + 22.0,
            "start",
            MUTED,
            "",
            name,
        );
    }
    plot.raw_text(
        20.0 + EDGE,
        270.0,
        "start",
        MUTED,
        "",
        "The parts to keep follow each other without a gap.",
    );
    plot.save("blocks.svg")
}

/// The filter that halves the rate, where every second weight is zero.
fn half_band() -> io::Result<()> {
    let filter = WindowedSinc {
        bandwidth: 0.5,
        half_width: 10.0,
        window: Window::kaiser(60.0),
    };
    let mut plot = Plot::new(
        "Halving the rate: every second weight is zero",
        "The filter curve with a dot at each input sample. All dots at even distances are zero, except the centre, which is one half. The others come in equal pairs.",
        (-10.0, 10.0),
        (-0.15, 0.55),
    );
    plot.y_axis(&[(0.0, "0"), (0.25, "0.25"), (0.5, "0.5")]);
    plot.x_axis(
        &[
            (-9.0, "-9"),
            (-5.0, "-5"),
            (-1.0, "-1"),
            (1.0, "1"),
            (5.0, "5"),
            (9.0, "9"),
        ],
        "distance from the output (input samples)",
    );
    plot.legend(&[
        (BLUE, "pairs", false),
        (ORANGE, "centre", false),
        (MUTED, "zero, skipped", false),
    ]);
    plot.curve(GRID, false, |t| filter.at(t));
    for tap in -9..=9 {
        let t = f64::from(tap);
        match tap {
            0 => plot.stem(t, filter.at(t), ORANGE),
            _ if tap % 2 == 0 => plot.dot(t, 0.0, MUTED),
            _ => plot.stem(t, filter.at(t), BLUE),
        }
    }
    plot.save("half-band.svg")
}

fn main() -> io::Result<()> {
    windows()?;
    windowed_sinc()?;
    response()?;
    interpolation()?;
    images()?;
    rows()?;
    half_band()?;
    blocks()?;
    chunks()?;
    original_window()
}
