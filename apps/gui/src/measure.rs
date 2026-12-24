//! Scrolls through the albums, prints how much work that was, and quits.
//!
//! `scripts/measure-gui.sh` runs this and turns the numbers into a table.

use std::collections::HashMap;
use std::fs;
use std::time::{Duration, Instant};

use gpui_kit::{Context, Pixels, Window, point, px};

use crate::main_window::MainWindow;

/// Pixels per frame. The first is like turning a mouse wheel quickly, and the
/// second like dragging the scrollbar.
const SPEEDS: [Pixels; 2] = [px(40.), px(1000.)];

/// How many frames to look at for each speed.
const FRAMES: usize = 600;

/// When a frame began.
struct Frame {
    at: Instant,
    /// How long the window's thread had been working until then. Unlike the
    /// time between frames, this doesn't depend on the screen.
    worked: Duration,
}

/// Starts as soon as there are albums.
pub fn start(window: &mut Window, cx: &mut Context<MainWindow>) {
    // Leaves some time for starting up.
    let wait = cx.background_executor().timer(Duration::from_secs(3));
    cx.spawn_in(window, async move |this, cx| {
        wait.await;
        let _ = this.update_in(cx, |_, window, cx| {
            println!("start_mb {}", memory("VmRSS:"));
            next(0, None, Vec::with_capacity(FRAMES), window, cx);
        });
    })
    .detach();
}

/// Waits for a frame and scrolls on. `usual` is how long frames took at the
/// first speed.
fn next(
    speed: usize,
    usual: Option<f64>,
    mut frames: Vec<Frame>,
    window: &mut Window,
    cx: &mut Context<MainWindow>,
) {
    cx.on_next_frame(window, move |this, window, cx| {
        frames.push(Frame {
            at: Instant::now(),
            worked: worked(),
        });
        let state = this.shelf.scroll.0.borrow().base_handle.clone();
        let end = state.max_offset().y;
        let distance = SPEEDS[speed] * frames.len() as f32;
        // Goes back to the start after the end.
        let target = px(f32::from(distance) % f32::from(end).max(1.));
        state.set_offset(point(px(0.), -target));
        this.content.update(cx, |_, cx| cx.notify());
        if frames.len() < FRAMES {
            next(speed, usual, frames, window, cx);
            return;
        }
        let usual = report(SPEEDS[speed], usual, &frames);
        if speed + 1 < SPEEDS.len() {
            let frames = Vec::with_capacity(FRAMES);
            next(speed + 1, Some(usual), frames, window, cx);
        } else {
            let size = window.viewport_size();
            println!("end_mb {}", memory("VmRSS:"));
            println!("peak_mb {}", memory("VmHWM:"));
            println!("graphics_mb {}", graphics_memory());
            println!(
                "window {}x{}@{}",
                f32::from(size.width),
                f32::from(size.height),
                window.scale_factor()
            );
            cx.quit();
        }
    });
}

/// Prints one line for a speed, and returns how long its frames usually took.
///
/// The times are in milliseconds: the usual one, the one that 1 in 100 exceeds,
/// and the longest. A frame is late if it took more than 1.5 times as long as
/// `usual`, so that it missed a refresh of the screen.
fn report(speed: Pixels, usual: Option<f64>, frames: &[Frame]) -> f64 {
    let sorted = |duration: fn(&Frame, &Frame) -> Duration| {
        let pairs = frames.windows(2);
        let mut times: Vec<_> = pairs
            .map(|pair| duration(&pair[0], &pair[1]).as_secs_f64() * 1000.)
            .collect();
        times.sort_unstable_by(f64::total_cmp);
        times
    };
    let numbers = |times: &[f64]| {
        let at = |part: f64| times[((times.len() - 1) as f64 * part) as usize];
        format!("{:.2} {:.2} {:.2}", at(0.5), at(0.99), at(1.))
    };
    let times = sorted(|a, b| b.at - a.at);
    let work = sorted(|a, b| b.worked - a.worked);
    let usual = usual.unwrap_or(times[times.len() / 2]);
    let late = times.iter().filter(|&&time| time > usual * 1.5).count();
    println!(
        "speed {} {} {late} {}",
        f32::from(speed),
        numbers(&times),
        numbers(&work)
    );
    usual
}

/// How long this thread has been running on a processor.
fn worked() -> Duration {
    let stat = fs::read_to_string("/proc/thread-self/schedstat").unwrap_or_default();
    let nanoseconds = stat.split(' ').next().and_then(|text| text.parse().ok());
    Duration::from_nanos(nanoseconds.unwrap_or_default())
}

/// How many megabytes this process uses, by one of the kernel's numbers.
fn memory(name: &str) -> usize {
    let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = status.lines().find_map(|line| line.strip_prefix(name));
    let number = line.and_then(|line| line.split_whitespace().next());
    number
        .and_then(|text| text.parse::<usize>().ok())
        .unwrap_or_default()
        / 1024
}

/// How many megabytes of graphics memory this process uses, if the driver
/// tells.
fn graphics_memory() -> usize {
    let mut clients = HashMap::new();
    for entry in fs::read_dir("/proc/self/fdinfo")
        .into_iter()
        .flatten()
        .flatten()
    {
        let info = fs::read_to_string(entry.path()).unwrap_or_default();
        let fields: Vec<_> = info
            .lines()
            .filter_map(|line| line.split_once(':'))
            .collect();
        // Several files can belong to the same client, with the same numbers.
        let Some((_, client)) = fields.iter().find(|(name, _)| *name == "drm-client-id") else {
            continue;
        };
        let used = fields
            .iter()
            .filter(|(name, _)| name.starts_with("drm-memory-"));
        let kilobytes =
            used.filter_map(|(_, value)| value.trim().strip_suffix(" KiB")?.parse::<usize>().ok());
        clients.insert(client.trim().to_owned(), kilobytes.sum::<usize>());
    }
    clients.values().sum::<usize>() / 1024
}
