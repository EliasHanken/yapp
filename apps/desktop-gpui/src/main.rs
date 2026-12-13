//! Spike: open a window, print marks, quit. Replaced by the real prototype.

use std::time::Instant;

use gpui::{
    App, Bounds, Context, Window, WindowBounds, WindowOptions, div, prelude::*, px, rgb, size,
};

struct Hello;

impl Render for Hello {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .size_full()
            .justify_center()
            .items_center()
            .bg(rgb(0x1b1d22))
            .text_color(rgb(0xe8eaed))
            .child("YAPP · GPUI spike — 今日は 👨‍👩‍👧‍👦 مرحبا")
    }
}

fn main() {
    let t0 = Instant::now();
    println!("YAPP_MARK process_start 0");
    gpui_platform::application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(640.0), px(400.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |window, cx| {
                window.on_next_frame(move |_, cx| {
                    println!("YAPP_MARK first_frame {}", t0.elapsed().as_nanos());
                    cx.spawn(async move |cx| {
                        cx.background_executor()
                            .timer(std::time::Duration::from_secs(2))
                            .await;
                        cx.update(|cx| cx.quit());
                    })
                    .detach();
                });
                cx.new(|_| Hello)
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
