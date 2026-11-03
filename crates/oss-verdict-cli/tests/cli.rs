//! The `oss-verdict` binary, run the way a stranger would run it.

use std::path::{Path, PathBuf};
use std::process::Command;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_oss-verdict"))
}

fn temp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "ov-bin-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn demo_needs_nothing_and_shows_accept_then_reject() {
    let home = temp("demo-home");
    let tmp = temp("demo-tmp");
    let cwd = temp("demo-cwd");
    // No DATABASE_URL, no cargo or rustc on PATH, nothing but a POSIX shell.
    let out = bin()
        .arg("demo")
        .current_dir(&cwd)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &home)
        .env("TMPDIR", &tmp)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let accept = stdout
        .find("## oss-verdict: ACCEPT")
        .expect("an accept verdict");
    let reject = stdout
        .find("## oss-verdict: REJECT")
        .expect("a reject verdict");
    assert!(accept < reject, "accept comes first");
    assert!(stdout[accept..reject].contains("| supported |"));
    assert!(stdout[reject..].contains("| contradicted |"));
    // Nothing written to the working directory, and the sample is cleaned up.
    assert_eq!(std::fs::read_dir(&cwd).unwrap().count(), 0, "cwd untouched");
    assert_eq!(
        std::fs::read_dir(&tmp).unwrap().count(),
        0,
        "temp sample removed"
    );
    for d in [home, tmp, cwd] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

fn project_with_check(run: &str) -> PathBuf {
    let dir = temp("exit");
    std::fs::create_dir_all(dir.join(".oss-verdict")).unwrap();
    std::fs::write(
        dir.join(".oss-verdict/contract.toml"),
        format!(
            "project = \"p\"\nthread = \"t\"\nversion = 1\n\n[[check]]\nid = \"c\"\nrun = \"{run}\"\n\n\
             [[obligation]]\nid = \"o\"\nclaim = \"c\"\nfalsifier = \"f\"\ncheck = \"c\"\n"
        ),
    )
    .unwrap();
    dir
}

fn run_in(dir: &Path) -> i32 {
    bin()
        .args(["run", "--ephemeral", "--dir"])
        .arg(dir)
        .env_remove("DATABASE_URL")
        .output()
        .unwrap()
        .status
        .code()
        .unwrap()
}

#[test]
fn exit_codes_follow_the_decision() {
    for (check, code) in [("true", 0), ("exit 1", 1), ("no-such-command-xyz", 2)] {
        let dir = project_with_check(check);
        assert_eq!(run_in(&dir), code, "check `{check}`");
        std::fs::remove_dir_all(dir).unwrap();
    }
    // No contract file: an error, not a verdict.
    let empty = temp("exit-none");
    assert_eq!(run_in(&empty), 3);
    // No store chosen: an error with a fix-it message.
    let dir = project_with_check("true");
    let out = bin()
        .args(["run", "--dir"])
        .arg(&dir)
        .env_remove("DATABASE_URL")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--ephemeral"));
    for d in [empty, dir] {
        std::fs::remove_dir_all(d).unwrap();
    }
}
