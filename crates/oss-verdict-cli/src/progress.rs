//! What `run` shows on stderr while its checks run, unless `-q`.
//!
//! - Before the first check starts, a header: how many checks will run, how
//!   many at once, and the CPUs and memory this process sees.
//! - When a check starts or ends, a line with the time since the header, the
//!   checks running now and how many are waiting for a free slot. An end
//!   line also gives the check's result and its own time.
//! - The same line, as a heartbeat, after [`HEARTBEAT`] without one.
//! - When the checks end, a summary: the wall time and the time checks spent
//!   waiting for a free slot, and when that is above zero, what would run
//!   more of them at once.
//!
//! Lines are whole and plain (no carriage returns or escape sequences), and
//! are written like check output ([`check::show`]), so the two never mix.
//! None of it is recorded.

use crate::check::{self, Outcome};
use std::num::NonZeroUsize;
use std::path::Path;
use std::time::{Duration, Instant};

/// The longest time without a progress line while checks run.
const HEARTBEAT: Duration = Duration::from_secs(30);

/// A wait shorter than this shows as 0.0s, so it counts as none.
const NO_WAIT: Duration = Duration::from_millis(50);

/// How the checks ended, for the summary.
#[derive(Debug, Clone, Copy)]
pub enum Ending {
    /// Every check ran.
    Done,
    /// Fail-fast stopped the others.
    FailFast,
    /// A check could not run, and the others were stopped.
    CouldNotRun,
}

/// The progress of one run's checks.
pub struct Progress<'a> {
    shown: bool,
    start: Instant,
    /// When the last line was shown.
    last: Instant,
    /// How many checks start at once; the ones after them wait.
    at_once: usize,
    started: usize,
    /// The checks running now, in the order they started.
    running: Vec<&'a str>,
    waiting: usize,
    /// How long the checks that started so far waited for a free slot.
    waited: Duration,
    jobs: usize,
    cpus: usize,
}

impl<'a> Progress<'a> {
    /// Start counting for `checks` checks run at most `jobs` at once, and
    /// show the header when `shown`.
    pub async fn begin(shown: bool, checks: usize, jobs: NonZeroUsize) -> Self {
        let cpus = crate::flow::default_jobs().get();
        let mut p = Self {
            shown,
            start: Instant::now(),
            last: Instant::now(),
            at_once: jobs.get().min(checks),
            started: 0,
            running: Vec::new(),
            waiting: checks,
            waited: Duration::ZERO,
            jobs: jobs.get(),
            cpus,
        };
        if shown {
            let memory = memory()
                .map(|m| format!(", {}", size(m)))
                .unwrap_or_default();
            p.line(format!(
                "{}, {} at a time ({}{memory})",
                count(checks, "check"),
                p.at_once,
                count(cpus, "CPU")
            ))
            .await;
        }
        p
    }

    pub fn shown(&self) -> bool {
        self.shown
    }

    /// When the next heartbeat is due.
    pub fn next_beat(&self) -> tokio::time::Instant {
        tokio::time::Instant::from_std(self.last + HEARTBEAT)
    }

    /// Check `id` is starting.
    pub async fn started(&mut self, id: &'a str) {
        // Every check was queued at the start; the first ones did not wait.
        let waited = if self.started < self.at_once {
            Duration::ZERO
        } else {
            self.start.elapsed()
        };
        self.started += 1;
        self.waiting = self.waiting.saturating_sub(1);
        self.waited += waited;
        self.running.push(id);
        let waited = if waited < NO_WAIT {
            String::new()
        } else {
            format!(" (waited {})", time(waited))
        };
        self.event(format!("{id} started{waited}")).await;
    }

    /// Check `id` ended with `outcome`.
    pub async fn ended(&mut self, id: &str, outcome: &Outcome) {
        self.running.retain(|r| *r != id);
        let (result, ms) = match outcome {
            Outcome::Pass { duration_ms } => ("passed", duration_ms),
            Outcome::Fail { duration_ms, .. } => ("failed", duration_ms),
        };
        let took = time(Duration::from_millis(*ms));
        self.event(format!("{id} {result} in {took}")).await;
    }

    /// Nothing changed for a while.
    pub async fn beat(&mut self) {
        let line = format!("[{}] still {}", time(self.start.elapsed()), self.now());
        self.line(line).await;
    }

