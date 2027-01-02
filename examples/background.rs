//! `Cx::waker` and `View::woken`: a background thread sends its results over a channel and wakes the UI
//! thread, which takes them in even while the window is minimized or covered.
//!
//!     cargo run --example background    # minimize it for a while: the count is up to date on return
use std::{
    sync::mpsc::{Receiver, Sender, channel},
    thread,
    time::Duration,
};

use gyeol::{Color, Cx, Element, View, div, run_view, text};

struct Background {
    /// Taken by the first frame, which starts the thread.
    start: Option<(Sender<u32>, Duration)>,
    results: Receiver<u32>,
    latest: u32,
}

impl Background {
    fn new(every: Duration) -> Self {
        let (send, results) = channel();
        Background {
            start: Some((send, every)),
            results,
            latest: 0,
        }
    }
}

impl View for Background {
    fn tick(&mut self, _now: std::time::Instant, cx: &mut Cx) {
        let Some((send, every)) = self.start.take() else {
            return;
        };
        // Started from a frame, so a window that opens covered starts it once it is first seen.
        let waker = cx.waker();
        thread::spawn(move || {
            for step in 1.. {
                thread::sleep(every);
                // Send first, then wake. The channel closes when the app is gone.
                if send.send(step).is_err() {
                    break;
                }
                waker.wake_by_ref();
            }
        });
    }

    // Not in `tick`: a hidden window draws no frames, but `woken` is still called.
    fn woken(&mut self, _cx: &mut Cx) {
        // One call can stand for several wakes, so take everything that is there.
        if let Some(step) = self.results.try_iter().last() {
            self.latest = step;
        }
    }

    fn view(&self, _cx: &mut Cx) -> Element<Background> {
        div()
            .p(32.)
            .gap(8.)
            .child(
                text(self.latest.to_string())
                    .text_size(64.)
                    .text_color(Color::hex(0x14202b)),
            )
            .child(
                text("results received from a background thread")
                    .text_size(14.)
                    .text_color(Color::hex(0x4a5866)),
            )
    }

    fn background(&self) -> Color {
        Color::hex(0xf3f5f7)
    }
}

fn main() {
    if let Err(e) = run_view("gyeol background", Background::new(Duration::from_secs(1))) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gyeol::testing::TestHost;
    use std::time::Instant;

    #[test]
    fn results_arrive_while_the_window_is_hidden_and_show_when_it_returns() {
        let mut h = TestHost::new(Background::new(Duration::from_millis(1)), (360., 160.));
        h.set_hidden(true);
        let deadline = Instant::now() + Duration::from_secs(5);
        while h.state().latest < 3 {
            assert!(Instant::now() < deadline, "no results");
            if !h.deliver_wake() {
                thread::sleep(Duration::from_millis(1));
            }
        }
        assert!(h.scene().texts().any(|t| t.content == "0"));
        h.set_hidden(false);
        let latest = h.state().latest.to_string();
        assert!(h.scene().texts().any(|t| t.content == latest));
    }
}
