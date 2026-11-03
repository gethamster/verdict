//! Run a check and classify what happened.
//!
//! A check is `sh -c <run>` in the project directory, and its result is the
//! exit status sh reports:
//!
//! - exit 0, with the `expect` text in its output when one is set: **pass**;
//! - exit 0 without the `expect` text, or any other status: **fail**. A crash
//!   (for example SIGSEGV) is a fail, because the files did something wrong;
//! - sh cannot start, the command is missing or not executable (126, 127), it
//!   times out, or it is stopped from outside (SIGHUP, SIGINT, SIGKILL,
//!   SIGTERM): it **could not run**. That is a fact about this machine, not
//!   about the files, so nothing is recorded for it.
//!
//! A pipeline's status is its last command's, as POSIX sh defines. Set
//! `expect` when an earlier stage could fail unseen.
//!
//! When sh exits, everything else the check started is stopped, so a
//! background process can neither hold the run open nor outlive it. Output is
//! scanned for `expect` as it arrives and is never kept.

use crate::contract::Check;
use oss_verdict_schema::verdict::Observation;
use serde_json::{json, Value};
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt};

/// How long output may stay open after sh exits and its group is stopped.
const OUTPUT_GRACE: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Pass {
        exit_code: i32,
        duration_ms: u64,
    },
    Fail {
        /// `None` when sh itself was killed by a signal.
        exit_code: Option<i32>,
        duration_ms: u64,
        /// Why it failed, when the exit status alone does not say.
        note: Option<String>,
    },
    /// Nothing was observed about the files.
    CouldNotRun {
        reason: String,
    },
}

impl Outcome {
    /// The observation recorded as evidence, or `None` when nothing was
    /// observed.
    pub fn observation(&self) -> Option<Value> {
        match self {
            Self::Pass {
                exit_code,
                duration_ms,
            } => Some(json!({
                "result": Observation::Pass, "exit_code": exit_code, "duration_ms": duration_ms,
            })),
            Self::Fail {
                exit_code,
                duration_ms,
                note,
            } => {
                let mut v = json!({
                    "result": Observation::Fail, "exit_code": exit_code, "duration_ms": duration_ms,
                });
                if let Some(n) = note {
                    v["note"] = n.as_str().into();
                }
                Some(v)
            }
            Self::CouldNotRun { .. } => None,
        }
    }
}

/// Run `check` in `dir`. With `echo`, its output is copied to stderr as it
/// arrives.
pub async fn run(check: &Check, dir: &Path, echo: bool) -> Outcome {
    let start = Instant::now();
    let could_not_run = |reason: String| Outcome::CouldNotRun { reason };
    let mut cmd = tokio::process::Command::new("sh");
    cmd.arg("-c")
        .arg(&check.run)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return could_not_run(format!("could not start sh: {e}")),
    };
    // Dropping this (a finished run, or a cancelled one) stops the group.
    let mut group = Group(child.id());
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return could_not_run("its output could not be captured".into());
    };
    let needle = check.expect.as_deref().map(str::as_bytes);
    let mut reading = std::pin::pin!(async {
        let (out, err) = tokio::join!(scan(stdout, needle, echo), scan(stderr, needle, echo));
        Ok::<bool, std::io::Error>(out? || err?)
    });

    let mut read = None;
    let waited = tokio::time::timeout(Duration::from_secs(check.timeout_secs), async {
        loop {
            tokio::select! {
                status = child.wait() => break status,
                r = &mut reading, if read.is_none() => read = Some(r),
            }
        }
    })
    .await;
    group.stop();
    let status = match waited {
        Ok(Ok(status)) => status,
        Ok(Err(e)) => return could_not_run(format!("waiting for it failed: {e}")),
        Err(_) => return could_not_run(format!("timed out after {} s", check.timeout_secs)),
    };
    let read = match read {
        Some(r) => r,
        None => match tokio::time::timeout(OUTPUT_GRACE, &mut reading).await {
            Ok(r) => r,
            Err(_) => {
                return could_not_run(
                    "a process it started outside its group still holds its output open".into(),
                )
            }
        },
    };
    let found = match read {
        Ok(found) => found,
        Err(e) => return could_not_run(format!("reading its output failed: {e}")),
    };
    classify(status, found, start.elapsed().as_millis() as u64)
}

fn classify(status: ExitStatus, found: bool, duration_ms: u64) -> Outcome {
    let fail = |exit_code, note: Option<String>| Outcome::Fail {
        exit_code,
        duration_ms,
        note,
    };
    match status.code() {
        Some(0) if found => Outcome::Pass {
            exit_code: 0,
            duration_ms,
        },
        Some(0) => fail(Some(0), Some("expected output missing".into())),
        Some(c @ (126 | 127)) => Outcome::CouldNotRun {
            reason: format!("command not found or not executable (exit {c})"),
        },
        Some(c) => match c.checked_sub(128).and_then(stopped_from_outside) {
            Some(name) => Outcome::CouldNotRun {
                reason: format!("stopped by {name} (exit {c})"),
            },
            None => fail(Some(c), None),
        },
        None => {
            let signal = signal_of(status);
            match signal.and_then(stopped_from_outside) {
                Some(name) => Outcome::CouldNotRun {
                    reason: format!("sh was stopped by {name}"),
                },
                None => fail(
                    None,
                    Some(match signal {
                        Some(s) => format!("killed by signal {s}"),
                        None => "ended without an exit status".into(),
                    }),
                ),
            }
        }
    }
}

/// Signals another process sends to stop a run. Their numbers are the same
/// on Linux and macOS.
fn stopped_from_outside(signal: i32) -> Option<&'static str> {
    match signal {
        1 => Some("SIGHUP"),
        2 => Some("SIGINT"),
        9 => Some("SIGKILL"),
        15 => Some("SIGTERM"),
        _ => None,
    }
}

