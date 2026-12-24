//! Scrolls through the albums and prints how smooth that was.

use std::time::{Duration, Instant};

use gpui_kit::{Context, Pixels, Window, point, px};

use crate::main_window::MainWindow;

/// Pixels per frame. The first is like turning a mouse wheel quickly, and the
/// second like dragging the scrollbar.
const SPEEDS: [Pixels; 2] = [px(40.), px(1000.)];

/// How many frames to look at for each speed.
const FRAMES: usize = 600;

/// Starts as soon as there are albums.
pub fn start(window: &mut Window, cx: &mut Context<MainWindow>) {
    // Leaves some time for starting up.
    let wait = cx.background_executor().timer(Duration::from_secs(3));
    cx.spawn_in(window, async move |this, cx| {
        wait.await;
        let _ = this.update_in(cx, |_, window, cx| {
            next(0, Vec::with_capacity(FRAMES), window, cx);
        });
    })
    .detach();
}

fn next(speed: usize, mut frames: Vec<Instant>, window: &mut Window, cx: &mut Context<MainWindow>) {
    cx.on_next_frame(window, move |this, window, cx| {
        frames.push(Instant::now());
        let state = this.shelf.scroll.0.borrow().base_handle.clone();
        let end = state.max_offset().y;
        let distance = SPEEDS[speed] * frames.len() as f32;
        // Goes back to the start after the end.
        let target = px(f32::from(distance) % f32::from(end).max(1.));
        state.set_offset(point(px(0.), -target));
        cx.notify();
        if frames.len() < FRAMES {
            next(speed, frames, window, cx);
            return;
        }
        report(SPEEDS[speed], &frames);
        if speed + 1 < SPEEDS.len() {
            next(speed + 1, Vec::with_capacity(FRAMES), window, cx);
        } else {
            cx.quit();
        }
    });
}

fn report(speed: Pixels, frames: &[Instant]) {
    let mut times: Vec<_> = frames
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).as_secs_f64() * 1000.)
        .collect();
    times.sort_unstable_by(f64::total_cmp);
    let at = |part: f64| times[((times.len() - 1) as f64 * part) as usize];
    let usual = at(0.5);
    let late = times.iter().filter(|&&time| time > usual * 1.5).count();
    println!(
        "{speed} per frame: usually {usual:.2} ms, 95% within {:.2}, 99% within {:.2}, \
         at most {:.2}. {late} of {} were late.",
        at(0.95),
        at(0.99),
        at(1.),
        times.len()
    );
}
