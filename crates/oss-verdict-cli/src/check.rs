//! Run a check and classify what happened.
//!
//! A check is `sh -c <run>` in the project directory, and its result is the
//! exit status sh reports:
//!
//! - exit 0, with the `expect` text in its output when one is set: **pass**;
//! - exit 0 without the `expect` text, or any other status not listed below:
//!   **fail**. A crash (for example SIGSEGV) is a fail;
//! - sh cannot start, the command is missing or not executable (126, 127), it
//!   times out, or it is stopped by SIGHUP, SIGINT, SIGKILL or SIGTERM (or
//!   exits 129, 130, 137 or 143, which is how sh reports those): it **could
//!   not run**. That can be the files (a hang, a deleted script) or this
//!   machine, so nothing is recorded for it.
//!
//! A pipeline's status is its last command's, as POSIX sh defines. Set
//! `expect` when an earlier stage could fail unseen.
//!
//! Each check runs in a session of its own, with default signal handling
//! whatever the CLI inherited, and no controlling terminal (so reading
//! `/dev/tty` fails at once instead of hanging). When sh exits, the rest of
//! its process group is killed. Output is scanned for `expect` as it arrives
//! and is never kept.

use crate::contract::Check;
use oss_verdict_schema::verdict::Observation;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

/// The runner semantics recorded as each piece of evidence's
/// `procedure_version`. Bump it when the classification above changes.
pub const PROCEDURE_VERSION: &str = "sh-check/1";

/// How long output may stay open after sh exits and its group is killed.
const OUTPUT_GRACE: Duration = Duration::from_secs(5);

/// An observation of the files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Pass {
        duration_ms: u64,
    },
    Fail {
        /// `None` when sh itself was killed by a signal.
        exit_code: Option<i32>,
        duration_ms: u64,
        /// Why it failed, when the exit status alone does not say.
        note: Option<String>,
    },
}

/// Nothing was observed about the files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CouldNotRun {
    pub reason: String,
}

impl Outcome {
    /// The observation recorded as evidence.
    pub fn observation(&self) -> Value {
        match self {
            Self::Pass { duration_ms } => json!({
                "result": Observation::Pass, "exit_code": 0, "duration_ms": duration_ms,
            }),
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
                v
            }
        }
    }
}

