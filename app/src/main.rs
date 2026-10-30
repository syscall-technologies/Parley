mod stats;

use std::time::Duration;

use gpui::{App, AppContext, Bounds, Context, Window, WindowBounds, WindowOptions, div, prelude::*, px, size};
use gpui_component::{ActiveTheme, Root};
use stats::ProcStats;

const STATS_INTERVAL: Duration = Duration::from_secs(2);

struct Shell {
    stats: Option<ProcStats>,
}

impl Shell {
    fn new(cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(STATS_INTERVAL).await;
                let alive = this.update(cx, |shell, cx| {
                    if let Some(stats) = shell.stats.as_mut() {
                        stats.refresh();
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        Self { stats: ProcStats::new() }
    }
}

impl Render for Shell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .text_xl()
                    .child("msteams — bootstrap"),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .px_3()
                    .py_1()
                    .border_t_1()
                    .border_color(theme.border)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .children(self.stats.as_ref().map(ProcStats::summary)),
            )
    }
}

fn main() {
    env_logger::init();
    gpui_platform::application().run(|cx: &mut App| {
        gpui_component::init(cx);
        let bounds = Bounds::centered(None, size(px(1200.), px(800.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| {
                let shell = cx.new(Shell::new);
                cx.new(|cx| Root::new(shell, window, cx))
            },
        )
        .expect("open window");
        cx.activate(true);
    });
}
