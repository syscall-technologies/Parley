//! Self-profiling: CPU and memory of this process, shown in the status bar.

use std::time::Duration;

use gpui::{Context, Window, div, prelude::*};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

const INTERVAL: Duration = Duration::from_secs(2);

pub struct ProcStats {
    sys: System,
    pid: Pid,
    /// CPU usage since the previous refresh, in % of one core.
    pub cpu: f32,
    /// Resident memory in bytes.
    pub rss: u64,
    pub peak_rss: u64,
}

impl ProcStats {
    pub fn new() -> Option<Self> {
        let mut stats = Self {
            sys: System::new().ok()?,
            pid: sysinfo::get_current_pid().ok()?,
            cpu: 0.0,
            rss: 0,
            peak_rss: 0,
        };
        stats.refresh();
        Some(stats)
    }

    pub fn refresh(&mut self) {
        self.sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[self.pid]),
            false,
            ProcessRefreshKind::nothing().with_cpu().with_memory(),
        );
        if let Some(p) = self.sys.process(self.pid) {
            self.cpu = p.cpu_usage();
            self.rss = p.memory();
            self.peak_rss = self.peak_rss.max(self.rss);
        }
    }

    pub fn summary(&self) -> String {
        const MB: f64 = 1024.0 * 1024.0;
        format!(
            "CPU {:.1}%  ·  RAM {:.0} MB  ·  peak {:.0} MB",
            self.cpu,
            self.rss as f64 / MB,
            self.peak_rss as f64 / MB
        )
    }
}

/// Status-bar view; refreshes on its own so the rest of the window doesn't re-render.
pub struct StatsView {
    stats: Option<ProcStats>,
}

impl StatsView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(INTERVAL).await;
                let alive = this.update(cx, |view, cx| {
                    if let Some(stats) = view.stats.as_mut() {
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

impl Render for StatsView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().children(self.stats.as_ref().map(ProcStats::summary))
    }
}