/// Run `check` in `dir`. With `echo`, its output is copied to stderr as it
/// arrives.
pub async fn run(check: &Check, dir: &Path, echo: bool) -> Result<Outcome, CouldNotRun> {
    let start = Instant::now();
    let could_not_run = |reason: String| Err(CouldNotRun { reason });
    let mut cmd = tokio::process::Command::new("sh");
    cmd.arg("-c")
        .arg(&check.run)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    // SAFETY: setsid, signal, sigemptyset and sigprocmask are
    // async-signal-safe, which is all that may run between fork and exec.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            for sig in [
                libc::SIGHUP,
                libc::SIGINT,
                libc::SIGQUIT,
                libc::SIGTERM,
                libc::SIGPIPE,
            ] {
                libc::signal(sig, libc::SIG_DFL);
            }
            let mut none: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut none);
            libc::sigprocmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
            Ok(())
        });
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return could_not_run(format!("sh could not start: {e}")),
    };
    // Dropping this (a finished run, or a cancelled one) kills the group.
    let mut group = Group::new(child.id());
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return could_not_run("its output could not be captured".into());
    };
    let needle = check.expect.as_deref().map(str::as_bytes);
    let mut reading = std::pin::pin!(async {
        let (out, err) = tokio::join!(scan(stdout, needle, echo), scan(stderr, needle, echo));
        Ok::<bool, std::io::Error>(out? || err?)
    });

    let mut read = None;
    let waited = tokio::time::timeout(Duration::from_secs(check.timeout_secs.get()), async {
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
                    "a process it started outside its session still holds its output open".into(),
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

fn classify(status: ExitStatus, found: bool, duration_ms: u64) -> Result<Outcome, CouldNotRun> {
    let fail = |exit_code, note: Option<String>| {
        Ok(Outcome::Fail {
            exit_code,
            duration_ms,
            note,
        })
    };
    let could_not_run = |reason: String| Err(CouldNotRun { reason });
    match status.code() {
        Some(0) if found => Ok(Outcome::Pass { duration_ms }),
        Some(0) => fail(Some(0), Some("expected output missing".into())),
        Some(c @ (126 | 127)) => {
            could_not_run(format!("command not found or not executable (exit {c})"))
        }
        Some(c) => match c.checked_sub(128).and_then(stopped_from_outside) {
            Some(name) => could_not_run(format!("stopped by {name} (exit {c})")),
            None => fail(Some(c), None),
        },
        None => {
            let signal = signal_of(status);
            match signal.and_then(stopped_from_outside) {
                Some(name) => could_not_run(format!("sh was stopped by {name}")),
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
    let mut found = needle.is_none();
    let mut window: Vec<u8> = Vec::new();
    let mut buf = [0u8; 8192];
    let mut stderr = tokio::io::stderr();
    loop {
        let n = r.read(&mut buf).await?;
        if n == 0 {
            return Ok(found);
        }
        if echo {
            // Best effort: a closed stderr must not stop the check.
            let _ = stderr.write_all(&buf[..n]).await;
        }
        if let (false, Some(needle)) = (found, needle) {
            window.extend_from_slice(&buf[..n]);
            if memchr::memmem::find(&window, needle).is_some() {
                found = true;
                window = Vec::new();
            } else {
                let keep = needle.len().saturating_sub(1);
                window.drain(..window.len().saturating_sub(keep));
            }
        }
    }
}

/// Process groups of the checks running now, so a signal or a panic can stop
/// them all.
static RUNNING: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());

/// Kill every running check. For signal handlers and the panic hook.
pub fn stop_all() {
    let groups = std::mem::take(&mut *RUNNING.lock().unwrap_or_else(|e| e.into_inner()));
    for pid in groups {
        kill_group(pid);
    }
}

/// A check's process group; killed once, when the run ends either way.
struct Group(Option<u32>);

impl Group {
    fn new(pid: Option<u32>) -> Self {
        if let Some(pid) = pid {
            RUNNING
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(pid);
        }
        Self(pid)
    }

    fn stop(&mut self) {
        if let Some(pid) = self.0.take() {
            RUNNING
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&pid);
            kill_group(pid);
        }
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        self.stop();
    }
}

fn kill_group(pid: u32) {
    #[cfg(unix)]
    // SAFETY: killpg only sends a signal. ESRCH (group already gone) is the
    // normal case and is ignored.
    unsafe {
        libc::killpg(pid as libc::pid_t, libc::SIGKILL);
    }
    #[cfg(not(unix))]
    let _ = pid;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroU64;

    fn check(run: &str, expect: Option<&str>, timeout_secs: u64) -> Check {
        Check {
            id: "c".into(),
            run: run.into(),
            expect: expect.map(str::to_owned),
            timeout_secs: NonZeroU64::new(timeout_secs).unwrap(),
        }
    }

    async fn outcome(
        run: &str,
        expect: Option<&str>,
        timeout_secs: u64,
    ) -> Result<Outcome, CouldNotRun> {
        super::run(&check(run, expect, timeout_secs), Path::new("."), false).await
    }

    fn kind(o: &Result<Outcome, CouldNotRun>) -> &'static str {
        match o {
            Ok(Outcome::Pass { .. }) => "pass",
            Ok(Outcome::Fail { .. }) => "fail",
            Err(_) => "could not run",
        }
    }

    #[tokio::test]
    async fn results_map_to_pass_fail_or_could_not_run() {
        assert_eq!(kind(&outcome("true", None, 10).await), "pass");
        assert!(matches!(
            outcome("exit 3", None, 10).await,
            Ok(Outcome::Fail {
                exit_code: Some(3),
                ..
            })
        ));
        for missing in ["no-such-command-xyz", "./no-such-file", "sh -c 'exit 126'"] {
            let o = outcome(missing, None, 10).await;
            assert_eq!(kind(&o), "could not run", "{missing}");
        }
        let slow = outcome("sleep 5", None, 1).await;
        assert!(
            matches!(&slow, Err(c) if c.reason.contains("timed out")),
            "{slow:?}"
        );
        // Exit 0 without the expected output (e.g. zero tests ran) is a fail.
        let empty = outcome("echo 'running 0 tests'", Some("1 passed"), 10).await;
        assert!(
            matches!(&empty, Ok(Outcome::Fail { note: Some(n), .. }) if n == "expected output missing")
        );
        let on_stderr = outcome("echo '1 passed' >&2", Some("1 passed"), 10).await;
        assert_eq!(kind(&on_stderr), "pass");
    }

    /// A reader that returns the given chunks one read at a time.
    struct Chunks(Vec<Vec<u8>>);

    impl AsyncRead for Chunks {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            if !self.0.is_empty() {
                let chunk = self.0.remove(0);
                buf.put_slice(&chunk);
            }
            std::task::Poll::Ready(Ok(()))
        }
    }

    /// `left` bytes of `x`, then `tail`, produced as they are read.
    struct Endless {
        left: u64,
        tail: Option<Vec<u8>>,
    }

    impl AsyncRead for Endless {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            const X: [u8; 8192] = [b'x'; 8192];
            if self.left > 0 {
                let n = (buf.remaining() as u64).min(self.left).min(8192) as usize;
                buf.put_slice(&X[..n]);
                self.left -= n as u64;
            } else if let Some(t) = self.tail.take() {
                buf.put_slice(&t);
            }
            std::task::Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn output_is_scanned_not_kept() {
        // A needle split across reads is found.
        let split = Chunks(vec![b"1 pa".to_vec(), b"ssed\n".to_vec()]);
        assert!(scan(split, Some(b"1 passed"), false).await.unwrap());
        // Gigabytes of output finish without being kept.
        let huge = Endless {
            left: 512 << 20,
            tail: Some(b"the-end".to_vec()),
        };
        assert!(scan(huge, Some(b"the-end"), false).await.unwrap());
        let none = Chunks(vec![b"nothing here".to_vec()]);
        assert!(!scan(none, Some(b"the-end"), false).await.unwrap());
    }

    #[tokio::test]
    async fn checks_end_cleanly() {
        // A background child holding stdout open does not keep a finished
        // check waiting, and is killed when sh exits.
        let dir = crate::private_temp_dir("ov-check-").unwrap();
        let pidfile = dir.path().join("bg.pid");
        let started = Instant::now();
        let run = format!("sleep 30 & echo $! > {}; echo done", pidfile.display());
        let o = super::run(&check(&run, Some("done"), 20), dir.path(), false).await;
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

        // Stopped from outside: could not run, whether sh reports it as an
        // exit status or is itself the process that was signalled (sh may
        // exec its last command). A crash: fail.
        for sig in ["HUP", "INT", "KILL", "TERM"] {
            for form in [
                format!("sh -c 'kill -{sig} $$'; exit $?"),
                format!("sh -c 'kill -{sig} $$'"),
                format!("kill -{sig} $$"),
            ] {
                let o = outcome(&form, None, 10).await;
                assert_eq!(kind(&o), "could not run", "{form}: {o:?}");
            }
        }
        for crash in ["sh -c 'kill -SEGV $$'", "sh -c 'kill -SEGV $$'; exit $?"] {
            let o = outcome(crash, None, 10).await;
            assert_eq!(kind(&o), "fail", "{crash}: {o:?}");
        }
        // No controlling terminal: reading it fails at once.
        let started = Instant::now();
        let tty = outcome("read x < /dev/tty", None, 20).await;
        assert_eq!(kind(&tty), "fail", "{tty:?}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
