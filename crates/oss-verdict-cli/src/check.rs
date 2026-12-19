//! Run a check and classify what happened.
//!
//! A check is `sh -c <run>` in the project directory, and its result is the
//! exit status sh reports. sh is found only in PATH directories outside the
//! files being judged (see [`Tools`]), so they cannot supply it. The check's
//! own commands may come from absolute PATH directories inside them (an
//! activated `.venv`); the verdict then names those directories.
//!
//! - exit 0, with the `expect` text in its output when one is set: **pass**;
//! - exit 0 without the `expect` text, or any other status not listed below:
//!   **fail**. A crash (for example SIGSEGV) is a fail;
//! - sh cannot start, the command is missing or not executable (126, 127), it
//!   times out, or it is stopped by SIGHUP, SIGINT, SIGKILL or SIGTERM (or
//!   exits 129, 130, 137 or 143, which is how sh reports those): it **could
//!   not run**. That can be the files (a hang, a deleted script) or this
//!   machine, so nothing is recorded for it. On Windows sh also exits 127
//!   for a command that crashed in a way it cannot report, and sh that ends
//!   without reporting a status at all (a Windows status, such as a missing
//!   DLL) could not run either.
//!
//! A pipeline's status is its last command's, as POSIX sh defines. Set
//! `expect` when an earlier stage could fail unseen.
//!
//! On Unix each check runs in a session of its own, with default signal
//! handling whatever the CLI inherited, and no controlling terminal (so
//! reading `/dev/tty` fails at once instead of hanging). When sh exits, the
//! rest of its process group is killed.
//!
//! On Windows, sh is the first `sh.exe` there, else the one in the Git for
//! Windows install of a `git` there. Each check runs in a job object of
//! its own, with a hidden console of its own (a Windows program that reads
//! keys from it waits until the check's timeout), and when sh exits the rest
//! of the job is killed.
//!
//! Output is scanned for `expect` as it arrives, and only its last lines are
//! kept ([`TAIL_LINES`], within [`TAIL_BYTES`]): a check that fails has them
//! in its observation as `output_tail`, except for measurement checks, which
//! only record the structured data. When output is shown, it goes to
//! stderr a whole line at a time, each line tagged with the check's id, so
//! the lines of checks running together never mix.

use crate::contract::Check;
use crate::tools::Tools;
use oss_verdict_schema::verdict::Observation;
use serde_json::{json, Value};
use std::collections::{BTreeSet, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt};

/// The runner semantics recorded as each piece of evidence's
/// `procedure_version`. Bump it when the classification above changes.
pub const PROCEDURE_VERSION: &str = "sh-check/1";
/// Semantics for checks opting in to unavailable evidence or measurements.
pub const EVIDENCE_PROCEDURE_VERSION: &str = "sh-check/2";

/// How long output may stay open after sh exits and its group is killed.
const OUTPUT_GRACE: Duration = Duration::from_secs(5);

/// The longest line shown whole. A longer one is shown in pieces of this
/// size, so a line without an end never fills memory.
const LINE_MAX: usize = 64 * 1024;

/// How many of the last lines of a check's output are kept.
pub const TAIL_LINES: usize = 50;

/// The most bytes of output kept, newlines between the lines included. Lines
/// are dropped from the start until the rest fits, and a single line longer
/// than this loses its start.
pub const TAIL_BYTES: usize = 16 * 1024;

/// Which of a check's output goes to stderr.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Show {
    /// None of it.
    Nothing,
    /// Every line, as it ends.
    All,
    /// Only the last lines of a check that failed or could not run, once it
    /// has ended.
    Failed,
}

/// An observation of the files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Pass {
        duration_ms: u64,
        measurement: Option<Value>,
    },
    Unavailable {
        exit_code: i32,
        duration_ms: u64,
        reason: &'static str,
    },
    Fail {
        /// `None` when sh itself was killed by a signal.
        exit_code: Option<i32>,
        duration_ms: u64,
        /// Why it failed, when the exit status alone does not say.
        note: Option<String>,
        /// The last lines it printed (see [`TAIL_LINES`]); `None` when it
        /// printed nothing.
        output_tail: Option<String>,
        measurement: Option<Value>,
    },
}

/// Nothing was observed about the files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CouldNotRun {
    pub reason: String,
}

impl Outcome {
    /// The observation recorded as evidence. `jobs` is how many checks the
    /// run allowed at once.
    pub fn observation(&self, jobs: usize) -> Value {
        let mut v = self.observed();
        v["jobs"] = jobs.into();
        v
    }

    fn observed(&self) -> Value {
        match self {
            Self::Pass {
                duration_ms,
                measurement,
            } => {
                let mut v = json!({"result": Observation::Pass, "exit_code": 0, "duration_ms": duration_ms});
                if let Some(m) = measurement {
                    v["measurement"] = m.clone();
                }
                v
            }
            Self::Unavailable {
                exit_code,
                duration_ms,
                reason,
            } => json!({
                "result": Observation::Skip, "exit_code": exit_code, "duration_ms": duration_ms,
                "note": reason, "reason_code": "evidence_unavailable"
            }),
            Self::Fail {
                exit_code,
                duration_ms,
                note,
                output_tail,
                measurement,
            } => {
                let mut v = json!({
                    "result": Observation::Fail, "exit_code": exit_code, "duration_ms": duration_ms,
                });
                if let Some(m) = measurement {
                    v["measurement"] = m.clone();
                }
                if let Some(n) = note {
                    v["note"] = n.as_str().into();
                }
                if let Some(t) = output_tail {
                    v["output_tail"] = t.as_str().into();
                }
                v
            }
        }
    }
}

