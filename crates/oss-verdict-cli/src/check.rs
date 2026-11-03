//! Run a check command and map its result to an Observation.
//!
//! - exit 0, with the `expect` text present when one is set: `pass`;
//! - exit 0 without the `expect` text, or any other exit code: `fail`;
//! - the command cannot be found or executed (126, 127), is killed by a
//!   signal, or times out: `error`, which the verdict rules treat as
//!   "could not observe" (unknown), never as a contradiction.

use crate::contract::Check;
use oss_verdict_schema::verdict::Observation;
use serde_json::{json, Value};
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub result: Observation,
    pub exit_code: Option<i32>,
    pub duration_ms: u64,
    /// Why the result is not a plain pass or fail.
    pub note: Option<&'static str>,
}

impl Outcome {
    /// The observation recorded with the evidence. Output is not stored.
    pub fn observation(&self) -> Value {
        let mut v = json!({
            "result": self.result,
            "exit_code": self.exit_code,
            "duration_ms": self.duration_ms,
        });
        if let Some(n) = self.note {
            v["note"] = n.into();
        }
        v
    }
}

pub async fn run(check: &Check, dir: &Path) -> Outcome {
    let start = Instant::now();
    let outcome = |result, exit_code, note| Outcome {
        result,
        exit_code,
        duration_ms: start.elapsed().as_millis() as u64,
        note,
    };
    let mut cmd = tokio::process::Command::new("sh");
    cmd.arg("-c")
        .arg(&check.run)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0); // so a timeout can stop everything the check started
    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(_) => return outcome(Observation::Error, None, Some("could not start sh")),
    };
    let pid = child.id();
    let waited = tokio::time::timeout(
        Duration::from_secs(check.timeout_secs),
        child.wait_with_output(),
    )
    .await;
    let out = match waited {
        Ok(Ok(out)) => out,
        Ok(Err(_)) => return outcome(Observation::Error, None, Some("could not run")),
        Err(_) => {
            kill_group(pid);
            return outcome(Observation::Error, None, Some("timed out"));
        }
    };
    match out.status.code() {
        Some(0) => {
            let found = check.expect.as_deref().is_none_or(|want| {
                String::from_utf8_lossy(&out.stdout).contains(want)
                    || String::from_utf8_lossy(&out.stderr).contains(want)
            });
            if found {
                outcome(Observation::Pass, Some(0), None)
            } else {
                outcome(Observation::Fail, Some(0), Some("expected output missing"))
            }
        }
        Some(c @ (126 | 127)) => outcome(
            Observation::Error,
            Some(c),
            Some("command not found or not executable"),
        ),
        Some(c) => outcome(Observation::Fail, Some(c), None),
        None => outcome(Observation::Error, None, Some("killed by a signal")),
    }
}

#[cfg(unix)]
fn kill_group(pid: Option<u32>) {
    if let Some(pid) = pid {
        let _ = std::process::Command::new("kill")
            .args(["-KILL", &format!("-{pid}")])
            .status();
    }
}

#[cfg(not(unix))]
fn kill_group(_: Option<u32>) {}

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

    async fn result(run: &str, expect: Option<&str>, timeout_secs: u64) -> Outcome {
        super::run(&check(run, expect, timeout_secs), Path::new(".")).await
    }

    #[tokio::test]
    async fn check_results_map_to_observations() {
        use Observation::{Error, Fail, Pass};
        assert_eq!(result("true", None, 10).await.result, Pass);
        let failed = result("exit 3", None, 10).await;
        assert_eq!((failed.result, failed.exit_code), (Fail, Some(3)));
        // Could not run: unknown, never a contradiction.
        assert_eq!(result("no-such-command-xyz", None, 10).await.result, Error);
        let slow = result("sleep 5", None, 1).await;
        assert_eq!((slow.result, slow.note), (Error, Some("timed out")));
        // Exit 0 without the expected output (e.g. zero tests ran) is a fail.
        let empty = result("echo 'running 0 tests'", Some("1 passed"), 10).await;
        assert_eq!(
            (empty.result, empty.note),
            (Fail, Some("expected output missing"))
        );
        assert_eq!(
            result("echo '1 passed' >&2", Some("1 passed"), 10)
                .await
                .result,
            Pass
        );
    }
}
