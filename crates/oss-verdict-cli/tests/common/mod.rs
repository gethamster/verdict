//! Helpers shared by the integration tests.
#![allow(dead_code)]

use oss_verdict_cli::api::Api;
use oss_verdict_cli::artifact::Source;
use oss_verdict_cli::contract::{Project, FILE};
use oss_verdict_cli::flow::Options;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

/// A fresh private directory with an empty `.oss-verdict/`, removed when
/// dropped.
pub struct Dir(tempfile::TempDir);

impl std::ops::Deref for Dir {
    type Target = Path;
    fn deref(&self) -> &Path {
        self.0.path()
    }
}

pub fn temp(tag: &str) -> Dir {
    isolate();
    let d = tempfile::Builder::new()
        .prefix(&format!("ov-cli-{tag}-"))
        .tempdir()
        .unwrap();
    let real = d.path().canonicalize().unwrap();
    assert!(
        !real.ancestors().any(|a| a.join(".git").exists()),
        "{} is inside a git repository; set TMPDIR to a folder outside any",
        real.display()
    );
    std::fs::create_dir_all(d.path().join(".oss-verdict")).unwrap();
    Dir(d)
}

/// Variables that would point git at a repository other than the one it
/// finds itself, or add config from outside the test.
const GIT_STEERING: [&str; 13] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_ATTR_SOURCE",
    "GIT_NAMESPACE",
    "GIT_SHALLOW_FILE",
];

/// The temp root, as written and resolved, where git stops looking for an
/// enclosing repository, so no test can reach one outside its own folders.
pub fn ceiling() -> std::ffi::OsString {
    let tmp = std::env::temp_dir();
    let real = tmp.canonicalize().unwrap_or_else(|_| tmp.clone());
    std::env::join_paths([tmp, real]).unwrap()
}

/// This test process's own git calls (the in-process digest runs git with
/// its environment) see only the test's folders, once per process.
pub fn isolate() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        for var in GIT_STEERING {
            std::env::remove_var(var);
        }
        std::env::set_var("GIT_CEILING_DIRECTORIES", ceiling());
        // No config from this machine: only what a test sets.
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        std::env::set_var("GIT_CONFIG_GLOBAL", "/dev/null");
    });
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

/// A contract with one check per `(id, run)`, in that order, each proving a
/// mandatory obligation of the same id.
pub fn checks_text(checks: &[(&str, &str)]) -> String {
    let mut text = String::from("project = \"p\"\nthread = \"t\"\nversion = 1\n");
    for (id, run) in checks {
        text += &format!("\n[[check]]\nid = \"{id}\"\nrun = \"{run}\"\n");
    }
    for (id, _) in checks {
        text += &format!(
            "\n[[obligation]]\nid = \"{id}\"\nclaim = \"{id} passes.\"\n\
             falsifier = \"{id} fails\"\ncheck = \"{id}\"\n"
        );
    }
    text
}

/// [`checks_text`] with `parallel = true`: its checks may run at once.
pub fn parallel_text(checks: &[(&str, &str)]) -> String {
    checks_text(checks).replace("version = 1\n", "version = 1\nparallel = true\n")
}

/// `path` as a check's `run` can name it on every platform: with `/`, which
/// TOML and Git for Windows' sh both read as is.
pub fn sh_path(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

pub fn project(dir: &Path, version: u32, claim: &str, run: &str) -> Project {
    std::fs::write(dir.join(FILE), contract_text(version, claim, run)).unwrap();
    Project::load(dir, "local").unwrap()
}

/// Options for a throwaway in-memory store, which may freeze.
pub fn opts(env: &str, source: Source) -> Options {
    Options {
        env: env.into(),
        change: None,
        source,
        cache: None,
        tracked: None,
        echo: false,
        brief: false,
        jobs: oss_verdict_cli::flow::default_jobs(),
        jobs_given: false,
        fail_fast: false,
        freeze: true,
        trace_thread: None,
        model: None,
        harness: None,
        work: Default::default(),
        redo: None,
        reuse: true,
    }
}

/// Options for a store that keeps records: the contract must be frozen.
pub fn kept(env: &str, source: Source) -> Options {
    Options {
        freeze: false,
        trace_thread: None,
        model: None,
        harness: None,
        ..opts(env, source)
    }
}

pub async fn get(api: &Api, path: &str) -> Option<serde_json::Value> {
    api.get(path, "test").await.unwrap()
}

/// Run git for test setup, isolated from the machine's git config and from
/// any repository the tests themselves run in.
pub fn git(dir: &Path, args: &[&str]) -> String {
    let mut c = Command::new("git");
    for var in GIT_STEERING {
        c.env_remove(var);
    }
    let out = c
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_CEILING_DIRECTORIES", ceiling())
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "init.defaultBranch=main", "-c", "core.autocrlf=false"])
        .args(["-c", "protocol.file.allow=always"])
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