    /// The checks ended as `ending` says.
    pub async fn summary(&mut self, ending: Ending) {
        let wall = self.start.elapsed();
        // Checks that never started waited until now.
        let waited = self.waited + wall * self.waiting as u32;
        let line = summary_line(ending, wall, waited, self.jobs, self.cpus);
        self.line(line).await;
    }

    /// `what` happened: show it with the time, the checks running and how
    /// many are waiting.
    async fn event(&mut self, what: String) {
        let line = format!("[{}] {what}; {}", time(self.start.elapsed()), self.now());
        self.line(line).await;
    }

    /// The checks running now and how many are waiting.
    fn now(&self) -> String {
        let waiting = self.waiting;
        if self.running.is_empty() {
            format!("nothing running; {waiting} waiting")
        } else {
            format!("running: {}; {waiting} waiting", self.running.join(", "))
        }
    }

    async fn line(&mut self, text: String) {
        if self.shown {
            check::show(format!("oss-verdict: {text}\n").into_bytes()).await;
            self.last = Instant::now();
        }
    }
}

/// The summary: how the checks ended after `wall`, and how long they
/// `waited` for a free slot in all. When they waited, it says what would run
/// more of them at once: a higher `jobs` when it is below the `cpus`, else
/// more CPUs.
fn summary_line(
    ending: Ending,
    wall: Duration,
    waited: Duration,
    jobs: usize,
    cpus: usize,
) -> String {
    let wall = time(wall);
    let how = match ending {
        Ending::Done => format!("done in {wall}"),
        Ending::FailFast => format!("stopped early (fail-fast) after {wall}"),
        Ending::CouldNotRun => format!("stopped after {wall}"),
    };
    if waited < NO_WAIT {
        return format!("{how}; checks waited 0s for a free slot");
    }
    let hint = if jobs < cpus {
        "a higher --jobs (or more CPUs) would run more of them at once"
    } else {
        "more CPUs would run more of them at once"
    };
    let waited = time(waited);
    format!("{how}; checks waited {waited} in all for a free slot; {hint}")
}

/// `n` and `what`, plural unless `n` is 1.
fn count(n: usize, what: &str) -> String {
    let s = if n == 1 { "" } else { "s" };
    format!("{n} {what}{s}")
}

/// A duration for people: tenths of a second under a minute, then minutes
/// and seconds, then hours and minutes.
fn time(d: Duration) -> String {
    match d.as_secs() {
        0..60 => format!("{:.1}s", d.as_secs_f64()),
        s @ 60..3600 => format!("{}m {:02}s", s / 60, s % 60),
        s => format!("{}h {:02}m", s / 3600, s % 3600 / 60),
    }
}

/// A memory size for people, in GiB from 1 GiB up, else in MiB.
fn size(bytes: u64) -> String {
    const GIB: u64 = 1 << 30;
    if bytes >= GIB {
        format!("{:.1} GiB", bytes as f64 / GIB as f64)
    } else {
        format!("{} MiB", bytes >> 20)
    }
}

/// The memory this process may use: the lowest cgroup v2 memory limit on its
/// cgroup or a parent when one is below the machine's physical memory, else
/// that. In a container, the physical memory is the whole machine's.
fn memory() -> Option<u64> {
    let limit = std::fs::read_to_string("/proc/self/cgroup")
        .ok()
        .and_then(|own| cgroup_memory_max(Path::new("/sys/fs/cgroup"), &own));
    physical_memory().into_iter().chain(limit).min()
}

/// The lowest `memory.max` of the cgroup v2 that `own` (the text of
/// `/proc/self/cgroup`) names and of its parents, read under `root`, where
/// cgroup2 is mounted. In a cgroup namespace (as in a container) the cgroup
/// may not be found under `root`; `root` is then its own. `None` when none
/// sets a limit.
fn cgroup_memory_max(root: &Path, own: &str) -> Option<u64> {
    let path = own.lines().find_map(|l| l.strip_prefix("0::"))?;
    let mut dir = root.join(path.trim_start_matches('/'));
    if !dir.is_dir() {
        dir = root.to_path_buf();
    }
    dir.ancestors()
        .take_while(|d| d.starts_with(root))
        .filter_map(|d| std::fs::read_to_string(d.join("memory.max")).ok())
        .filter_map(|max| max.trim().parse().ok())
        .min()
}