#[cfg(unix)]
fn signal_of(status: ExitStatus) -> Option<i32> {
    use std::os::unix::process::ExitStatusExt;
    status.signal()
}

#[cfg(not(unix))]
fn signal_of(_: ExitStatus) -> Option<i32> {
    None
}

/// Read to the end, reporting whether `needle` appeared. Keeps at most
/// `needle.len() - 1` bytes, so output size never matters.
async fn scan(
    mut r: impl AsyncRead + Unpin,
    needle: Option<&[u8]>,
    echo: bool,
) -> std::io::Result<bool> {
    use std::io::Write;
    let mut found = needle.is_none();
    let mut window: Vec<u8> = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = r.read(&mut buf).await?;
        if n == 0 {
            return Ok(found);
        }
        if echo {
            let _ = std::io::stderr().write_all(&buf[..n]);
        }
        if let (false, Some(needle)) = (found, needle) {
            window.extend_from_slice(&buf[..n]);
            if window.windows(needle.len()).any(|w| w == needle) {
                found = true;
                window = Vec::new();
            } else {
                let keep = needle.len().saturating_sub(1);
                window.drain(..window.len().saturating_sub(keep));
            }
        }
    }
}

/// The check's process group; stopped once, when the run ends either way.
struct Group(Option<u32>);

impl Group {
    fn stop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.0.take() {
            // SAFETY: killpg only sends a signal. ESRCH (group already gone)
            // is the normal case and is ignored.
            unsafe {
                libc::killpg(pid as libc::pid_t, libc::SIGKILL);
            }
        }
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(run: &str, expect: Option<&str>, timeout_secs: u64) -> Check {
        Check {
            id: "c".into(),
            run: run.into(),
            expect: expect.map(str::to_owned),
            timeout_secs,
        }
    }

    async fn outcome(run: &str, expect: Option<&str>, timeout_secs: u64) -> Outcome {
        super::run(&check(run, expect, timeout_secs), Path::new("."), false).await
    }

    fn kind(o: &Outcome) -> &'static str {
        match o {
            Outcome::Pass { .. } => "pass",
            Outcome::Fail { .. } => "fail",
            Outcome::CouldNotRun { .. } => "could not run",
        }
    }

    #[tokio::test]
    async fn results_map_to_pass_fail_or_could_not_run() {
        assert_eq!(kind(&outcome("true", None, 10).await), "pass");
        assert!(matches!(
            outcome("exit 3", None, 10).await,
            Outcome::Fail {
                exit_code: Some(3),
                ..
            }
        ));
        for missing in ["no-such-command-xyz", "./no-such-file", "sh -c 'exit 126'"] {
            assert_eq!(
                kind(&outcome(missing, None, 10).await),
                "could not run",
                "{missing}"
            );
        }
        let slow = outcome("sleep 5", None, 1).await;
        assert!(matches!(&slow, Outcome::CouldNotRun { reason } if reason.contains("timed out")));
        // Exit 0 without the expected output (e.g. zero tests ran) is a fail.
        let empty = outcome("echo 'running 0 tests'", Some("1 passed"), 10).await;
        assert!(
            matches!(&empty, Outcome::Fail { note: Some(n), .. } if n == "expected output missing")
        );
        assert_eq!(
            kind(&outcome("echo '1 passed' >&2", Some("1 passed"), 10).await),
            "pass"
        );
        // The needle split across reads is still found.
        let split = "printf '1 pa'; sleep 0.2; printf 'ssed\\n'";
        assert_eq!(kind(&outcome(split, Some("1 passed"), 10).await), "pass");
        // Could-not-run is never evidence.
        assert_eq!(
            outcome("no-such-command-xyz", None, 10).await.observation(),
            None
        );
    }

    #[tokio::test]
    async fn checks_end_cleanly() {
        // A background child holding stdout open does not keep a finished
        // check waiting, and is stopped when sh exits.
        let dir = std::env::temp_dir().join(format!("ov-check-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pidfile = dir.join("bg.pid");
        let started = Instant::now();
        let run = format!("sleep 30 & echo $! > {}; echo done", pidfile.display());
        let o = super::run(&check(&run, Some("done"), 20), &dir, false).await;
        assert_eq!(kind(&o), "pass", "{o:?}");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "waited for the background child"
        );
        let pid = std::fs::read_to_string(&pidfile).unwrap();
        let alive = std::process::Command::new("kill")
            .args(["-0", pid.trim()])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success();
        assert!(!alive, "the background child outlived its check");

        // Output is scanned, not kept: far more output than any buffer.
        let big = "yes 0123456789abcdef | head -c 50000000; echo; echo the-end";
        assert_eq!(kind(&outcome(big, Some("the-end"), 60).await), "pass");

        // Stopped from outside: could not run. A crash: fail.
        for sig in ["HUP", "INT", "KILL", "TERM"] {
            let o = outcome(&format!("sh -c 'kill -{sig} $$'"), None, 10).await;
            assert_eq!(kind(&o), "could not run", "SIG{sig}: {o:?}");
            let o = outcome(&format!("kill -{sig} $$"), None, 10).await;
            assert_eq!(kind(&o), "could not run", "sh got SIG{sig}: {o:?}");
        }
        // A crash is a fail, whether sh reports it as 139 or (when it handed
        // its last command over with exec) is itself the process that crashed.
        for crash in ["sh -c 'kill -SEGV $$'", "sh -c 'kill -SEGV $$'; exit $?"] {
            let o = outcome(crash, None, 10).await;
            assert_eq!(kind(&o), "fail", "{crash}: {o:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