/// The `sh` that runs checks on the files `tools` was made for: the first in
/// a PATH directory outside them.
#[cfg(unix)]
pub fn sh(tools: &Tools) -> crate::Result<PathBuf> {
    tools.find("sh").next().ok_or_else(|| {
        crate::Error::Local(
            "checks run in sh, and there is none in an absolute directory on PATH outside the \
             files being judged. Add the folder that holds it, usually /bin. Nothing was \
             recorded."
                .into(),
        )
    })
}

/// The `sh` that runs checks on the files `tools` was made for: the first
/// `sh.exe` in a PATH directory outside them, else `bin\sh.exe` in the Git
/// for Windows install of a `git.exe` found the same way.
#[cfg(windows)]
pub fn sh(tools: &Tools) -> crate::Result<PathBuf> {
    let found = tools.find("sh.exe").next().or_else(|| {
        tools
            .find("git.exe")
            .find_map(|git| git_for_windows_sh(&git).filter(|sh| tools.outside(sh)))
    });
    found.ok_or_else(|| {
        crate::Error::Local(
            "checks run in sh, and there is none on PATH or with git outside the judged files. \
             Install Git for Windows, which includes it, or run verdict in WSL. Nothing \
             was recorded."
                .into(),
        )
    })
}

/// `bin\sh.exe` of the Git for Windows install that `git` is part of: `git`
/// is in its `cmd\`, or in `mingw64\bin\` (`clangarm64\bin\` on Arm). (Its
/// `bin\` holds sh too, so a git there is never reached here.) The install
/// must have the full sh in `usr\bin\`, so a stray `bin\sh.exe` above some
/// other git is never taken for it.
#[cfg(windows)]
fn git_for_windows_sh(git: &Path) -> Option<PathBuf> {
    let named = |p: &Path, names: &[&str]| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| names.iter().any(|m| n.eq_ignore_ascii_case(m)))
    };
    let dir = git.parent()?;
    let up = dir.parent()?;
    let install = if named(dir, &["cmd"]) {
        up
    } else if named(dir, &["bin"]) && named(up, &["mingw64", "clangarm64"]) {
        up.parent()?
    } else {
        return None;
    };
    let sh = install.join(r"bin\sh.exe");
    (sh.is_file() && install.join(r"usr\bin\sh.exe").is_file()).then_some(sh)
}

/// The prefix of the variables oss-verdict reads its own settings from: the
/// store's URL, the service's token and the rest. A check runs the files'
/// code, so it gets none of them, whatever the name after the prefix.
pub const OWN_VARS: &str = "OSS_VERDICT_";

/// Whether `name` is one of [`OWN_VARS`]. Windows reads a variable's name in
/// any case.
fn is_own_var(name: &std::ffi::OsStr) -> bool {
    let name = name.to_string_lossy();
    match name.get(..OWN_VARS.len()) {
        Some(start) if cfg!(windows) => start.eq_ignore_ascii_case(OWN_VARS),
        Some(start) => start == OWN_VARS,
        None => false,
    }
}

/// Run `check` in `dir` with `sh` (from [`sh`]), with the PATH `tools` gives
/// checks (see [`Tools::check_path`]) and without oss-verdict's own
/// variables ([`OWN_VARS`]). Its output goes to stderr as `show` says, each
/// line tagged with the check's id. Only ordinary failures retain an output tail.
pub async fn run(
    tools: &Tools,
    sh: &Path,
    check: &Check,
    dir: &Path,
    show: Show,
) -> Result<Outcome, CouldNotRun> {
    let tail = Mutex::new(Tail::default());
    let mut ran = run_keeping(tools, sh, check, dir, show == Show::All, &tail).await;
    let tail = tail.into_inner().unwrap_or_else(|e| e.into_inner());
    if !check.measurement {
        if let Ok(Outcome::Fail { output_tail, .. }) = &mut ran {
            *output_tail = tail.text();
        }
    }
    if show == Show::Failed && !matches!(ran, Ok(Outcome::Pass { .. })) {
        self::show(tail.shown(&check.id)).await;
    }
    ran
}

