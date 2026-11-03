//! Helpers shared by the integration tests.
#![allow(dead_code)]

use oss_verdict_cli::artifact::Source;
use oss_verdict_cli::contract::{Project, FILE};
use oss_verdict_cli::flow::Options;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

/// A fresh directory with an empty `.oss-verdict/`.
pub fn temp(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let d = std::env::temp_dir().join(format!("ov-cli-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(d.join(".oss-verdict")).unwrap();
    d
}

/// A contract with two obligations sharing one check; `o2` is optional.
pub fn contract_text(version: u32, claim: &str, run: &str) -> String {
    format!(
        r#"project = "p"
thread = "t"
version = {version}

[[check]]
id = "c"
run = "{run}"

[[obligation]]
id = "o1"
claim = "{claim}"
falsifier = "the check fails"
check = "c"

[[obligation]]
id = "o2"
claim = "Optional extra."
falsifier = "the check fails"
check = "c"
mandatory = false
"#
    )
}

pub fn project(dir: &Path, version: u32, claim: &str, run: &str) -> Project {
    std::fs::write(dir.join(FILE), contract_text(version, claim, run)).unwrap();
    Project::load(dir).unwrap()
}

pub fn opts(env: &str, source: Source) -> Options {
    Options {
        env: env.into(),
        source,
        echo: false,
    }
}

/// Run git for test setup, isolated from the machine's git config.
pub fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "init.defaultBranch=main", "-c", "core.autocrlf=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// A git repository with everything in `dir` committed.
pub fn git_repo(dir: &Path) {
    git(dir, &["init", "-q"]);
    git(dir, &["add", "--all"]);
    git(dir, &["commit", "-q", "-m", "init"]);
}

/// The raw bytes of the real git index.
pub fn index_bytes(dir: &Path) -> Vec<u8> {
    std::fs::read(dir.join(".git/index")).unwrap()
}

/// The CLI binary.
pub fn bin() -> tokio::process::Command {
    let mut c = tokio::process::Command::new(env!("CARGO_BIN_EXE_oss-verdict"));
    c.env_remove("DATABASE_URL").env_remove("OSS_VERDICT_ENV");
    c
}

pub struct Ran {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

pub async fn ran(mut c: tokio::process::Command) -> Ran {
    let out = c.output().await.unwrap();
    Ran {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8(out.stdout).unwrap(),
        stderr: String::from_utf8(out.stderr).unwrap(),
    }
}

/// The service over an in-memory store.
pub fn mem_app() -> axum::Router {
    oss_verdict_server::app(Arc::new(oss_verdict_store::MemStore::new()))
}

/// Serve `app` on a free local port; returns its base URL.
pub async fn serve(app: axum::Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

/// A directory holding only a link to `sh`, for a PATH with nothing else.
pub fn path_with_only_sh() -> PathBuf {
    let d = temp("path");
    std::os::unix::fs::symlink("/bin/sh", d.join("sh")).unwrap();
    d
}
