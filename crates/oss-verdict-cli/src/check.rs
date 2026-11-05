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
//!
//! On Windows, sh is the one Git for Windows ships (see [`sh`]). Each check
//! runs in a job object of its own, with a console of its own, and when sh
//! exits the rest of the job is killed.

use crate::contract::Check;
use oss_verdict_schema::verdict::Observation;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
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

/// The `sh` that runs checks.
#[cfg(unix)]
pub fn sh() -> crate::Result<PathBuf> {
    Ok("sh".into())
}

/// The `sh` that runs checks: `sh.exe` on PATH, else the one in the Git for
/// Windows install whose `git.exe` is on PATH (in `cmd\`, `bin\` or
/// `mingw64\bin\`, with sh in `bin\`).
#[cfg(windows)]
pub fn sh() -> crate::Result<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let on_path = |exe: &str| {
        std::env::split_paths(&path)
            .filter(|d| d.is_absolute())
            .map(|d| d.join(exe))
            .find(|p| p.is_file())
    };
    on_path("sh.exe")
        .or_else(|| {
            let git = on_path("git.exe")?;
            let installs = git.ancestors().skip(2).take(2);
            installs
                .map(|d| d.join(r"bin\sh.exe"))
                .find(|p| p.is_file())
        })
        .ok_or_else(|| {
            crate::Error::Local(
                "checks run in sh, and there is none on PATH or with git. Install Git for \
                 Windows, which includes it, or run oss-verdict in WSL. Nothing was recorded."
                    .into(),
            )
        })
}

/// Run `check` in `dir` with `sh` (from [`sh`]). With `echo`, its output is
/// copied to stderr as it arrives.
pub async fn run(sh: &Path, check: &Check, dir: &Path, echo: bool) -> Result<Outcome, CouldNotRun> {
    let start = Instant::now();
    let could_not_run = |reason: String| Err(CouldNotRun { reason });
    let mut cmd = tokio::process::Command::new(sh);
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
    #[cfg(windows)]
    cmd.creation_flags(group::CREATION_FLAGS);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return could_not_run(format!("sh could not start: {e}")),
    };
    // Dropping this (a finished run, or a cancelled one) kills the group.
    let mut group = match Group::new(&child) {
        Ok(g) => g,
        Err(e) => return could_not_run(format!("its processes could not be grouped: {e}")),
    };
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

/// A check's process group (a job object on Windows); killed once, when the
/// run ends either way.
struct Group(Option<group::Id>);

impl Group {
    fn new(child: &tokio::process::Child) -> std::io::Result<Self> {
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
        let mut resumed = false;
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
                    if !thread.is_null() {
                        resumed |= ResumeThread(thread) != u32::MAX;
                        CloseHandle(thread);
                    }
                }
                more = Thread32Next(snapshot, &mut t) != 0;
            }
            CloseHandle(snapshot);
        }
        if resumed {
            Ok(())
        } else {
            Err(Error::other("sh could not be resumed"))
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
            timeout_secs: NonZeroU64::new(timeout_secs).unwrap(),
        }
    }

    async fn outcome(
        run: &str,
        expect: Option<&str>,
        timeout_secs: u64,
    ) -> Result<Outcome, CouldNotRun> {
        let sh = sh().unwrap();
        super::run(
            &sh,
            &check(run, expect, timeout_secs),
            Path::new("."),
            false,
        )
        .await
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
    async fn sh_gets_the_run_text_as_written() {
        let run = r#"a='x"y\z'; b="x\"y\\z"; [ "$a" = "$b" ] && [ ${#a} -eq 5 ]"#;
        let o = outcome(run, None, 10).await;
        assert_eq!(kind(&o), "pass", "{o:?}");
    }

    #[tokio::test]
    async fn nothing_a_check_starts_outlives_it() {
        // Each background child would write its file after 5 s. Neither
        // keeps its check waiting, and both are killed: when sh exits (while
        // the child holds stdout open), and when the check times out.
        let sh = sh().unwrap();
        let dir = crate::private_temp_dir("ov-check-").unwrap();
        let late = |file: &str| format!("(sleep 5; echo > {file}) &");
        let exits = check(&format!("{} echo done", late("exits")), Some("done"), 20);
        let hangs = check(&format!("{} sleep 30", late("hangs")), None, 1);
        let started = Instant::now();
        let (exits, hangs) = tokio::join!(
            super::run(&sh, &exits, dir.path(), false),
            super::run(&sh, &hangs, dir.path(), false),
        );
        assert_eq!(kind(&exits), "pass", "{exits:?}");
        assert!(
            matches!(&hangs, Err(c) if c.reason.contains("timed out")),
            "{hangs:?}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "waited for a background child"
        );
        tokio::time::sleep(Duration::from_secs(7).saturating_sub(started.elapsed())).await;
        for file in ["exits", "hangs"] {
            assert!(
                !dir.path().join(file).exists(),
                "the background child of the check that {file} outlived it"
            );
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn signals_and_the_terminal() {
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