/// A home directory that cannot exist for any user, root included (its parent
/// is a device file), so a test that does not choose a store fails loudly
/// instead of writing to a real one.
#[cfg(unix)]
pub const NO_HOME: &str = "/dev/null/oss-verdict-test-home";

/// A data folder that cannot exist for any user (its parent is a file).
#[cfg(windows)]
pub const NO_HOME: &str = concat!(env!("CARGO_BIN_EXE_oss-verdict"), r"\oss-verdict-test-home");

/// The CLI binary, with no store, service, home (or, on Windows, local data
/// folder) or git location inherited.
pub fn bin() -> tokio::process::Command {
    let mut c = tokio::process::Command::new(env!("CARGO_BIN_EXE_oss-verdict"));
    for var in [
        "DATABASE_URL",
        "OSS_VERDICT_ENV",
        "OSS_VERDICT_FAIL_FAST",
        "OSS_VERDICT_SERVER",
        "OSS_VERDICT_STORE",
        "OSS_VERDICT_TENANT",
        "OSS_VERDICT_TOKEN",
        "OSS_VERDICT_TRACE_THREAD",
        "OSS_VERDICT_TRACKED_LIST",
        "XDG_DATA_HOME",
        "XDG_CONFIG_HOME",
        "XDG_CACHE_HOME",
    ]
    .into_iter()
    .chain(GIT_STEERING)
    {
        c.env_remove(var);
    }
    c.env("HOME", NO_HOME)
        .env("LOCALAPPDATA", NO_HOME)
        .env("GIT_CEILING_DIRECTORIES", ceiling());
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
#[cfg(unix)]
pub fn path_with_only_sh() -> Dir {
    let d = temp("path");
    std::os::unix::fs::symlink("/bin/sh", d.join("sh")).unwrap();
    d
}

/// For a PATH with sh and no git: Git for Windows' `usr\bin`, which holds sh
/// and the tools it runs, but not git. (A link to sh.exe alone would not
/// find the libraries next to it.)
#[cfg(windows)]
pub fn path_with_only_sh() -> std::path::PathBuf {
    let usr_bin = git_root().join(r"usr\bin");
    assert!(!usr_bin.join("git.exe").exists(), "{}", usr_bin.display());
    usr_bin
}

/// The sh the CLI runs checks with, for files outside any project.
pub fn sh() -> std::path::PathBuf {
    let tools = oss_verdict_cli::tools::Tools::for_files(&std::env::temp_dir()).unwrap();
    oss_verdict_cli::check::sh(&tools).unwrap()
}

/// The Git for Windows install the checks' sh comes from.
#[cfg(windows)]
pub fn git_root() -> std::path::PathBuf {
    let sh = sh();
    sh.ancestors()
        .find(|d| d.join(r"usr\bin\sh.exe").is_file())
        .unwrap_or_else(|| panic!("{} is not in a Git for Windows install", sh.display()))
        .to_owned()
}

/// The variables a cleared Windows environment still needs (SystemRoot);
/// none elsewhere.
pub fn system_env() -> impl Iterator<Item = (&'static str, std::ffi::OsString)> {
    ["SystemRoot"]
        .into_iter()
        .filter_map(|k| std::env::var_os(k).map(|v| (k, v)))
}
