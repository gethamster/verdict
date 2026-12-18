//! What `run` shows on stderr while its checks run, unless `-q`.
//!
//! - When the checks run again one at a time because they ran out of memory
//!   at once, a line saying so.
//! - When checks are not run because their passes are reused, a line from
//!   [`crate::flow`] saying how many and which, before everything else. When
//!   none is left to run, it is the only line.
//! - Before the first check starts, a header: how many checks will run, how
//!   many at once, and the CPUs and memory this process sees. Then, when the
//!   contract holds more than one check, or a request for more than one at
//!   once, to one at a time, a line saying so and how the contract opts in.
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

/// What holds the checks run at once where it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    /// The contract does not say `parallel = true`, so its checks run one at
    /// a time. `asked` is what `--jobs` or `$OSS_VERDICT_JOBS` gave, if
    /// either did.
    Contract { asked: Option<usize> },
    /// `--jobs` or `$OSS_VERDICT_JOBS`.
    Given,
    /// The default, which only memory holds below the CPUs.
    Default,
    /// The checks ran out of memory at once (the kernel killed `kills`
    /// processes), so they run again one at a time.
    OutOfMemory { kills: u64 },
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
    limit: Limit,
    cpus: usize,
}

impl<'a> Progress<'a> {
    /// Start counting for `checks` checks run at most `jobs` at once (held
    /// there by `limit`), and show the header when `shown`.
    pub async fn begin(shown: bool, checks: usize, jobs: NonZeroUsize, limit: Limit) -> Self {
        let cpus = crate::flow::cpus().get();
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
            limit,
            cpus,
        };
        if shown {
            if let Some(note) = retry_note(limit) {
                p.line(note).await;
            }
            let memory = crate::memory::limit()
                .map(|m| format!(", {}", size(m)))
                .unwrap_or_default();
            p.line(format!(
                "{}, {} at a time ({}{memory})",
                count(checks, "check"),
                p.at_once,
                count(cpus, "CPU")
            ))
            .await;
            if let Some(note) = serial_note(checks, limit) {
                p.line(note).await;
            }
            if checks > 1 && matches!(limit, Limit::Default | Limit::Given) {
                p.line(
                    "parallel checks may decide differently when run alone if they share state."
                        .into(),
                )
                .await;
            }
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
            Outcome::Pass { duration_ms, .. } => ("passed", duration_ms),
            Outcome::Fail { duration_ms, .. } => ("failed", duration_ms),
            Outcome::Unavailable { duration_ms, .. } => ("unavailable", duration_ms),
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
        let line = summary_line(ending, wall, waited, self.jobs, self.limit, self.cpus);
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
            check::show(format!("{}: {text}\n", crate::command::name()).into_bytes()).await;
            self.last = Instant::now();
        }
    }
}

/// The line after the header when the contract holds `checks` checks to one
/// at a time and that matters: there is more than one check, or more than
/// one at once was asked for. It says how the contract opts in.
fn serial_note(checks: usize, limit: Limit) -> Option<String> {
    let Limit::Contract { asked } = limit else {
        return None;
    };
    let asked = asked.filter(|a| *a > 1);
    if checks < 2 && asked.is_none() {
        return None;
    }
    let asked = asked
        .map(|a| format!(", not the {a} asked for"))
        .unwrap_or_default();
    Some(format!(
        "the contract does not say `parallel = true`, so its checks run one at a time{asked}"
    ))
}

/// The line before the header of checks that run again one at a time,
/// because they ran out of memory at once.
fn retry_note(limit: Limit) -> Option<String> {
    let Limit::OutOfMemory { kills } = limit else {
        return None;
    };
    let processes = if kills == 1 { "process" } else { "processes" };
    Some(format!(
        "the machine ran out of memory while the checks ran at once (the kernel killed {kills} \
         {processes}), so nothing was recorded and they all run again, one at a time"
    ))
}

