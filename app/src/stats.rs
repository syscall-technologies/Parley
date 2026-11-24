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
    /// Physical footprint in bytes (Activity Monitor's "Memory"); RSS where that isn't available.
    /// RSS would count the shared framework pages a call maps in and that stay resident.
    pub mem: u64,
    pub peak_mem: u64,
}

impl ProcStats {
    pub fn new() -> Option<Self> {
        let mut stats = Self {
            sys: System::new().ok()?,
            pid: sysinfo::get_current_pid().ok()?,
            cpu: 0.0,
            mem: 0,
            peak_mem: 0,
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
            self.mem = phys_footprint().unwrap_or_else(|| p.memory());
            self.peak_mem = self.peak_mem.max(self.mem);
        }
    }

    pub fn summary(&self) -> String {
        const MB: f64 = 1024.0 * 1024.0;
        format!(
            "CPU {:.1}%  ·  RAM {:.0} MB  ·  peak {:.0} MB",
            self.cpu,
            self.mem as f64 / MB,
            self.peak_mem as f64 / MB
        )
    }
}

/// This process's `phys_footprint`, from one `proc_pid_rusage` call.
#[cfg(target_os = "macos")]
fn phys_footprint() -> Option<u64> {
    let mut info = std::mem::MaybeUninit::<libc::rusage_info_v2>::uninit();
    // SAFETY: the buffer is a `rusage_info_v2`, the size the V2 flavor writes.
    let ok = unsafe {
        libc::proc_pid_rusage(libc::getpid(), libc::RUSAGE_INFO_V2, info.as_mut_ptr().cast()) == 0
    };
    // SAFETY: filled in on success.
    ok.then(|| unsafe { info.assume_init() }.ri_phys_footprint)
}

/// Linux's closest to `phys_footprint`: our private memory (`RssAnon` + `RssShmem`). VmRSS also
/// counts the mapped binary and shared libraries (~600 MB of a debug build).
#[cfg(target_os = "linux")]
fn phys_footprint() -> Option<u64> {
    private_memory(&std::fs::read_to_string("/proc/self/status").ok()?)
}

#[cfg(target_os = "linux")]
fn private_memory(status: &str) -> Option<u64> {
    let kb = |key: &str| status.lines().find_map(|l| l.strip_prefix(key)?.trim().strip_suffix("kB")?.trim().parse::<u64>().ok());
    Some((kb("RssAnon:")? + kb("RssShmem:").unwrap_or(0)) * 1024)
}

// Elsewhere RSS for now.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn phys_footprint() -> Option<u64> {
    None
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn linux_memory_is_anonymous_plus_shared_memory() {
    let status = "VmRSS:\t  873000 kB\nRssAnon:\t  274000 kB\nRssFile:\t  598000 kB\nRssShmem:\t    1000 kB\n";
    assert_eq!(private_memory(status), Some(275_000 * 1024));
    assert!(phys_footprint().is_some_and(|b| b > 0));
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

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::phys_footprint;

    #[test]
    fn footprint_counts_dirty_memory() {
        const MB: u64 = 1024 * 1024;
        let before = phys_footprint().unwrap();
        let block = vec![1u8; 64 * MB as usize];
        let during = phys_footprint().unwrap();
        assert!(during >= before + 60 * MB, "{before} -> {during}");
        drop(block);
    }
}