/// [`run`], with every line of the output shown as it ends when `echo`, and
/// the last of them kept in `tail`.
async fn run_keeping(
    tools: &Tools,
    sh: &Path,
    check: &Check,
    dir: &Path,
    echo: bool,
    tail: &Mutex<Tail>,
) -> Result<Outcome, CouldNotRun> {
    let start = Instant::now();
    let could_not_run = |reason: String| Err(CouldNotRun { reason });
    let measurement_dir = if check.measurement {
        Some(tempfile::tempdir().map_err(|e| CouldNotRun {
            reason: format!("could not create measurement directory: {e}"),
        })?)
    } else {
        None
    };
    let measurement_path = measurement_dir
        .as_ref()
        .map(|d| d.path().join("measurement.json"));
    let mut cmd = tokio::process::Command::new(sh);
    if let Some(path) = &measurement_path {
        cmd.env("VERDICT_MEASUREMENT_PATH", path);
    } else {
        cmd.env_remove("VERDICT_MEASUREMENT_PATH");
    }
    cmd.arg("-c");
    #[cfg(unix)]
    cmd.arg(&check.run);
    // Windows passes one command line, which Git for Windows' sh splits
    // itself: unquoted text splits at newlines and expands wildcards and
    // `~`, so the run text is always quoted, the way sh reads it back. It
    // reads quotes only while it expands wildcards, so `noglob` is taken out
    // of $MSYS for it.
    #[cfg(windows)]
    {
        cmd.raw_arg(quoted(&check.run));
        if let Some(msys) = std::env::var_os("MSYS") {
            let msys = msys.to_string_lossy().into_owned();
            let kept: Vec<&str> = msys.split(' ').filter(|o| *o != "noglob").collect();
            cmd.env("MSYS", kept.join(" "));
        }
    }
    cmd.env("PATH", tools.check_path());
    cmd.current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    isolate(&mut cmd);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return could_not_run(format!("{} could not start: {e}", sh.display())),
    };
    // Dropping this (a finished run, or a cancelled one) kills the group.
    let mut group = match Group::new(&child) {
        Ok(g) => g,
        Err(e) => {
            return could_not_run(format!(
                "{} could not be started in a group of its own: {e}",
                sh.display()
            ))
        }
    };
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return could_not_run("its output could not be captured".into());
    };
    let needle = check.expect.as_deref().map(str::as_bytes);
    let lines = || Some(Lines::new(&check.id, echo, tail));
    let mut reading = std::pin::pin!(async {
        let (out, err) = tokio::join!(scan(stdout, needle, lines()), scan(stderr, needle, lines()));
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
    let dropped = tools.dropped();
    if let Some(code) = check.unavailable_exit {
        if matches!(ended(status), Ended::Code(c) if c == i32::from(code)) {
            return Ok(Outcome::Unavailable {
                exit_code: i32::from(code),
                duration_ms: start.elapsed().as_millis() as u64,
                reason: "The check could not obtain required evidence.",
            });
        }
    }
    let mut outcome = classify(
        sh,
        status,
        found,
        start.elapsed().as_millis() as u64,
        dropped.as_deref(),
    )?;
    if let Some(path) = measurement_path {
        let measurement = read_measurement(&path);
        match (&mut outcome, measurement) {
            (
                Outcome::Pass {
                    measurement: slot, ..
                }
                | Outcome::Fail {
                    measurement: slot, ..
                },
                Some(value),
            ) => *slot = Some(value),
            (Outcome::Pass { duration_ms, .. }, None) => {
                return Ok(Outcome::Unavailable {
                    exit_code: 0,
                    duration_ms: *duration_ms,
                    reason: "The required measurement was missing or invalid.",
                })
            }
            _ => {}
        }
    }
    Ok(outcome)
}

/// `arg` in double quotes, with a backslash before each `"` and `\`: inside
/// quotes, Git for Windows' sh reads `\"` as `"` and `\\` as `\`.
#[cfg(windows)]
fn quoted(arg: &str) -> String {
    let mut out = String::from('"');
    for c in arg.chars() {
        if matches!(c, '"' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// Read only a small, regular file with a fixed schema; never capture check output.
fn read_measurement(path: &Path) -> Option<Value> {
    use std::io::Read;
    if !std::fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Open a reparse point itself, never its target.
        options.custom_flags(0x0020_0000);
    }
    let mut file = options.open(path).ok()?;
    let meta = file.metadata().ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return None;
        }
    }
    if !meta.is_file() || meta.len() > 4096 {
        return None;
    }
    let mut bytes = Vec::new();
    (&mut file).take(4097).read_to_end(&mut bytes).ok()?;
    if bytes.len() > 4096 {
        return None;
    }
    let m: Measurement = serde_json::from_slice(&bytes).ok()?;
    if !m.baseline_ms.is_finite()
        || m.baseline_ms <= 0.0
        || m.baseline_ms > 1e12
        || !m.candidate_ms.is_finite()
        || m.candidate_ms < 0.0
        || m.candidate_ms > 1e12
        || !m.threshold_ratio.is_finite()
        || m.threshold_ratio <= 0.0
        || m.threshold_ratio > 1e6
        || m.samples == 0
        || m.samples > 1_000_000
    {
        return None;
    }
    serde_json::to_value(m).ok()
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Measurement {
    baseline_ms: f64,
    candidate_ms: f64,
    threshold_ratio: f64,
    samples: u32,
    provenance: MeasurementProvenance,
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum MeasurementProvenance {
    Synthetic,
    Benchmark,
}

/// What sh's `status` means. `dropped` says which PATH entries the check
/// did not get (see [`Tools::dropped`]), for a command that was not found.
fn classify(
    sh: &Path,
    status: ExitStatus,
    found: bool,
    duration_ms: u64,
    dropped: Option<&str>,
) -> Result<Outcome, CouldNotRun> {
    let fail = |exit_code, note: Option<String>| {
        Ok(Outcome::Fail {
            exit_code,
            duration_ms,
            note,
            output_tail: None,
            measurement: None,
        })
    };
    let could_not_run = |reason: String| Err(CouldNotRun { reason });
    match ended(status) {
        Ended::Code(0) if found => Ok(Outcome::Pass {
            duration_ms,
            measurement: None,
        }),
        Ended::Code(0) => fail(Some(0), Some("expected output missing".into())),
        Ended::Code(c @ (126 | 127)) => could_not_run(format!(
            "command not found or not executable{} (exit {c}){}",
            if c == 127 { ALSO_127 } else { "" },
            dropped
                .filter(|_| c == 127)
                .map(|d| format!("; {d}"))
                .unwrap_or_default()
        )),
        Ended::Code(c) => match c.checked_sub(128).and_then(stopped_from_outside) {
            Some(name) => could_not_run(format!("stopped by {name} (exit {c})")),
            None => fail(Some(c), None),
        },
        Ended::Signal(signal) => match signal.and_then(stopped_from_outside) {
            Some(name) => could_not_run(format!("{} was stopped by {name}", sh.display())),
            None => fail(
                None,
                Some(match signal {
                    Some(s) => format!("killed by signal {s}"),
                    None => "ended without an exit status".into(),
                }),
            ),
        },
        #[cfg(windows)]
        Ended::Unreported(code) => could_not_run(format!(
            "{} ended without reporting a status ({code:#010X})",
            sh.display()
        )),
    }
}

/// On Windows sh also reports 127 for a command that ended with a status it
/// cannot map to a signal, such as a crash.
const ALSO_127: &str = if cfg!(windows) {
    ", or it ended with a status sh cannot report, such as a crash"
} else {
    ""
};

/// How sh ended, as it reported it.
enum Ended {
    Code(i32),
    /// Stopped by this signal; `None` if the system says neither.
    Signal(Option<i32>),
    /// It ended before it could report a status: this Windows status is
    /// the system's (a missing DLL, say) or whoever ended it.
    #[cfg(windows)]
    Unreported(u32),
}

#[cfg(unix)]
fn ended(status: ExitStatus) -> Ended {
    use std::os::unix::process::ExitStatusExt;
    match status.code() {
        Some(c) => Ended::Code(c),
        None => Ended::Signal(status.signal()),
    }
}

/// Git for Windows' sh reports its death by signal N to a Windows parent as
/// N << 8. A status with the top bit set never came from sh.
#[cfg(windows)]
fn ended(status: ExitStatus) -> Ended {
    let code = status.code().map_or(u32::MAX, |c| c as u32);
    match code {
        0x8000_0000.. => Ended::Unreported(code),
        0x100..=0xffff if code & 0xff == 0 => Ended::Signal(Some(((code >> 8) & 0x7f) as i32)),
        _ => Ended::Code(code as i32),
    }
}

/// Signals another process sends to stop a run. Their numbers are the same
/// on Linux, macOS and in Git for Windows' sh.
fn stopped_from_outside(signal: i32) -> Option<&'static str> {
    match signal {
        1 => Some("SIGHUP"),
        2 => Some("SIGINT"),
        9 => Some("SIGKILL"),
        15 => Some("SIGTERM"),
        _ => None,
    }
}

/// Read to the end, reporting whether `needle` appeared. Keeps at most
/// `needle.len() - 1` bytes, plus the line being read when the output is cut
/// into `lines`, so output size never matters.
async fn scan(
    mut r: impl AsyncRead + Unpin,
    needle: Option<&[u8]>,
    mut lines: Option<Lines<'_>>,
) -> std::io::Result<bool> {
    let mut found = needle.is_none();
    let mut window: Vec<u8> = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = r.read(&mut buf).await?;
        if n == 0 {
            if let Some(lines) = &mut lines {
                show(lines.end()).await;
            }
            return Ok(found);
        }
        if let Some(lines) = &mut lines {
            show(lines.add(&buf[..n])).await;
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

/// The last lines of a check's output, from both of its streams in the order
/// their lines were read: at most [`TAIL_LINES`] lines and [`TAIL_BYTES`] bytes.
#[derive(Debug, Default)]
struct Tail {
    lines: VecDeque<String>,
    /// The bytes of `lines`, with a newline after each.
    bytes: usize,
    /// How many lines the check printed.
    printed: u64,
}

impl Tail {
    /// The check printed `line`. Bytes that are not UTF-8 are kept as U+FFFD.
    fn push(&mut self, line: &[u8]) {
        self.printed += 1;
        let line = String::from_utf8_lossy(line);
        // Room for the line and its newline; never cut inside a character.
        let mut start = line.len().saturating_sub(TAIL_BYTES - 1);
        while !line.is_char_boundary(start) {
            start += 1;
        }
        let line = line[start..].to_owned();
        self.bytes += line.len() + 1;
        self.lines.push_back(line);
        while self.lines.len() > TAIL_LINES || self.bytes > TAIL_BYTES {
            let Some(dropped) = self.lines.pop_front() else {
                break;
            };
            self.bytes -= dropped.len() + 1;
        }
    }

    /// The kept lines as one text, with a newline between them; `None` when
    /// the check printed nothing.
    fn text(&self) -> Option<String> {
        (self.printed > 0).then(|| Vec::from_iter(self.lines.iter().map(String::as_str)).join("\n"))
    }

    /// What is shown of check `id` that did not pass: its kept lines, each
    /// after the id in brackets, under a line saying how many earlier ones
    /// were left out, if any were.
    fn shown(&self, id: &str) -> Vec<u8> {
        let mut out = String::new();
        let left_out = self.printed - self.lines.len() as u64;
        if self.printed == 0 {
            out = format!("{}: {id} printed nothing\n", crate::command::name());
        } else if left_out > 0 {
            let kept = self.lines.len();
            out = format!(
                "{}: {id}: {left_out} earlier {} of its output not shown; the last \
                 {kept} follow\n",
                crate::command::name(),
                if left_out == 1 { "line" } else { "lines" },
            );
        }
        for line in &self.lines {
            out += &format!("[{id}] {line}\n");
        }
        out.into_bytes()
    }
}

/// One stream of a check's output, cut into lines. Each is kept in `tail`
/// and, when `shown`, shown on a line of its own, after the check's id in
/// brackets.
struct Lines<'a> {
    id: &'a str,
    shown: bool,
    tail: &'a Mutex<Tail>,
    /// The line so far: at most [`LINE_MAX`] bytes.
    part: Vec<u8>,
}

impl<'a> Lines<'a> {
    fn new(id: &'a str, shown: bool, tail: &'a Mutex<Tail>) -> Self {
        Self {
            id,
            shown,
            tail,
            part: Vec::new(),
        }
    }

    /// Take the next `bytes` of output; returns the lines they end, ready
    /// to show, when they are shown.
    fn add(&mut self, mut bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        while !bytes.is_empty() {
            let room = LINE_MAX - self.part.len();
            // A newline right after `room` bytes ends a line of LINE_MAX.
            match memchr::memchr(b'\n', &bytes[..bytes.len().min(room + 1)]) {
                Some(end) => {
                    self.part.extend_from_slice(&bytes[..end]);
                    self.line(&mut out);
                    bytes = &bytes[end + 1..];
                }
                None if bytes.len() <= room => {
                    self.part.extend_from_slice(bytes);
                    break;
                }
                None => {
                    self.part.extend_from_slice(&bytes[..room]);
                    self.line(&mut out);
                    bytes = &bytes[room..];
                }
            }
        }
        out
    }

    /// At the end of the output: a last line without a newline, if any.
    fn end(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        if !self.part.is_empty() {
            self.line(&mut out);
        }
        out
    }

    /// Keep the line so far in the tail and, when shown, move it to `out`,
    /// tagged.
    fn line(&mut self, out: &mut Vec<u8>) {
        self.tail
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(&self.part);
        if !self.shown {
            self.part.clear();
            return;
        }
        out.push(b'[');
        out.extend_from_slice(self.id.as_bytes());
        out.extend_from_slice(b"] ");
        out.append(&mut self.part);
        out.push(b'\n');
    }
}

/// Write whole lines to stderr, and wait until they are written. They are
/// written off the async runtime while holding stderr's lock, so the lines of
/// checks running together, and the run's progress, never mix, and a writer
/// waiting for the lock never waits on a task that is not being polled.
pub(crate) async fn show(lines: Vec<u8>) {
    if lines.is_empty() {
        return;
    }
    // Best effort: a closed stderr must not stop the check.
    let _ = tokio::task::spawn_blocking(move || {
        let mut stderr = std::io::stderr().lock();
        let _ = stderr.write_all(&lines).and_then(|()| stderr.flush());
    })
    .await;
}

/// Groups of the checks running now, so a signal or a panic can stop them
/// all.
static RUNNING: Mutex<BTreeSet<group::Id>> = Mutex::new(BTreeSet::new());

/// Kill every running check. For signal handlers and the panic hook.
pub fn stop_all() {
    let groups = std::mem::take(&mut *RUNNING.lock().unwrap_or_else(|e| e.into_inner()));
    for id in groups {
        group::kill(id);
    }
}

/// Put each explicit probe or check in its own process group.
pub(crate) fn isolate(cmd: &mut tokio::process::Command) {
    for (name, _) in std::env::vars_os() {
        if is_own_var(&name) {
            cmd.env_remove(name);
        }
    }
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
    #[cfg(windows)]
    cmd.creation_flags(group::CREATION_FLAGS);
}

/// A check's process group (a job object on Windows); killed once, when the
/// run ends either way.
pub(crate) struct Group(Option<group::Id>);

impl Group {
    pub(crate) fn new(child: &tokio::process::Child) -> std::io::Result<Self> {
        let id = group::of(child)?;
        if let Some(id) = id {
            RUNNING.lock().unwrap_or_else(|e| e.into_inner()).insert(id);
        }
        Ok(Self(id))
    }

    fn stop(&mut self) {
        if let Some(id) = self.0.take() {
            // Unless `stop_all` took it first, and killed it.
            let mine = RUNNING
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&id);
            if mine {
                group::kill(id);
            }
        }
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(unix)]
mod group {
    /// The check's process group id: its pid, as it leads a session of its
    /// own.
    pub type Id = u32;

    pub fn of(child: &tokio::process::Child) -> std::io::Result<Option<Id>> {
        Ok(child.id())
    }

    pub fn kill(pid: Id) {
        // SAFETY: killpg only sends a signal. ESRCH (group already gone) is
        // the normal case and is ignored.
        unsafe {
            libc::killpg(pid as libc::pid_t, libc::SIGKILL);
        }
    }
}

#[cfg(windows)]
mod group {
    use std::io::{Error, Result};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Threading::{
        OpenThread, ResumeThread, CREATE_NO_WINDOW, CREATE_SUSPENDED, THREAD_SUSPEND_RESUME,
    };

    /// The handle of the check's job object, which holds every process the
    /// check starts.
    pub type Id = usize;

    /// sh starts suspended, so it cannot start anything before it is in its
    /// job, and with a console of its own, so Ctrl-C and Ctrl-Break reach
    /// only the CLI, which then stops it.
    pub const CREATION_FLAGS: u32 = CREATE_SUSPENDED | CREATE_NO_WINDOW;

    /// Put the suspended `child` in a new job, then let it run. Closing the
    /// job's last handle kills it too, so checks die with the CLI however it
    /// ends.
    pub fn of(child: &tokio::process::Child) -> Result<Option<Id>> {
        let (Some(pid), Some(process)) = (child.id(), child.raw_handle()) else {
            return Err(Error::other("sh ended before it started"));
        };
        // SAFETY: Win32 calls on the job, which this owns, and on the
        // process handle `child` holds open.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return Err(Error::last_os_error());
            }
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let set = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                std::ptr::from_ref(&limits).cast(),
                size_of_val(&limits) as u32,
            ) != 0
                && AssignProcessToJobObject(job, process) != 0;
            let started = if set {
                resume(pid)
            } else {
                Err(Error::last_os_error())
            };
            if let Err(e) = started {
                CloseHandle(job);
                return Err(e);
            }
            Ok(Some(job as Id))
        }
    }

    /// Resume the threads of process `pid`; a process created suspended has
    /// one.
    fn resume(pid: u32) -> Result<()> {
        let (mut resumed, mut failed) = (false, None);
        // SAFETY: Win32 calls on the snapshot and thread handles this opens
        // and closes.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return Err(Error::last_os_error());
            }
            let mut t = THREADENTRY32 {
                dwSize: size_of::<THREADENTRY32>() as u32,
                ..Default::default()
            };
            let mut more = Thread32First(snapshot, &mut t) != 0;
            while more {
                if t.th32OwnerProcessID == pid {
                    let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, t.th32ThreadID);
                    if thread.is_null() {
                        failed = Some(Error::last_os_error());
                    } else {
                        match ResumeThread(thread) {
                            u32::MAX => failed = Some(Error::last_os_error()),
                            _ => resumed = true,
                        }
                        CloseHandle(thread);
                    }
                }
                more = Thread32Next(snapshot, &mut t) != 0;
            }
            CloseHandle(snapshot);
        }
        match (resumed, failed) {
            (true, _) => Ok(()),
            (false, Some(e)) => Err(Error::new(e.kind(), format!("resuming it failed: {e}"))),
            (false, None) => Err(Error::other("its thread was not found to resume it")),
        }
    }

    pub fn kill(job: Id) {
        // SAFETY: `job` is a handle from `of`, closed only here, once.
        // Exit 137 is how sh reports a SIGKILL, so it reads as "could not
        // run" if it is ever seen.
        unsafe {
            TerminateJobObject(job as HANDLE, 137);
            CloseHandle(job as HANDLE);
        }
    }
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
            unavailable_exit: None,
            measurement: false,
            timeout_secs: NonZeroU64::new(timeout_secs).unwrap(),
            files: Vec::new(),
            inputs: Vec::new(),
        }
    }

    async fn outcome(
        run: &str,
        expect: Option<&str>,
        timeout_secs: u64,
    ) -> Result<Outcome, CouldNotRun> {
        let tools = Tools::for_files(Path::new(".")).unwrap();
        let sh = sh(&tools).unwrap();
        super::run(
            &tools,
            &sh,
            &check(run, expect, timeout_secs),
            Path::new("."),
            Show::Nothing,
        )
        .await
    }

    fn kind(o: &Result<Outcome, CouldNotRun>) -> &'static str {
        match o {
            Ok(Outcome::Pass { .. }) => "pass",
            Ok(Outcome::Fail { .. }) => "fail",
            Ok(Outcome::Unavailable { .. }) => "unavailable",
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

    #[test]
    fn only_the_last_lines_are_kept() {
        let mut t = Tail::default();
        assert_eq!(t.text(), None);
        assert_eq!(t.shown("c"), b"oss-verdict: c printed nothing\n");
        for i in 1..=TAIL_LINES {
            t.push(format!("l{i}").as_bytes());
        }
        let all = t.text().unwrap();
        assert_eq!(all.lines().count(), TAIL_LINES);
        assert!(
            all.starts_with("l1\nl2\n") && all.ends_with("\nl50"),
            "{all}"
        );
        assert!(t.shown("c").starts_with(b"[c] l1\n[c] l2\n"));
        // One more line drops the first, and what is shown says so.
        t.push(b"l51");
        let kept = t.text().unwrap();
        assert!(
            kept.starts_with("l2\n") && kept.ends_with("\nl51"),
            "{kept}"
        );
        let shown = String::from_utf8(t.shown("c")).unwrap();
        assert!(
            shown.starts_with(
                "oss-verdict: c: 1 earlier line of its output not shown; the last 50 follow\n\
                 [c] l2\n"
            ),
            "{shown}"
        );
        assert!(shown.ends_with("[c] l51\n"), "{shown}");
        // An empty line is a line, and bytes that are not UTF-8 are kept as
        // U+FFFD.
        let mut t = Tail::default();
        t.push(b"");
        t.push(b"a\xffb");
        assert_eq!(t.text().unwrap(), "\na\u{fffd}b");
    }

    #[test]
    fn the_kept_lines_fit_in_the_byte_limit() {
        // Earlier lines go until the rest fits.
        let mut t = Tail::default();
        let line = "x".repeat(1023);
        for _ in 0..40 {
            t.push(line.as_bytes());
        }
        assert_eq!(t.lines.len(), 16);
        assert_eq!(t.text().unwrap().len(), TAIL_BYTES - 1);
        assert!(String::from_utf8(t.shown("c"))
            .unwrap()
            .starts_with("oss-verdict: c: 24 earlier lines of its output not shown; the last 16 "));
        // A line longer than the limit loses its start, never part of a
        // character, and is then the only one kept.
        t.push(format!("{}end", "\u{e9}".repeat(TAIL_BYTES)).as_bytes());
        let kept = t.text().unwrap();
        assert_eq!(t.lines.len(), 1);
        assert!(kept.len() < TAIL_BYTES && kept.len() + 2 >= TAIL_BYTES);
        assert!(kept.starts_with('\u{e9}') && kept.ends_with("\u{e9}end"));
        t.push(b"next");
        assert_eq!(
            t.lines.len(),
            1,
            "the long line no longer fits beside another"
        );
        assert_eq!(t.text().unwrap(), "next");
    }

    #[tokio::test]
    async fn a_failed_check_carries_its_last_lines_and_a_passing_one_none() {
        let print = "i=1; while [ $i -le 60 ]; do echo o$i; i=$((i + 1)); done";
        let failed = outcome(&format!("{print}; exit 1"), None, 10).await;
        let Ok(Outcome::Fail {
            output_tail: Some(tail),
            ..
        }) = &failed
        else {
            panic!("{failed:?}");
        };
        let lines: Vec<&str> = tail.lines().collect();
        assert_eq!(lines.len(), TAIL_LINES);
        assert_eq!((lines[0], lines[49]), ("o11", "o60"));
        let observed = failed.as_ref().unwrap().observation(1);
        assert_eq!(observed["output_tail"], tail.as_str());
        // Both streams, and a last line without a newline.
        let both = outcome("echo out; echo err >&2; printf last; exit 1", None, 10).await;
        let Ok(Outcome::Fail {
            output_tail: Some(tail),
            ..
        }) = &both
        else {
            panic!("{both:?}");
        };
        let mut lines: Vec<&str> = tail.lines().collect();
        lines.sort_unstable();
        assert_eq!(lines, ["err", "last", "out"]);

        let silent = outcome("exit 1", None, 10).await.unwrap();
        assert!(matches!(
            silent,
            Outcome::Fail {
                output_tail: None,
                ..
            }
        ));
        assert!(silent.observation(1).get("output_tail").is_none());
        let missing = outcome("echo 'running 0 tests'", Some("1 passed"), 10).await;
        assert!(matches!(
            &missing,
            Ok(Outcome::Fail { output_tail: Some(t), .. }) if t == "running 0 tests"
        ));
        let passed = outcome(print, None, 10).await.unwrap();
        assert!(matches!(passed, Outcome::Pass { .. }));
        assert!(passed.observation(1).get("output_tail").is_none());
    }

    #[tokio::test]
    async fn output_is_scanned_not_kept() {
        // A needle split across reads is found.
        let split = Chunks(vec![b"1 pa".to_vec(), b"ssed\n".to_vec()]);
        assert!(scan(split, Some(b"1 passed"), None).await.unwrap());
        // Gigabytes of output finish without being kept.
        let huge = Endless {
            left: 512 << 20,
            tail: Some(b"the-end".to_vec()),
        };
        assert!(scan(huge, Some(b"the-end"), None).await.unwrap());
        let none = Chunks(vec![b"nothing here".to_vec()]);
        assert!(!scan(none, Some(b"the-end"), None).await.unwrap());
    }

    #[test]
    fn output_is_shown_a_whole_line_at_a_time() {
        // A line that arrives in pieces is shown once it ends, an empty one
        // too, and a last one without a newline at the end.
        let tail = Mutex::new(Tail::default());
        let mut l = Lines::new("c", true, &tail);
        assert_eq!(l.add(b"one\ntw"), b"[c] one\n");
        assert_eq!(l.add(b""), b"");
        assert_eq!(l.add(b"o\n\nthr"), b"[c] two\n[c] \n");
        assert_eq!(l.end(), b"[c] thr\n");
        assert_eq!(l.end(), b"");
        // A line of LINE_MAX bytes is whole; a longer one is shown in pieces
        // of that size, so no more than that is kept.
        let x = vec![b'x'; LINE_MAX];
        assert_eq!(l.add(&x), b"");
        assert_eq!(l.add(b"\n"), [&b"[c] "[..], &x, b"\n"].concat());
        let y = vec![b'y'; LINE_MAX];
        assert_eq!(l.add(&y), b"");
        assert_eq!(l.add(b"yy"), [&b"[c] "[..], &y, b"\n"].concat());
        assert!(l.part.len() <= LINE_MAX);
        assert_eq!(l.add(b"\nz"), b"[c] yy\n");
        assert_eq!(l.end(), b"[c] z\n");
        let long = vec![b'w'; 2 * LINE_MAX + 1];
        let shown = l.add(&long);
        assert_eq!(shown.len(), 2 * (LINE_MAX + 5), "two whole pieces");
        assert_eq!(l.end(), b"[c] w\n");
    }

    #[test]
    fn lines_that_are_not_shown_are_still_kept() {
        let tail = Mutex::new(Tail::default());
        let mut l = Lines::new("c", false, &tail);
        assert_eq!(l.add(b"one\ntw"), b"");
        assert_eq!(l.add(b"o\nthr"), b"");
        assert_eq!(l.end(), b"");
        assert_eq!(tail.lock().unwrap().text().unwrap(), "one\ntwo\nthr");
    }

    #[tokio::test]
    async fn sh_gets_the_run_text_as_written() {
        for (run, want) in [
            (
                r#"a='x"y\z'; b="x\"y\\z"; [ "$a" = "$b" ] && [ ${#a} -eq 5 ]"#,
                "pass",
            ),
            (r"x='a\\b'; [ ${#x} -eq 4 ]", "pass"),
            (r"x='a\'; [ ${#x} -eq 2 ]", "pass"),
            // Every line runs, the last deciding.
            ("true\nfalse", "fail"),
        ] {
            let o = outcome(run, None, 10).await;
            assert_eq!(kind(&o), want, "{run:?}: {o:?}");
        }
        // Wildcards too: sh expands `./t*` itself, to `./t1 ./t2`.
        let dir = crate::private_temp_dir("ov-check-").unwrap();
        let t1 = dir.path().join("t1");
        std::fs::write(&t1, "#!/bin/sh\n[ \"$1\" = ./t2 ]\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&t1, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::write(dir.path().join("t2"), "").unwrap();
        let tools = Tools::for_files(dir.path()).unwrap();
        let sh = sh(&tools).unwrap();
        let o = super::run(
            &tools,
            &sh,
            &check("./t*", None, 10),
            dir.path(),
            Show::Nothing,
        )
        .await;
        assert_eq!(kind(&o), "pass", "{o:?}");
    }

    #[tokio::test]
    async fn nothing_a_check_starts_outlives_it() {
        // A background loop beats into a file, and sh goes on once it has.
        // Neither check waits for its loop, and each loop stops with its
        // check: when sh exits (while the loop holds stdout open), and when
        // the check times out.
        let dir = crate::private_temp_dir("ov-check-").unwrap();
        let tools = Tools::for_files(dir.path()).unwrap();
        let sh = sh(&tools).unwrap();
        let beating = |file: &str| {
            format!(
                "(while :; do echo >> {file}; sleep 0.2; done) & \
                 until [ -s {file} ]; do sleep 0.1; done;"
            )
        };
        let exits = check(&format!("{} echo done", beating("exits")), Some("done"), 20);
        let hangs = check(&format!("{} sleep 30", beating("hangs")), None, 3);
        let (exits, hangs) = tokio::join!(
            super::run(&tools, &sh, &exits, dir.path(), Show::Nothing),
            super::run(&tools, &sh, &hangs, dir.path(), Show::Nothing),
        );
        assert_eq!(kind(&exits), "pass", "{exits:?}");
        assert!(
            matches!(&hangs, Err(c) if c.reason.contains("timed out")),
            "{hangs:?}"
        );
        let beats = || {
            ["exits", "hangs"].map(|f| std::fs::metadata(dir.path().join(f)).map_or(0, |m| m.len()))
        };
        // A write already under way may still land; then the beats stop.
        tokio::time::sleep(Duration::from_millis(300)).await;
        let before = beats();
        assert!(before.iter().all(|&n| n > 0), "{before:?}");
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(beats(), before, "a background loop outlived its check");
    }

    /// Git for Windows' sh reports a death by signal N as N << 8, and a
    /// status with the top bit set never came from sh.
    #[cfg(windows)]
    #[test]
    fn windows_statuses_read_as_sh_meant_them() {
        use std::os::windows::process::ExitStatusExt;
        let read = |code: u32| {
            let status = ExitStatus::from_raw(code);
            kind(&classify(Path::new("sh"), status, true, 0, None))
        };
        for (code, want) in [
            (0, "pass"),
            (1, "fail"),
            (127, "could not run"),
            (130, "could not run"),
            (257, "fail"),
            (1 << 8, "could not run"),
            (2 << 8, "could not run"),
            (9 << 8, "could not run"),
            (15 << 8, "could not run"),
            (11 << 8, "fail"),
            (0xC000_0135, "could not run"),
            (0xC000_0142, "could not run"),
            (u32::MAX, "could not run"),
        ] {
            assert_eq!(read(code), want, "{code:#x}");
        }
    }

    #[tokio::test]
    async fn stopped_from_outside_crashed_or_reading_the_terminal() {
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
        // Reading the terminal ends at once: there is none on Unix, where
        // that is a fail.
        let started = Instant::now();
        let tty = outcome("read x < /dev/tty", None, 20).await;
        assert!(started.elapsed() < Duration::from_secs(5), "{tty:?}");
        if cfg!(unix) {
            assert_eq!(kind(&tty), "fail", "{tty:?}");
        }
    }
}