/// The summary: how the checks ended after `wall`, and how long they
/// `waited` for a free slot in all. When they waited, it says what would run
/// more of them at once, by what holds `jobs` where it is (`limit`): the
/// contract saying `parallel = true`; more memory after they ran out of it
/// at once; else, with `jobs` below the `cpus`, a higher `--jobs` when it was
/// given, or more memory, since only memory holds the default below the
/// CPUs; otherwise more CPUs.
fn summary_line(
    ending: Ending,
    wall: Duration,
    waited: Duration,
    jobs: usize,
    limit: Limit,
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
    let hint = match limit {
        Limit::Contract { .. } => {
            "`parallel = true` in the contract would run more of them at once, which is for \
             checks that share no files, ports or other state"
        }
        Limit::OutOfMemory { .. } => "a machine with more memory would run them at once",
        _ if jobs >= cpus => "more CPUs would run more of them at once",
        Limit::Given => "a higher --jobs (or more CPUs) would run more of them at once",
        Limit::Default => {
            "a machine with more memory would run more of them at once (the default gives each \
             check 2 GiB, so fewer run at once than there are CPUs)"
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_says_what_would_run_more_at_once_only_when_checks_waited() {
        let s = |ending, waited_ms, jobs, given: bool, cpus| {
            let limit = if given { Limit::Given } else { Limit::Default };
            let wall = Duration::from_secs(9);
            summary_line(
                ending,
                wall,
                Duration::from_millis(waited_ms),
                jobs,
                limit,
                cpus,
            )
        };
        for given in [true, false] {
            assert_eq!(
                s(Ending::Done, 0, 4, given, 16),
                "done in 9.0s; checks waited 0s for a free slot"
            );
            // A wait too short to show is none.
            assert_eq!(
                s(Ending::Done, 40, 1, given, 16),
                "done in 9.0s; checks waited 0s for a free slot"
            );
        }
        // A given --jobs below the CPUs: a higher --jobs would.
        assert_eq!(
            s(Ending::Done, 6_000, 2, true, 16),
            "done in 9.0s; checks waited 6.0s in all for a free slot; a higher --jobs (or more \
             CPUs) would run more of them at once"
        );
        // The default below the CPUs, which only memory makes it: more memory
        // would, never a higher --jobs.
        let memory = s(Ending::Done, 6_000, 1, false, 2);
        assert_eq!(
            memory,
            "done in 9.0s; checks waited 6.0s in all for a free slot; a machine with more memory \
             would run more of them at once (the default gives each check 2 GiB, so fewer run at \
             once than there are CPUs)"
        );
        assert!(!memory.contains("--jobs"), "{memory}");
        // As many jobs as CPUs, or more, given or not: more CPUs.
        for (jobs, cpus) in [(2, 2), (3, 2)] {
            for given in [true, false] {
                assert_eq!(
                    s(Ending::Done, 6_000, jobs, given, cpus),
                    "done in 9.0s; checks waited 6.0s in all for a free slot; more CPUs would run \
                     more of them at once"
                );
            }
        }
        // A contract without `parallel = true`: only the contract would,
        // whatever was asked for and however many CPUs there are.
        for (asked, cpus) in [(None, 1), (None, 16), (Some(4), 16)] {
            let serial = summary_line(
                Ending::Done,
                Duration::from_secs(9),
                Duration::from_secs(6),
                1,
                Limit::Contract { asked },
                cpus,
            );
            assert_eq!(
                serial,
                "done in 9.0s; checks waited 6.0s in all for a free slot; `parallel = true` in \
                 the contract would run more of them at once, which is for checks that share no \
                 files, ports or other state"
            );
        }
        // A run that stopped says so, and gives no check a result.
        let stopped = s(Ending::FailFast, 0, 2, true, 2);
        assert!(stopped.starts_with("stopped early (fail-fast) after 9.0s;"));
        assert!(s(Ending::CouldNotRun, 0, 2, true, 2).starts_with("stopped after 9.0s;"));
    }

    #[test]
    fn a_contract_that_holds_checks_to_one_at_a_time_says_how_to_opt_in() {
        let note = |checks, asked| serial_note(checks, Limit::Contract { asked });
        let plain = "the contract does not say `parallel = true`, so its checks run one at a time";
        assert_eq!(note(2, None).as_deref(), Some(plain));
        assert_eq!(note(2, Some(1)).as_deref(), Some(plain));
        assert_eq!(
            note(1, Some(4)),
            Some(format!("{plain}, not the 4 asked for"))
        );
        // One check and nothing more asked for: nothing is held back.
        assert_eq!(note(1, None), None);
        assert_eq!(note(1, Some(1)), None);
        // A contract that opted in is never told to.
        assert_eq!(serial_note(4, Limit::Given), None);
        assert_eq!(serial_note(4, Limit::Default), None);
    }

    #[test]
    fn checks_run_again_for_lack_of_memory_say_so_and_never_suggest_jobs() {
        assert_eq!(
            retry_note(Limit::OutOfMemory { kills: 1 }).as_deref(),
            Some(
                "the machine ran out of memory while the checks ran at once (the kernel killed 1 \
                 process), so nothing was recorded and they all run again, one at a time"
            )
        );
        let two = retry_note(Limit::OutOfMemory { kills: 2 }).unwrap();
        assert!(two.contains("killed 2 processes"), "{two}");
        for limit in [
            Limit::Given,
            Limit::Default,
            Limit::Contract { asked: Some(2) },
        ] {
            assert_eq!(retry_note(limit), None);
        }
        // They are not told how the contract opts in, and whatever the CPUs,
        // only memory would run them at once.
        let limit = Limit::OutOfMemory { kills: 1 };
        assert_eq!(serial_note(2, limit), None);
        for cpus in [1, 16] {
            assert_eq!(
                summary_line(
                    Ending::Done,
                    Duration::from_secs(9),
                    Duration::from_secs(6),
                    1,
                    limit,
                    cpus
                ),
                "done in 9.0s; checks waited 6.0s in all for a free slot; a machine with more \
                 memory would run them at once"
            );
        }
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