#[cfg(unix)]
fn physical_memory() -> Option<u64> {
    // SAFETY: sysconf only reads system values.
    let (pages, size) = unsafe {
        (
            libc::sysconf(libc::_SC_PHYS_PAGES),
            libc::sysconf(libc::_SC_PAGESIZE),
        )
    };
    (pages > 0 && size > 0).then(|| pages as u64 * size as u64)
}

#[cfg(windows)]
fn physical_memory() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `status` is a MEMORYSTATUSEX with its length set, as the call
    // requires.
    (unsafe { GlobalMemoryStatusEx(&mut status) } != 0).then_some(status.ullTotalPhys)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lowest_cgroup_memory_limit_counts() {
        let root = crate::private_temp_dir("ov-cgroup-").unwrap();
        let root = root.path();
        let write = |dir: &str, max: &str| {
            let d = root.join(dir);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("memory.max"), max).unwrap();
        };
        // A container: its own cgroup is the root, with a limit.
        write("", "4294967296\n");
        assert_eq!(cgroup_memory_max(root, "0::/\n"), Some(4 << 30));
        // On a host, the lowest limit on the cgroup or a parent counts, and
        // "max" is no limit.
        write("user.slice", "max\n");
        write("user.slice/app.slice", "1073741824\n");
        write("user.slice/app.slice/run.scope", "2147483648\n");
        let own = "0::/user.slice/app.slice/run.scope\n";
        assert_eq!(cgroup_memory_max(root, own), Some(1 << 30));
        // A cgroup not found under the mount is read at its root.
        assert_eq!(cgroup_memory_max(root, "0::/elsewhere\n"), Some(4 << 30));
        // Cgroup v1 alone, a cgroup without limits, or no cgroup: none.
        assert_eq!(cgroup_memory_max(root, "4:memory:/user.slice\n"), None);
        std::fs::remove_file(root.join("memory.max")).unwrap();
        assert_eq!(cgroup_memory_max(root, "0::/user.slice\n"), None);
        assert_eq!(cgroup_memory_max(root, ""), None);
    }

    #[test]
    fn the_summary_says_what_would_run_more_at_once_only_when_checks_waited() {
        let s = |ending, waited_ms, jobs, cpus| {
            let wall = Duration::from_secs(9);
            summary_line(ending, wall, Duration::from_millis(waited_ms), jobs, cpus)
        };
        assert_eq!(
            s(Ending::Done, 0, 4, 16),
            "done in 9.0s; checks waited 0s for a free slot"
        );
        // A wait too short to show is none.
        assert_eq!(
            s(Ending::Done, 40, 1, 16),
            "done in 9.0s; checks waited 0s for a free slot"
        );
        // Fewer jobs than CPUs: a higher --jobs would. As many: more CPUs.
        assert_eq!(
            s(Ending::Done, 6_000, 2, 16),
            "done in 9.0s; checks waited 6.0s in all for a free slot; a higher --jobs (or more \
             CPUs) would run more of them at once"
        );
        for (jobs, cpus) in [(2, 2), (3, 2)] {
            assert_eq!(
                s(Ending::Done, 6_000, jobs, cpus),
                "done in 9.0s; checks waited 6.0s in all for a free slot; more CPUs would run \
                 more of them at once"
            );
        }
        // A run that stopped says so, and gives no check a result.
        assert!(s(Ending::FailFast, 0, 2, 2).starts_with("stopped early (fail-fast) after 9.0s;"));
        assert!(s(Ending::CouldNotRun, 0, 2, 2).starts_with("stopped after 9.0s;"));
    }

    #[test]
    fn times_and_sizes_read_plainly() {
        assert_eq!(time(Duration::from_millis(0)), "0.0s");
        assert_eq!(time(Duration::from_millis(2_040)), "2.0s");
        assert_eq!(time(Duration::from_secs(65)), "1m 05s");
        assert_eq!(time(Duration::from_secs(3_725)), "1h 02m");
        assert_eq!(size(4 << 30), "4.0 GiB");
        assert_eq!(size(137_438_953_472), "128.0 GiB");
        assert_eq!(size(512 << 20), "512 MiB");
        assert_eq!(count(1, "CPU"), "1 CPU");
        assert_eq!(count(2, "check"), "2 checks");
    }
}
