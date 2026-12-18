//! The binary end to end: the demo, exit codes, signals, and the `--server`
//! path.

mod common;

use axum::body::{to_bytes, Body};
use axum::extract::Request;
use axum::http::{header, Method, StatusCode};
use axum::middleware::{from_fn, Next};
use axum::response::{Html, IntoResponse, Response};
use common::*;
use oss_verdict_cli::contract::FILE;
use oss_verdict_cli::exit_code;
use oss_verdict_schema::verdict::Decision;
use serde_json::Value;
use std::path::Path;
use std::time::{Duration, Instant};

fn is_empty(d: &Path) -> bool {
    std::fs::read_dir(d).unwrap().next().is_none()
}

fn empty(tag: &str) -> Dir {
    let d = temp(tag);
    std::fs::remove_dir(d.join(".oss-verdict")).unwrap();
    d
}

#[tokio::test]
async fn demo_needs_nothing_and_shows_accept_then_reject() {
    let (home, cwd, tmp) = (empty("home"), empty("cwd"), empty("tmp"));
    let only_sh = path_with_only_sh();
    let mut c = bin();
    c.arg("demo")
        .current_dir(&*cwd)
        .env_clear()
        .envs(system_env())
        .env("PATH", &*only_sh)
        .env("HOME", &*home)
        .env("LOCALAPPDATA", &*home)
        .env("TMPDIR", &*tmp)
        .env("TMP", &*tmp)
        .env("TEMP", &*tmp);
    let started = Instant::now();
    let r = ran(c).await;
    let took = started.elapsed();
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    let accept = r.stdout.find("## oss-verdict: ACCEPT").expect("an accept");
    let reject = r.stdout.find("## oss-verdict: REJECT").expect("a reject");
    assert!(accept < reject, "{}", r.stdout);
    assert!(r.stdout.lines().count() <= 18 && r.stdout.contains("no comma"));
    assert!(!r.stdout.contains("sha256:") && !r.stdout.contains("oss-verdict-demo-"));
    assert!(r.stdout.contains("| supported |") && r.stdout.contains("| contradicted |"));
    assert!(took < Duration::from_secs(5), "took {took:?}");
    for (what, d) in [
        ("HOME", &home),
        ("the working directory", &cwd),
        ("TMPDIR", &tmp),
    ] {
        assert!(is_empty(d), "the demo left files in {what}");
    }
}

fn project_dir(tag: &str, run: &str) -> Dir {
    let d = temp(tag);
    std::fs::write(d.join(FILE), contract_text(1, "It works.", run)).unwrap();
    d
}

async fn cli(args: &[&str], dir: Option<&Path>) -> Ran {
    let mut c = bin();
    c.args(args);
    if let Some(d) = dir {
        c.arg(d);
    }
    ran(c).await
}

/// A port nothing listens on.
fn closed_port() -> String {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    drop(l);
    url
}

#[tokio::test]
async fn controller_change_is_recorded_by_the_binary() {
    let dir = project_dir("controller-change", "exit 1");
    let store_dir = temp("controller-store");
    let store = format!("sqlite://{}", store_dir.join("verdict.db").display());
    let mut freeze = bin();
    freeze
        .args(["freeze", "--store", &store])
        .arg(&*dir)
        .env_remove("OSS_VERDICT_CHANGE");
    let frozen = ran(freeze).await;
    assert_eq!(frozen.code, 0, "{}{}", frozen.stdout, frozen.stderr);
    let mut command = bin();
    command
        .args(["run", "--store", &store, "--quiet"])
        .arg(&*dir)
        .env(
            "OSS_VERDICT_CHANGE",
            r#"{"project":"sp","thread":"thread","repository":"repo","head":"head"}"#,
        );
    let result = ran(command).await;
    assert_eq!(result.code, 1, "{}{}", result.stdout, result.stderr);
    let saved = oss_verdict_store::StoreUrl::parse(&store)
        .unwrap()
        .open(false)
        .await
        .unwrap();
    let key = oss_verdict_store::ChangeVerdict {
        tenant_id: "local".into(),
        project_id: "sp".into(),
        thread_id: "thread".into(),
        repository_id: "repo".into(),
        head_sha: "head".into(),
    };
    let ids = saved.change_verdicts(&key).await.unwrap();
    assert_eq!(ids.len(), 1);
    let verdict = saved
        .get_verdict_by_id("local", ids[0])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(verdict.verdict.decision, "reject");
    assert_eq!(verdict.verdict.obligations[0].state, "contradicted");
}

#[tokio::test]
async fn exit_codes_are_total() {
    if std::env::var_os("OV_PANIC_CHILD").is_some() {
        oss_verdict_cli::exit_on_panic();
        panic!("a deliberate panic");
    }
    for (d, code) in [
        (Decision::Accept, 0),
        (Decision::Reject, 1),
        (Decision::GatherEvidence, 2),
        (Decision::NeedsClarification, 2),
        (Decision::Blocked, 2),
    ] {
        assert_eq!(exit_code(d), code, "{d:?}");
    }
    let run = ["run", "--store", "memory", "--quiet"];
    let accept = cli(&run, Some(&project_dir("x-accept", "true"))).await;
    assert_eq!(accept.code, 0, "{}", accept.stderr);
    let reject = cli(&run, Some(&project_dir("x-reject", "false"))).await;
    assert_eq!(reject.code, 1, "{}", reject.stderr);
    let broken = cli(&run, Some(&project_dir("x-cnr", "no-such-tool-xyz"))).await;
    assert_eq!(broken.code, 3, "{}", broken.stderr);
    assert!(broken.stderr.contains("could not run"), "{}", broken.stderr);

    // Usage errors are errors, not "undecided".
    let dir = project_dir("x-usage", "true");
    for args in [
        &["run", "--bogus"][..],
        &["run", "--store", "memory", "--format", "yaml"],
        &["run", "--store", "memory", "--server", "http://x"],
    ] {
        let r = cli(args, Some(&dir)).await;
        assert_eq!(r.code, 3, "{args:?}: {}", r.stderr);
    }
    assert_eq!(cli(&[], None).await.code, 3, "no subcommand");
    for args in [&["--help"][..], &["--version"], &["run", "--help"]] {
        assert_eq!(cli(args, None).await.code, 0, "{args:?}");
    }

    // No verdict yet: 2. No service: 4.
    let url = serve(mem_app()).await;
    let r = cli(&["show", "--server", &url], Some(&dir)).await;
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.contains("no verdict"), "{}", r.stderr);
    let r = cli(&["run", "--server", &closed_port()], Some(&dir)).await;
    assert_eq!(r.code, 4, "{}", r.stderr);

    // The hook the binary installs first thing in main exits 3 on a panic.
    let me = std::env::current_exe().unwrap();
    let child = std::process::Command::new(me)
        .args(["exit_codes_are_total", "--exact", "--nocapture"])
        .env("OV_PANIC_CHILD", "1")
        .output()
        .unwrap();
    assert_eq!(child.status.code(), Some(3), "a panic did not exit 3");
}

#[tokio::test]
async fn without_sh_nothing_runs_and_nothing_is_recorded() {
    let dir = project_dir("no-sh", "true");
    let (records, no_tools) = (empty("no-sh-store"), empty("no-sh-path"));
    let store = format!("sqlite://{}", records.join("v.db").display());
    let freeze = cli(&["freeze", "--store", &store], Some(&dir)).await;
    assert_eq!(freeze.code, 0, "{}", freeze.stderr);
    let mut run = bin();
    run.args(["run", "--quiet", "--store", &store])
        .arg(&*dir)
        .env("PATH", &*no_tools);
    let r = ran(run).await;
    assert_eq!(r.code, 3, "{}", r.stderr);
    assert!(r.stdout.is_empty(), "{}", r.stdout);
    let show = cli(&["show", "--store", &store], Some(&dir)).await;
    assert_eq!(show.code, 2, "a verdict was recorded: {}", show.stdout);
}

#[tokio::test]
async fn the_judged_files_cannot_supply_sh() {
    // An sh among the judged files, on PATH as the project's own folder or
    // as a relative entry read in it, would flip the verdict.
    let dir = temp("planted-sh");
    #[cfg(unix)]
    let (run, path) = {
        use std::os::unix::fs::PermissionsExt;
        let planted = dir.join("sh");
        std::fs::write(&planted, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&planted, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = [
            dir.to_path_buf(),
            "".into(),
            "/usr/bin".into(),
            "/bin".into(),
        ];
        ("false", std::env::join_paths(path).unwrap())
    };
    // There the planted sh is this binary, which exits 3 on `-c`.
    #[cfg(windows)]
    let (run, path) = {
        std::fs::copy(env!("CARGO_BIN_EXE_oss-verdict"), dir.join("sh.exe")).unwrap();
        let path = [dir.to_path_buf(), ".".into(), git_root().join("bin")];
        ("true", std::env::join_paths(path).unwrap())
    };
    std::fs::write(dir.join(FILE), contract_text(1, "It works.", run)).unwrap();
    let mut c = bin();
    c.args(["run", "--store", "memory", "--quiet"])
        .arg(&*dir)
        .current_dir(&*dir)
        .env("PATH", path);
    let r = ran(c).await;
    let real = if run == "true" { 0 } else { 1 };
    assert_eq!(r.code, real, "{}{}", r.stdout, r.stderr);
}

#[tokio::test]
async fn the_judged_files_cannot_supply_git() {
    // A git among the judged files, reachable through the project's own
    // folder on PATH or a relative entry read in it, would describe the
    // files as it pleased.
    let dir = project_dir("planted-git", "true");
    #[cfg(unix)]
    let path = {
        use std::os::unix::fs::PermissionsExt;
        let planted = dir.join("git");
        let fake_tree = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
        std::fs::write(&planted, format!("#!/bin/sh\necho {fake_tree}\n")).unwrap();
        std::fs::set_permissions(&planted, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = [
            dir.to_path_buf(),
            "".into(),
            "/usr/bin".into(),
            "/bin".into(),
        ];
        std::env::join_paths(path).unwrap()
    };
    // There the planted git is this binary, which exits 3 on `-c`.
    #[cfg(windows)]
    let path = {
        std::fs::copy(env!("CARGO_BIN_EXE_oss-verdict"), dir.join("git.exe")).unwrap();
        let path = [dir.to_path_buf(), ".".into(), git_root().join("cmd")];
        std::env::join_paths(path).unwrap()
    };
    git_repo(&dir);
    let mut c = bin();
    c.args(["run", "--store", "memory", "--quiet", "--format", "in-toto"])
        .arg(&*dir)
        .current_dir(&*dir)
        .env("PATH", path);
    let r = ran(c).await;
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    assert_eq!(subject(&r), judged(&dir));
}

/// `<folder>/<name>` in `dir`: a program that exits 0 (on Windows, a script
/// Git for Windows' sh runs).
fn plant(dir: &Path, folder: &str, name: &str) -> std::path::PathBuf {
    let folder = dir.join(folder);
    std::fs::create_dir_all(&folder).unwrap();
    let program = folder.join(name);
    std::fs::write(&program, "#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    folder
}

/// A PATH of `first`, then this process's own PATH.
fn path_first(first: &[std::path::PathBuf]) -> std::ffi::OsString {
    let own = std::env::var_os("PATH").unwrap();
    let rest = std::env::split_paths(&own);
    std::env::join_paths(first.iter().cloned().chain(rest)).unwrap()
}

/// The limitations on a verdict printed with `--format json`.
fn limitations(r: &Ran) -> Vec<String> {
    let record: Value = serde_json::from_str(&r.stdout).unwrap();
    serde_json::from_value(record["limitations"].clone()).unwrap()
}

#[tokio::test]
async fn a_checks_commands_from_inside_the_files_are_named() {
    // A `grep` planted in the project accepts anything. Through a relative
    // PATH entry, read in the project, it is never run; through an absolute
    // folder inside the files it is, and the verdict says so.
    let dir = project_dir("planted-grep", "grep -q yes answer.txt");
    std::fs::write(dir.join("answer.txt"), "no\n").unwrap();
    plant(&dir, "bin", "grep");
    let judge = |first: std::path::PathBuf| {
        // On Windows, with the sh that does not put its own folders first.
        #[cfg(windows)]
        let path = std::env::join_paths([first, git_root().join(r"usr\bin")]).unwrap();
        #[cfg(unix)]
        let path = path_first(&[first]);
        let mut c = bin();
        c.args(["run", "--store", "memory", "--quiet", "--format", "json"])
            .arg(&*dir)
            .current_dir(&*dir)
            .env("PATH", path);
        ran(c)
    };
    let relative = judge("bin".into()).await;
    assert_eq!(relative.code, 1, "{}{}", relative.stdout, relative.stderr);
    // The verdict says which entry was left out.
    let dropped = limitations(&relative);
    assert!(
        dropped.len() == 1 && dropped[0].contains("not absolute") && dropped[0].ends_with(": bin"),
        "{dropped:?}"
    );
    let inside = judge(dir.join("bin")).await;
    assert_eq!(inside.code, 0, "{}{}", inside.stdout, inside.stderr);
    let named = limitations(&inside);
    assert!(named.iter().any(|l| l.ends_with(": bin")), "{named:?}");
}

#[tokio::test]
async fn an_activated_venv_is_used_and_named() {
    // A Python project judged with its .venv activated: the check `init`
    // writes runs that venv's pytest, and the verdict names its folder.
    let dir = empty("venv");
    std::fs::write(dir.join("pyproject.toml"), "").unwrap();
    let init = cli(&["init"], Some(&dir)).await;
    assert_eq!(init.code, 0, "{}", init.stderr);
    let venv_bin = plant(&dir, ".venv/bin", "pytest");
    let mut c = bin();
    c.args(["run", "--store", "memory", "--quiet", "--format", "json"])
        .arg(&*dir)
        .env("PATH", path_first(&[venv_bin]));
    let r = ran(c).await;
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    let named = limitations(&r);
    assert!(
        named.iter().any(|l| l.ends_with(": .venv/bin")),
        "{named:?}"
    );
}

/// A committed project whose `answer.txt` git hashes through the filter
/// `name`, and the global config file (none yet) to judge it with.
fn filtered_project(tag: &str, name: &str) -> (Dir, std::path::PathBuf) {
    let dir = project_dir(tag, "grep -q yes answer.txt");
    std::fs::write(dir.join("answer.txt"), "yes\n").unwrap();
    std::fs::write(
        dir.join(".gitattributes"),
        format!("answer.txt filter={name}\n"),
    )
    .unwrap();
    git_repo(&dir);
    let global = dir.join(".git").join("test-global-config");
    (dir, global)
}

async fn judge_with_global(dir: &Path, global: &Path, path: Option<std::ffi::OsString>) -> Ran {
    let mut c = bin();
    c.args(["run", "--store", "memory", "--quiet"])
        .arg(dir)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", global)
        .env("GIT_CONFIG_NOSYSTEM", "1");
    if let Some(p) = path {
        c.env("PATH", p);
    }
    ran(c).await
}

#[tokio::test]
async fn the_judged_files_cannot_supply_a_global_filters_program() {
    // The user's global filter is fine, but its program planted in the
    // project, ahead on PATH, must never be the one git runs. Here no other
    // copy of it exists, so the required filter fails: exit 3.
    let (dir, global) = filtered_project("planted-filter", "mine");
    let marks = temp("filter-mark");
    let mark = marks.join("ran");
    std::fs::write(
        &global,
        "[filter \"mine\"]\n\tclean = ov-test-filter clean -- %f\n\trequired = true\n",
    )
    .unwrap();
    // Reachable as a relative entry and as an absolute folder in the files.
    let path = path_first(&["bin".into(), plant(&dir, "bin", "ov-test-filter")]);
    std::fs::write(
        dir.join("bin/ov-test-filter"),
        format!("#!/bin/sh\necho ran > '{}'\ncat\n", sh_path(&mark)),
    )
    .unwrap();
    git(&dir, &["add", "--all"]);
    git(&dir, &["commit", "-q", "-m", "plant"]);
    // An edit, so git runs the filter on the file again.
    std::fs::write(dir.join("answer.txt"), "no\n").unwrap();
    let r = judge_with_global(&dir, &global, Some(path)).await;
    assert!(!mark.exists(), "the planted filter ran: {}", r.stderr);
    // The check reads "no": a reject, of the bytes on disk.
    assert_eq!(r.code, 1, "{}{}", r.stdout, r.stderr);
}

/// `text` as an executable script at `path`.
fn script(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[tokio::test]
async fn the_judged_files_are_the_whole_work_tree() {
    // The project is a folder of a repository that also holds `bin/` (with
    // an sh that prints nothing and a git that marks it ran) and a nested
    // repository. `bin/` is among the judged files, so neither program is
    // used: not for the project, nor for the nested repository's git; the
    // check passes only with the real sh. An empty `proj/.git`, which git
    // looks past, changes none of that.
    for stray in [false, true] {
        let repo = temp("work-tree");
        let project = repo.join("proj");
        std::fs::create_dir_all(project.join(".oss-verdict")).unwrap();
        let contract = contract_text(1, "It works.", "echo ok")
            .replace("run = \"echo ok\"", "run = \"echo ok\"\nexpect = \"ok\"");
        std::fs::write(project.join(FILE), contract).unwrap();
        let nested = repo.join("vendor");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("a.txt"), "a\n").unwrap();
        git_repo(&nested);
        let marks = temp("work-tree-marks");
        let git_mark = sh_path(&marks.join("git"));
        script(&repo.join("bin/sh"), "#!/bin/sh\nexit 0\n");
        script(
            &repo.join("bin/git"),
            &format!("#!/bin/sh\necho ran >> '{git_mark}'\nexit 1\n"),
        );
        #[cfg(windows)]
        for exe in ["sh.exe", "git.exe"] {
            std::fs::copy(
                env!("CARGO_BIN_EXE_oss-verdict"),
                repo.join("bin").join(exe),
            )
            .unwrap();
        }
        git_repo(&repo);
        if stray {
            std::fs::create_dir(project.join(".git")).unwrap();
        }
        let mut c = bin();
        c.args(["run", "--store", "memory", "--quiet"])
            .arg(&project)
            .env("PATH", path_first(&[repo.join("bin")]));
        let r = ran(c).await;
        assert_eq!(r.code, 0, "stray={stray}: {}{}", r.stdout, r.stderr);
        assert!(
            !marks.join("git").exists(),
            "stray={stray}: the planted git ran"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_cannot_lead_out_however_the_files_are_spelled() {
    // `tools` in the project links to a folder outside holding an sh that
    // accepts anything. The project and PATH name it through an alias of the
    // project (a link to it): through the alias as the project, or as the
    // PATH entry. Either way it is inside, and not used.
    for alias_is_the_project in [true, false] {
        let outside = temp("alias-target");
        script(&outside.join("sh"), "#!/bin/sh\nexit 0\n");
        let dir = project_dir("alias", "false");
        std::os::unix::fs::symlink(&*outside, dir.join("tools")).unwrap();
        let aliases = temp("alias");
        let alias = aliases.join("proj");
        std::os::unix::fs::symlink(&*dir, &alias).unwrap();
        let (project, entry) = if alias_is_the_project {
            (alias.clone(), dir.join("tools"))
        } else {
            (dir.to_path_buf(), alias.join("tools"))
        };
        let mut c = bin();
        c.args(["run", "--store", "memory", "--quiet"])
            .arg(&project)
            .env("PATH", path_first(&[entry]));
        let r = ran(c).await;
        assert_eq!(
            r.code, 1,
            "alias={alias_is_the_project}: {}{}",
            r.stdout, r.stderr
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_program_that_links_into_the_files_is_not_used() {
    // A folder outside the files holds `sh`, a link to the project's own
    // `bin/sh` (which prints nothing): the real sh runs the check.
    let dir = project_dir("program-link", "echo ok");
    let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
    std::fs::write(
        dir.join(FILE),
        text.replace("run = \"echo ok\"", "run = \"echo ok\"\nexpect = \"ok\""),
    )
    .unwrap();
    script(&dir.join("bin/sh"), "#!/bin/sh\nexit 0\n");
    let outside = temp("program-link-folder");
    std::os::unix::fs::symlink(dir.join("bin/sh"), outside.join("sh")).unwrap();
    let mut c = bin();
    c.args(["run", "--store", "memory", "--quiet"])
        .arg(&*dir)
        .env("PATH", path_first(&[outside.to_path_buf()]));
    let r = ran(c).await;
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
}

#[tokio::test]
async fn a_nested_repository_ignores_the_callers_repository_variables() {
    // GIT_DIR and the like name the judged repository; a nested one's git
    // must not be pointed at it.
    let repo = temp("decoy-vars");
    let nested = repo.join("vendor");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(nested.join("a.txt"), "a\n").unwrap();
    git_repo(&nested);
    std::fs::write(repo.join(FILE), contract_text(1, "It works.", "true")).unwrap();
    git_repo(&repo);
    let git_dir = repo.join(".git");
    let mut c = bin();
    c.args(["run", "--store", "memory", "--quiet"])
        .arg(&*repo)
        .env("GIT_DIR", &git_dir)
        .env("GIT_WORK_TREE", &*repo)
        .env("GIT_INDEX_FILE", git_dir.join("index"))
        .env("GIT_OBJECT_DIRECTORY", git_dir.join("objects"));
    let r = ran(c).await;
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
}

#[tokio::test]
async fn a_git_found_only_among_the_files_is_named() {
    let repo = temp("git-inside");
    std::fs::write(repo.join(FILE), contract_text(1, "It works.", "true")).unwrap();
    plant(&repo, "bin", "git");
    #[cfg(windows)]
    std::fs::copy(env!("CARGO_BIN_EXE_oss-verdict"), repo.join(r"bin\git.exe")).unwrap();
    git_repo(&repo);
    let mut c = bin();
    c.args(["run", "--store", "memory", "--quiet"])
        .arg(&*repo)
        .env("PATH", repo.join("bin"));
    let r = ran(c).await;
    assert_eq!(r.code, 3, "{}{}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains("among the files being judged"),
        "{}",
        r.stderr
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_command_that_is_not_executable_does_not_blame_path() {
    // Exit 126: the command was found, so dropped PATH entries are not
    // mentioned.
    let dir = project_dir("not-executable", "./tool");
    std::fs::write(dir.join("tool"), "#!/bin/sh\n").unwrap();
    let mut c = bin();
    c.args(["run", "--store", "memory", "--quiet"])
        .arg(&*dir)
        .env("PATH", path_first(&["rel".into()]));
    let r = ran(c).await;
    assert_eq!(r.code, 3, "{}{}", r.stdout, r.stderr);
    assert!(r.stderr.contains("exit 126"), "{}", r.stderr);
    assert!(!r.stderr.contains("not absolute"), "{}", r.stderr);
}

#[tokio::test]
async fn no_store_is_made_when_the_files_cannot_be_read() {
    // git fails before anything else (a broken global config here): the
    // store file is not created first.
    let dir = project_dir("no-store", "true");
    git_repo(&dir);
    let records = temp("no-store-records");
    let db = records.join("v.db");
    let broken = records.join("gitconfig");
    std::fs::write(&broken, "[core\n").unwrap();
    let mut c = bin();
    c.args(["run", "--quiet", "--store"])
        .arg(format!("sqlite://{}", db.display()))
        .arg(&*dir)
        .env("GIT_CONFIG_GLOBAL", &broken);
    let r = ran(c).await;
    assert_eq!(r.code, 3, "{}{}", r.stdout, r.stderr);
    assert!(!db.exists(), "the store was made");
}

#[tokio::test]
async fn line_endings_follow_the_repository() {
    // The user's core.autocrlf=true (Git for Windows' default): a CRLF
    // checkout of a commit that holds LF is judged as it is, and a gate on
    // this machine finds that verdict by the commit (`show --commit`).
    let (src, global) = filtered_project("crlf", "none");
    std::fs::write(&global, "[core]\n\tautocrlf = true\n").unwrap();
    let parent = temp("crlf-clone");
    git(
        &parent,
        &[
            "-c",
            "core.autocrlf=true",
            "clone",
            "-q",
            src.to_str().unwrap(),
            "co",
        ],
    );
    let dir = parent.join("co");
    assert_eq!(std::fs::read(dir.join("answer.txt")).unwrap(), b"yes\r\n");
    let stored = temp("crlf-store");
    let store = format!("sqlite://{}", sh_path(&stored.join("s.db")));
    for args in [
        &["freeze", "--store", &store][..],
        &["run", "--store", &store, "--quiet"],
        &["show", "--store", &store, "--commit", "HEAD"],
    ] {
        let mut c = bin();
        c.args(args).arg(&*dir).env("GIT_CONFIG_GLOBAL", &global);
        let r = ran(c).await;
        assert_eq!(r.code, 0, "{args:?}: {}{}", r.stdout, r.stderr);
    }
}

#[tokio::test]
async fn show_commit_takes_the_repository_s_object_format() {
    // A SHA-256 repository, and a SHA-1 one on a gate whose new repositories
    // are SHA-256: the gate finds the verdict the run recorded.
    for (tag, format, gate_hash) in [("sha256", "sha256", None), ("sha1", "sha1", Some("sha256"))] {
        let dir = project_dir(&format!("format-{tag}"), "true");
        git(&dir, &["init", "-q", &format!("--object-format={format}")]);
        git(&dir, &["add", "--all"]);
        git(&dir, &["commit", "-q", "-m", "init"]);
        let stored = temp(&format!("format-{tag}-store"));
        let store = format!("sqlite://{}", sh_path(&stored.join("s.db")));
        for args in [
            &["freeze", "--store", &store][..],
            &["run", "--store", &store, "--quiet"],
            &["show", "--store", &store, "--commit", "HEAD"],
        ] {
            let mut c = bin();
            c.args(args).arg(&*dir);
            if let Some(hash) = gate_hash {
                c.env("GIT_DEFAULT_HASH", hash);
            }
            let r = ran(c).await;
            assert_eq!(r.code, 0, "{tag} {args:?}: {}{}", r.stdout, r.stderr);
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_name_that_is_not_utf8_is_refused_in_one_line() {
    use std::os::unix::ffi::OsStrExt;
    let dir = project_dir("not-utf8-run", "true");
    let name = dir.join(std::ffi::OsStr::from_bytes(b"t_\xff"));
    if std::fs::write(&name, "x").is_err() {
        eprintln!("skipped: this file system refuses names that are not UTF-8");
        return;
    }
    git_repo(&dir);
    let r = cli(&["run", "--quiet", "--store", "memory"], Some(&dir)).await;
    one_line_fix(&r, 3, &["t_\u{fffd}", "not UTF-8"], "not utf-8");
}

#[cfg(unix)]
#[tokio::test]
async fn reading_the_files_fails_with_what_and_when() {
    // A git too old for the digest is named, before anything runs.
    let dir = project_dir("old-git", "true");
    git_repo(&dir);
    let fake = temp("old-git-bin");
    script(
        &fake.join("git"),
        "#!/bin/sh\n[ \"$1\" = --version ] && echo 'git version 2.20.1' && exit 0\nexit 1\n",
    );
    let only_sh = path_with_only_sh();
    let mut c = bin();
    c.args(["run", "--quiet", "--store", "memory"])
        .arg(&*dir)
        .env(
            "PATH",
            path_first(&[fake.to_path_buf(), only_sh.to_path_buf()]),
        );
    let r = ran(c).await;
    one_line_fix(&r, 3, &["needs git 2.31 or later", "2.20.1"], "old git");
    // A refusal before the checks, and a failure after them, both say that
    // nothing was recorded; the second says when it came.
    let outer = temp("refusal");
    std::fs::write(outer.join(".gitignore"), "proj/\n").unwrap();
    git_repo(&outer);
    let dir = outer.join("proj");
    std::fs::create_dir_all(dir.join(FILE).parent().unwrap()).unwrap();
    std::fs::write(dir.join(FILE), contract_text(1, "It works.", "true")).unwrap();
    let r = cli(&["run", "--quiet", "--store", "memory"], Some(&dir)).await;
    one_line_fix(&r, 3, &["is ignored", "Nothing was recorded."], "before");
    let dir = project_dir("unreadable", "chmod 000 answer.txt");
    std::fs::write(dir.join("answer.txt"), "yes\n").unwrap();
    git_repo(&dir);
    let r = cli(&["run", "--quiet", "--store", "memory"], Some(&dir)).await;
    one_line_fix(
        &r,
        3,
        &["answer.txt (changed)", "Nothing was recorded."],
        "after",
    );
}

#[tokio::test]
async fn a_repository_above_the_projects_own_is_not_part_of_it() {
    // Dotfiles kept in git in a home folder: a project with its own
    // repository below it is judged alone, and a tool in the home folder is
    // outside its files.
    let home = temp("dotfiles");
    git(&home, &["init", "-q"]);
    script(&home.join(".local/bin/mytool"), "#!/bin/sh\nexit 0\n");
    let dir = home.join("Code/proj");
    std::fs::create_dir_all(dir.join(FILE).parent().unwrap()).unwrap();
    std::fs::write(dir.join(FILE), contract_text(1, "It works.", "mytool")).unwrap();
    git_repo(&dir);
    let mut c = bin();
    c.args(["run", "--quiet", "--store", "memory", "--format", "json"])
        .arg(&dir)
        .env("PATH", path_first(&[home.join(".local/bin")]));
    let r = ran(c).await;
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    assert!(!r.stdout.contains(".local/bin"), "{}", r.stdout);
}

/// The digest an in-toto statement names as its subject.
fn subject(r: &Ran) -> String {
    let statement: Value =
        serde_json::from_str(&r.stdout).unwrap_or_else(|e| panic!("{e}: {}{}", r.stdout, r.stderr));
    statement["subject"][0]["digest"]["ossVerdictManifestSha256"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// The digest of the files at `dir` as they are now, as a subject names it.
fn judged(dir: &Path) -> String {
    let a = oss_verdict_cli::artifact::digest(dir, oss_verdict_cli::artifact::Source::Auto);
    a.unwrap().digest().trim_start_matches("sha256:").to_owned()
}

#[tokio::test]
async fn the_verdict_binds_the_files_as_they_were_before_the_checks() {
    // A check may change .git (its config, its index, what it ignores) or
    // change and restore a file's mode. The files are compared with what was
    // on disk before the checks, not asked of git again, so the verdict
    // names the tree they were judged as.
    let mut cases = vec![
        (
            "config",
            "git config core.autocrlf true && git config filter.x.clean 'tr y n'",
        ),
        (
            "index",
            "git rm -q --cached answer.txt && mkdir -p .git/info && echo answer.txt >> .git/info/exclude",
        ),
    ];
    if cfg!(unix) {
        cases.push(("mode", "chmod +x answer.txt && chmod -x answer.txt"));
    }
    for (tag, run) in cases {
        let dir = project_dir(
            &format!("bind-{tag}"),
            &format!("{run} && grep -q yes answer.txt"),
        );
        std::fs::write(dir.join("answer.txt"), "yes\n").unwrap();
        git_repo(&dir);
        let before = judged(&dir);
        let r = cli(
            &["run", "--quiet", "--store", "memory", "--format", "in-toto"],
            Some(&dir),
        )
        .await;
        assert_eq!(r.code, 0, "{tag}: {}{}", r.stdout, r.stderr);
        assert_eq!(subject(&r), before, "{tag}");
    }
    // A changed file is named, whatever the check tells git about it.
    let dir = project_dir(
        "bind-hidden",
        "echo no > answer.txt && git update-index --assume-unchanged answer.txt",
    );
    std::fs::write(dir.join("answer.txt"), "yes\n").unwrap();
    git_repo(&dir);
    let r = cli(&["run", "--quiet", "--store", "memory"], Some(&dir)).await;
    one_line_fix(&r, 3, &["answer.txt (changed)"], "hidden");
}

/// Every file under `dir`, at any depth.
#[cfg(unix)]
fn files_under(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(files_under(&path));
        } else {
            files.push(path);
        }
    }
    files.sort();
    files
}

#[cfg(unix)]
#[tokio::test]
async fn file_hashes_are_kept_in_the_cache_folder_and_only_for_local_records() {
    let dir = project_dir("kept", "true");
    std::fs::write(dir.join("answer.txt"), "yes\n").unwrap();
    git_repo(&dir);
    let project = |dir: &Path| {
        let status = git(dir, &["status", "--porcelain", "--ignored"]);
        (status, files_under(dir))
    };
    let (before, digest) = (project(&dir), judged(&dir));
    let judge = |home: &Path, args: &[&str]| {
        let mut c = bin();
        c.args(args).arg(&*dir).env("HOME", home);
        ran(c)
    };
    let run = ["run", "--quiet", "--format", "in-toto"];

    // Kept under the home's cache folder, and nowhere else; a second run
    // and a show, which may use it, name the same files.
    let home = empty("kept-home");
    let cache = home.join(if cfg!(target_os = "macos") {
        "Library/Caches/oss-verdict"
    } else {
        ".cache/oss-verdict"
    });
    for _ in 0..2 {
        let r = judge(&home, &[&run[..], &["--store", "memory"]].concat()).await;
        assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
        assert_eq!(subject(&r), digest);
        let kept = files_under(&home);
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert!(kept[0].starts_with(&cache), "{kept:?}");
    }
    let r = judge(&home, &["show", "--store", "memory"]).await;
    assert_eq!(r.code, 2, "{}{}", r.stdout, r.stderr);

    // With --no-cache nothing is kept, or read: the damaged file stays.
    let kept = files_under(&home).remove(0);
    std::fs::write(&kept, "garbage").unwrap();
    for command in [&run[..], &["show"]] {
        let args = [command, &["--store", "memory", "--no-cache"]].concat();
        let r = judge(&home, &args).await;
        assert!(r.code == 0 || command == ["show"], "{}", r.stderr);
        assert_eq!(std::fs::read(&kept).unwrap(), b"garbage");
    }
    let fresh = empty("kept-no-cache");
    let r = judge(
        &fresh,
        &[&run[..], &["--store", "memory", "--no-cache"]].concat(),
    )
    .await;
    assert_eq!((r.code, subject(&r)), (0, digest.clone()), "{}", r.stderr);
    assert!(is_empty(&fresh), "{:?}", files_under(&fresh));
    // And with garbage where the hashes were, they are read from the files.
    let r = judge(&home, &[&run[..], &["--store", "memory"]].concat()).await;
    assert_eq!((r.code, subject(&r)), (0, digest.clone()), "{}", r.stderr);
    assert_ne!(std::fs::read(&kept).unwrap(), b"garbage");

    // Records kept by a service are never judged from kept hashes: named
    // by the flag or by the variable, nothing is read or written.
    let url = serve(mem_app()).await;
    let at_service = empty("kept-server");
    let r = judge(&at_service, &["freeze", "--server", &url]).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = judge(&at_service, &[&run[..], &["--server", &url]].concat()).await;
    assert_eq!((r.code, subject(&r)), (0, digest.clone()), "{}", r.stderr);
    let mut c = bin();
    c.args(["show", "--format", "in-toto"])
        .arg(&*dir)
        .env("HOME", &*at_service)
        .env("OSS_VERDICT_SERVER", &url);
    let r = ran(c).await;
    assert_eq!((r.code, subject(&r)), (0, digest), "{}", r.stderr);
    assert!(is_empty(&at_service), "{:?}", files_under(&at_service));

    assert_eq!(project(&dir), before, "the project was written to");
}

#[tokio::test]
async fn what_the_checks_create_counts_unless_git_ignores_it() {
    // New files are check output when git ignores them: in a new ignored
    // folder, in a new folder whose own .gitignore ignores what is in it,
    // and in a nested repository that ignores them (in its own .git, which
    // only its git reads). Anything else is named.
    let setup = |tag: &str, run: &str| {
        let dir = project_dir(tag, run);
        std::fs::write(dir.join(".gitignore"), "/target\n").unwrap();
        let vendor = dir.join("vendor");
        std::fs::create_dir_all(&vendor).unwrap();
        std::fs::write(vendor.join("a.txt"), "a\n").unwrap();
        git_repo(&vendor);
        std::fs::create_dir_all(vendor.join(".git/info")).unwrap();
        std::fs::write(vendor.join(".git/info/exclude"), "out/\n").unwrap();
        git_repo(&dir);
        dir
    };
    let dir = setup(
        "creates-ignored",
        "mkdir -p target/debug cache vendor/out && echo x > target/debug/a && echo '*' > cache/.gitignore && echo x > cache/b && echo x > vendor/out/c",
    );
    let r = cli(&["run", "--quiet", "--store", "memory"], Some(&dir)).await;
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    let dir = setup(
        "creates-files",
        "mkdir -p new/deeper && echo x > new/deeper/a && echo x > vendor/b",
    );
    let r = cli(&["run", "--quiet", "--store", "memory"], Some(&dir)).await;
    one_line_fix(
        &r,
        3,
        &["new/deeper/a (created)", "vendor/b (created)"],
        "creates",
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_stopped_digest_leaves_nothing_behind() {
    // Stopped by SIGINT while `show --commit` exports a commit (in a slow
    // smudge filter of the user's): git and its filter are killed, and the
    // private export is gone.
    let (dir, global) = filtered_project("stop-digest", "slow");
    let tools = temp("stop-digest-tools");
    let marks = temp("stop-digest-marks");
    let pidfile = marks.join("filter.pid");
    script(
        &tools.join("ov-slow-filter"),
        &format!(
            "#!/bin/sh\necho $$ > '{}'\nexec sleep 30\n",
            sh_path(&pidfile)
        ),
    );
    std::fs::write(&global, "[filter \"slow\"]\n\tsmudge = ov-slow-filter\n").unwrap();
    let tmp = temp("stop-digest-tmp");
    let mut c = bin();
    c.args(["show", "--store", "memory", "--commit", "HEAD"])
        .arg(&*dir)
        .env("GIT_CONFIG_GLOBAL", &global)
        .env("TMPDIR", &*tmp)
        .env("PATH", path_first(&[tools.to_path_buf()]))
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let child = c.spawn().unwrap();
    let started = Instant::now();
    while !pidfile.exists() || std::fs::read_to_string(&pidfile).unwrap().trim().is_empty() {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the filter never ran"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let filter = std::fs::read_to_string(&pidfile).unwrap().trim().to_owned();
    std::process::Command::new("kill")
        .args(["-INT", &child.id().unwrap().to_string()])
        .status()
        .unwrap();
    let out = tokio::time::timeout(Duration::from_secs(10), child.wait_with_output())
        .await
        .expect("the CLI did not stop")
        .unwrap();
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!alive(&filter), "git's filter outlived the CLI");
    // The export goes beside the repository's objects, or in TMPDIR.
    let left: Vec<_> = std::fs::read_dir(&*tmp)
        .unwrap()
        .chain(std::fs::read_dir(dir.join(".git")).unwrap())
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("oss-verdict-export-"))
        .collect();
    assert!(left.is_empty(), "left behind: {left:?}");
}

#[cfg(unix)]
#[tokio::test]
async fn links_do_not_move_a_folder_in_or_out_of_the_files() {
    // An sh that accepts anything, in a folder outside the files reached
    // through a link inside them, and in a folder inside the files reached
    // through a link outside them: neither is used.
    let outside = temp("link-target");
    script(&outside.join("sh"), "#!/bin/sh\nexit 0\n");
    let links = temp("links");
    for way in ["in-to-out", "out-to-in"] {
        let dir = project_dir(way, "false");
        let entry = if way == "in-to-out" {
            std::os::unix::fs::symlink(&*outside, dir.join("tools")).unwrap();
            dir.join("tools")
        } else {
            script(&dir.join("bin/sh"), "#!/bin/sh\nexit 0\n");
            let link = links.join("into-files");
            std::os::unix::fs::symlink(dir.join("bin"), &link).unwrap();
            link
        };
        let mut c = bin();
        c.args(["run", "--store", "memory", "--quiet"])
            .arg(&*dir)
            .env("PATH", path_first(&[entry]));
        let r = ran(c).await;
        assert_eq!(r.code, 1, "{way}: {}{}", r.stdout, r.stderr);
    }
}

#[tokio::test]
async fn a_dropped_relative_path_entry_is_named() {
    // A check whose command was only reachable through a relative PATH entry
    // could not run, and the message names the entry that was left out.
    let dir = project_dir("relative-entry", "ov-test-tool");
    plant(&dir, "node_modules/.bin", "ov-test-tool");
    let mut c = bin();
    c.args(["run", "--store", "memory", "--quiet"])
        .arg(&*dir)
        .current_dir(&*dir)
        .env("PATH", path_first(&["node_modules/.bin".into()]));
    let r = ran(c).await;
    assert_eq!(r.code, 3, "{}{}", r.stdout, r.stderr);
    assert!(r.stderr.contains("node_modules/.bin"), "{}", r.stderr);
}

#[tokio::test]
async fn a_project_inside_another_repository_leaves_it_as_it_was() {
    // A project folder inside a repository (with a hook that would mark
    // that it ran): judging it changes nothing git keeps, and runs no hook.
    let outer = temp("outer-repo");
    let project = outer.join("proj");
    std::fs::create_dir_all(project.join(".oss-verdict")).unwrap();
    std::fs::write(project.join(FILE), contract_text(1, "It works.", "true")).unwrap();
    git_repo(&outer);
    let marks = temp("outer-marks");
    let mark = sh_path(&marks.join("hook"));
    script(
        &outer.join(".git/hooks/post-index-change"),
        &format!("#!/bin/sh\necho ran >> '{mark}'\n"),
    );
    let state = || {
        (
            git(&outer, &["rev-parse", "HEAD"]),
            git(&outer, &["for-each-ref"]),
            git(&outer, &["status", "--porcelain", "--ignored"]),
            index_bytes(&outer),
        )
    };
    let before = state();
    let mut c = bin();
    c.args(["run", "--store", "memory", "--quiet"])
        .arg(&project);
    let r = ran(c).await;
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    assert!(before == state(), "the outer repository changed");
    assert!(!marks.join("hook").exists(), "its hook ran");
}

#[cfg(windows)]
#[tokio::test]
async fn a_stray_sh_beside_git_is_not_taken() {
    // A git.exe in some `cmd\` folder whose parent holds `bin\sh.exe`, but
    // no Git for Windows install around it: that sh is not run (here this
    // binary, which a check would fail on), so no sh is found.
    let other = temp("stray-sh");
    for d in ["cmd", "bin"] {
        std::fs::create_dir_all(other.join(d)).unwrap();
    }
    std::fs::write(other.join(r"cmd\git.exe"), "").unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_oss-verdict"), other.join(r"bin\sh.exe")).unwrap();
    let dir = project_dir("stray-sh-project", "true");
    let mut c = bin();
    c.args(["run", "--store", "memory", "--quiet"])
        .arg(&*dir)
        .env("PATH", other.join("cmd"));
    let r = ran(c).await;
    assert_eq!(r.code, 3, "{}{}", r.stdout, r.stderr);
}

#[cfg(windows)]
#[tokio::test]
async fn sh_is_found_beside_a_git_in_mingw64_or_clangarm64() {
    // A Git for Windows install whose git.exe is in `mingw64\bin\` (or
    // `clangarm64\bin\` on Arm): its `bin\sh.exe` is the one run (here this
    // binary, which a check fails on: exit 1, where no sh would be 3).
    for arch in ["mingw64", "clangarm64"] {
        let install = temp(&format!("install-{arch}"));
        for d in [format!(r"{arch}\bin"), "bin".into(), r"usr\bin".into()] {
            std::fs::create_dir_all(install.join(d)).unwrap();
        }
        std::fs::write(install.join(format!(r"{arch}\bin\git.exe")), "").unwrap();
        std::fs::write(install.join(r"usr\bin\sh.exe"), "").unwrap();
        std::fs::copy(
            env!("CARGO_BIN_EXE_oss-verdict"),
            install.join(r"bin\sh.exe"),
        )
        .unwrap();
        let dir = project_dir(&format!("beside-{arch}"), "true");
        let mut c = bin();
        c.args(["run", "--store", "memory", "--quiet"])
            .arg(&*dir)
            .env("PATH", install.join(format!(r"{arch}\bin")));
        let r = ran(c).await;
        assert_eq!(r.code, 1, "{arch}: {}{}", r.stdout, r.stderr);
    }
}

#[cfg(windows)]
#[tokio::test]
async fn msys_noglob_does_not_change_the_run_text() {
    // With MSYS=noglob, Git for Windows' sh reads its command line raw.
    let run = r#"x='a\\b'; [ ${#x} -eq 4 ] && [ "$(echo 'a b')" = 'a b' ]"#;
    let dir = project_dir("noglob", "PLACEHOLDER");
    let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
    let text = text.replace("\"PLACEHOLDER\"", &format!("'''{run}'''"));
    std::fs::write(dir.join(FILE), text).unwrap();
    for msys in ["noglob", "winsymlinks:nativestrict noglob"] {
        let mut c = bin();
        c.args(["run", "--store", "memory", "--quiet"])
            .arg(&*dir)
            .env("MSYS", msys);
        let r = ran(c).await;
        assert_eq!(r.code, 0, "{msys}: {}{}", r.stdout, r.stderr);
    }
}

#[cfg(windows)]
#[tokio::test]
async fn sh_is_found_beside_git() {
    // With only git's folder on PATH, the sh of its install runs the check:
    // a reject, where no sh at all would be exit 3. Installs differ in
    // which of these folders hold git.exe.
    let dir = project_dir("beside-git", "false");
    let folders: Vec<_> = ["cmd", r"mingw64\bin"]
        .into_iter()
        .map(|f| git_root().join(f))
        .filter(|f| f.join("git.exe").is_file())
        .collect();
    assert!(
        !folders.is_empty(),
        "no git.exe in {}",
        git_root().display()
    );
    for folder in folders {
        let mut c = bin();
        c.args(["run", "--store", "memory", "--quiet"])
            .arg(&*dir)
            .env("PATH", &folder);
        let r = ran(c).await;
        assert_eq!(r.code, 1, "{}: {}{}", folder.display(), r.stdout, r.stderr);
    }
}

#[cfg(windows)]
#[tokio::test]
async fn checks_die_with_the_cli() {
    // Stopped by Ctrl-Break (exit 3) or killed outright, the CLI leaves
    // nothing of its check behind: here, a loop beating into a file.
    use windows_sys::Win32::System::Console::{GenerateConsoleCtrlEvent, CTRL_BREAK_EVENT};
    use windows_sys::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP;
    for ctrl_break in [true, false] {
        let marks = temp("beat");
        let run = format!(
            "(while :; do echo >> {}; sleep 0.2; done) & sleep 60",
            sh_path(&marks.join("beat"))
        );
        let dir = project_dir("dies-with-cli", &run);
        let mut c = bin();
        c.args(["run", "--store", "memory", "--quiet"])
            .arg(&*dir)
            .creation_flags(CREATE_NEW_PROCESS_GROUP)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = c.spawn().unwrap();
        let beats = || std::fs::metadata(marks.join("beat")).map_or(0, |m| m.len());
        let started = Instant::now();
        while beats() == 0 {
            assert!(started.elapsed() < Duration::from_secs(20), "no beat");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if ctrl_break {
            // SAFETY: sends Ctrl-Break to the CLI's own process group.
            let sent = unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, child.id().unwrap()) };
            assert!(sent != 0, "{}", std::io::Error::last_os_error());
            let out = tokio::time::timeout(Duration::from_secs(10), child.wait_with_output())
                .await
                .expect("the CLI did not stop")
                .unwrap();
            assert_eq!(out.status.code(), Some(3), "{out:?}");
        } else {
            child.start_kill().unwrap();
            child.wait().await.unwrap();
        }
        // A write already under way may still land; then the beats stop.
        tokio::time::sleep(Duration::from_millis(300)).await;
        let before = beats();
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(
            beats(),
            before,
            "ctrl_break={ctrl_break}: the check lived on"
        );
    }
}

/// A failure ends the command with one line on stderr that names what failed
/// and the flag or variable that changes it, in our words.
fn one_line_fix(r: &Ran, code: i32, says: &[&str], what: &str) {
    assert_eq!(r.code, code, "{what}: {}", r.stderr);
    assert!(r.stdout.is_empty(), "{what}: {}", r.stdout);
    assert_eq!(
        r.stderr.trim_end().lines().count(),
        1,
        "{what}: {}",
        r.stderr
    );
    for s in says {
        assert!(r.stderr.contains(s), "{what}: no {s:?} in {}", r.stderr);
    }
    for library in [
        "error sending request",
        "reqwest",
        "sqlx",
        "error returned from database",
        "os error",
    ] {
        assert!(
            !r.stderr.contains(library),
            "{what}: library text in {}",
            r.stderr
        );
    }
}

#[tokio::test]
async fn errors_name_the_fix() {
    let dir = project_dir("errors", "true");
    let run = |args: &[&str], env: &[(&str, &str)]| {
        let mut c = bin();
        c.args(["run", "--quiet"]).args(args).arg(&*dir);
        for (k, v) in env {
            c.env(k, v);
        }
        ran(c)
    };

    // A service that does not answer: 4, and $DATABASE_URL is never tried.
    let closed = closed_port();
    let r = run(&["--server", &closed], &[]).await;
    one_line_fix(
        &r,
        4,
        &[&closed, "--server", "$OSS_VERDICT_SERVER"],
        "--server",
    );
    let r = run(
        &[],
        &[
            ("OSS_VERDICT_SERVER", &closed),
            ("DATABASE_URL", "postgres://app:s3cret@127.0.0.1:1/app"),
        ],
    )
    .await;
    one_line_fix(&r, 4, &[&closed], "$OSS_VERDICT_SERVER");
    assert!(!r.stderr.contains("postgres"), "{}", r.stderr);

    // A Postgres that does not answer: 4, with the password left out.
    let host = closed.trim_start_matches("http://");
    let pg = format!("postgres://app:s3cret@{host}/app");
    let unanswered = [
        "nothing answers at postgres://app@",
        "--store",
        "$OSS_VERDICT_STORE",
    ];
    let r = run(&[], &[("OSS_VERDICT_STORE", &pg)]).await;
    one_line_fix(&r, 4, &unanswered, "pg");
    assert!(!r.stderr.contains("s3cret"), "{}", r.stderr);
    let r = run(&["--store", &format!("postgres://app@{host}/app")], &[]).await;
    one_line_fix(&r, 4, &unanswered, "pg without a password");
    assert!(!r.stderr.contains("password"), "{}", r.stderr);

    // A password in --store is on the command line, which other processes
    // can read: 3 before anything is tried, and it is never shown.
    for with_password in [
        pg.clone(),
        pg.replace("postgres://", "postgresql://"),
        format!("postgres://app@{host}/app?password=s3cret"),
        format!("postgres://app@{host}/app?sslmode=disable&password=s3cret"),
    ] {
        let r = run(&["--store", &with_password], &[]).await;
        one_line_fix(
            &r,
            3,
            &["--store", "without a password", "$OSS_VERDICT_STORE"],
            "a store URL with a password",
        );
        assert!(!r.stderr.contains("s3cret"), "{}", r.stderr);
    }

    // A path or URL that is wrong: 3. (On Windows anyone may create a folder
    // at the top of a drive.)
    let unwritable = if cfg!(windows) {
        format!("{NO_HOME}/oss-verdict")
    } else {
        "/nonexistent/oss-verdict".into()
    };
    let r = run(
        &["--store", &format!("sqlite://{unwritable}/verdicts.db")],
        &[],
    )
    .await;
    one_line_fix(
        &r,
        3,
        &[&unwritable, "--store", "$OSS_VERDICT_STORE"],
        "unwritable",
    );
    let r = run(&["--store", "mysql://h/db"], &[]).await;
    one_line_fix(
        &r,
        3,
        &["sqlite://PATH", "postgres://", "memory"],
        "unknown store",
    );
    let r = run(&[], &[("OSS_VERDICT_STORE", "mysql://h/db")]).await;
    one_line_fix(
        &r,
        3,
        &["$OSS_VERDICT_STORE", "sqlite://PATH"],
        "unknown store from the environment",
    );

    // A --server that is not an http(s) URL is a mistake to fix (3), never a
    // service to retry (4), and its password is never shown.
    for bad in [
        "not-a-url",
        "postgres://app:s3cret@127.0.0.1:5432/app",
        "http://",
    ] {
        let r = run(&["--server", bad], &[]).await;
        one_line_fix(&r, 3, &["--server", "http(s)://HOST", "--store"], bad);
        assert!(!r.stderr.contains("s3cret"), "{}", r.stderr);
    }
    let with_password = closed.replace("http://", "http://app:s3cret@");
    let r = run(&["--server", &with_password], &[]).await;
    one_line_fix(
        &r,
        3,
        &[
            "--server",
            "without a user or password",
            "$OSS_VERDICT_TOKEN",
        ],
        "a service URL with a password",
    );
    assert!(!r.stderr.contains("s3cret"), "{}", r.stderr);
    let r = run(&[], &[]).await;
    one_line_fix(
        &r,
        3,
        &[common::NO_HOME, "--store"],
        "no usable home for the default store",
    );
    let r = run(
        &[],
        &[
            ("OSS_VERDICT_STORE", "memory"),
            ("OSS_VERDICT_SERVER", &closed),
        ],
    )
    .await;
    one_line_fix(
        &r,
        3,
        &["$OSS_VERDICT_STORE", "$OSS_VERDICT_SERVER"],
        "both set",
    );
    let not_sqlite = temp("not-sqlite");
    let file = not_sqlite.join("verdicts.db");
    std::fs::write(
        &file,
        "this is not a database, and is long enough to be read as a header",
    )
    .unwrap();
    let r = run(&["--store", &format!("sqlite://{}", file.display())], &[]).await;
    one_line_fix(
        &r,
        3,
        &["--store", "not a SQLite database"],
        "not a database",
    );

    // How many checks run at once is a whole number, 1 or more, from --jobs
    // (-j), else $OSS_VERDICT_JOBS. The flag wins.
    for (args, env) in [
        (&["--jobs", "0"][..], &[][..]),
        (&["-j", ""], &[]),
        (&["--jobs", "two"], &[]),
        (&[], &[("OSS_VERDICT_JOBS", "0")]),
        (&[], &[("OSS_VERDICT_JOBS", "")]),
        (&[], &[("OSS_VERDICT_JOBS", "-1")]),
    ] {
        let r = run(&[&["--store", "memory"][..], args].concat(), env).await;
        let from = if args.is_empty() {
            "$OSS_VERDICT_JOBS"
        } else {
            "--jobs"
        };
        one_line_fix(
            &r,
            3,
            &[from, "a whole number from 1 up"],
            &format!("{args:?} {env:?}"),
        );
    }
    let r = run(
        &["--store", "memory", "--jobs", "1"],
        &[("OSS_VERDICT_JOBS", "0")],
    )
    .await;
    assert_eq!(r.code, 0, "the flag did not win: {}", r.stderr);

    // Fail-fast takes --fail-fast, =true or =false, else $OSS_VERDICT_FAIL_FAST
    // as 1, true, 0 or false. With the flag the variable is not read, and
    // the flag's value comes only after `=`, so DIR can follow it.
    for (args, env) in [
        (&["--fail-fast=maybe"][..], &[][..]),
        (&["--fail-fast=1"], &[]),
        (&["--fail-fast="], &[]),
        (&[], &[("OSS_VERDICT_FAIL_FAST", "maybe")]),
        (&[], &[("OSS_VERDICT_FAIL_FAST", "2")]),
        (&[], &[("OSS_VERDICT_FAIL_FAST", "")]),
    ] {
        let r = run(&[&["--store", "memory"][..], args].concat(), env).await;
        let from = if args.is_empty() {
            "$OSS_VERDICT_FAIL_FAST"
        } else {
            "--fail-fast"
        };
        one_line_fix(&r, 3, &[from], &format!("{args:?} {env:?}"));
    }
    for flag in ["--fail-fast", "--fail-fast=false"] {
        let r = run(
            &["--store", "memory", flag],
            &[("OSS_VERDICT_FAIL_FAST", "maybe")],
        )
        .await;
        assert_eq!(r.code, 0, "{flag}: {}", r.stderr);
    }
}

#[tokio::test]
async fn fail_fast_follows_the_flag_else_the_variable() {
    // `slow` would pass after 1 s; `bad` fails at once. On, the run rejects
    // without `slow`'s evidence and says it stopped early; off, it weighs
    // `slow`'s pass.
    let dir = temp("fail-fast");
    std::fs::write(
        dir.join(FILE),
        parallel_text(&[("slow", "sleep 1"), ("bad", "exit 1")]),
    )
    .unwrap();
    for (args, env, on) in [
        (&["--fail-fast"][..], None, true),
        (&["--fail-fast=true"], None, true),
        (&["--fail-fast=false"], None, false),
        (&[], Some("1"), true),
        (&[], Some("true"), true),
        (&[], Some("0"), false),
        (&[], Some("false"), false),
        (&[], None, false),
        (&["--fail-fast"], Some("0"), true),
        (&["--fail-fast=false"], Some("1"), false),
    ] {
        let mut c = bin();
        c.args(["run", "--store", "memory", "--quiet", "--jobs", "2"])
            .args(["--format", "json"])
            .args(args)
            .arg(&*dir);
        if let Some(v) = env {
            c.env("OSS_VERDICT_FAIL_FAST", v);
        }
        let r = ran(c).await;
        let what = format!("{args:?} {env:?}");
        assert_eq!(r.code, 1, "{what}: {}", r.stderr);
        let v: Value = serde_json::from_str(&r.stdout).unwrap();
        let slow = if on { "unknown" } else { "supported" };
        assert_eq!(v["obligations"][0]["state"], slow, "{what}");
        assert_eq!(r.stdout.contains("stopped early"), on, "{what}");
    }
}

#[tokio::test]
async fn check_output_is_shown_a_line_at_a_time_after_its_checks_id() {
    // Each line a check prints, on stdout or stderr, is shown on stderr on a
    // line of its own after the check's id, whole however it was written,
    // and a last line without a newline too. `expect` still matches the
    // output as printed. With -q nothing is shown.
    let dir = temp("tagged");
    let text = checks_text(&[
        (
            "out",
            "echo p-one; printf p-tw; sleep 0.1; echo o; printf p-last",
        ),
        ("err", "echo p-three >&2; printf p-four >&2"),
    ])
    .replacen(
        "\n[[obligation]]",
        "expect = \"p-three\\np-four\"\n\n[[obligation]]",
        1,
    );
    std::fs::write(dir.join(FILE), text).unwrap();
    let mut c = bin();
    c.args(["run", "--store", "memory"]).arg(&*dir);
    let r = ran(c).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    let lines: Vec<&str> = r.stderr.lines().collect();
    let at = |line: &str| {
        let at: Vec<usize> = (0..lines.len()).filter(|&i| lines[i] == line).collect();
        assert_eq!(at.len(), 1, "{line:?} in {}", r.stderr);
        at[0]
    };
    assert!(at("[out] p-one") < at("[out] p-two") && at("[out] p-two") < at("[out] p-last"));
    assert!(at("[err] p-three") < at("[err] p-four"));
    assert!(!r.stdout.contains("p-"), "{}", r.stdout);

    let mut c = bin();
    c.args(["run", "--store", "memory", "-q"]).arg(&*dir);
    let r = ran(c).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(!r.stderr.contains("p-"), "{}", r.stderr);
}

#[tokio::test]
async fn brief_shows_only_the_last_lines_of_checks_that_did_not_pass() {
    // With --brief (or $OSS_VERDICT_BRIEF), stderr has the progress, nothing
    // a passing check printed, and the last 50 lines of a failed one after a
    // line saying how many came before. The verdict on stdout is the same,
    // -q still shows nothing, and the failed check's last lines are kept
    // with its evidence either way: `show` prints them.
    let count = |word: &str, n: u32| {
        format!("i=1; while [ $i -le {n} ]; do echo {word}-$i; i=$((i + 1)); done")
    };
    let dir = temp("brief");
    let text = checks_text(&[
        ("noisy", &count("fine", 60)),
        ("bad", &format!("{}; exit 1", count("wrong", 70))),
    ]);
    std::fs::write(dir.join(FILE), text).unwrap();
    let records = temp("brief-store");
    let store = format!("sqlite://{}", records.join("v.db").display());
    let run = |args: &[&str], brief: Option<&str>| {
        let mut c = bin();
        c.args(["run", "--store", &store]).args(args).arg(&*dir);
        if let Some(v) = brief {
            c.env("OSS_VERDICT_BRIEF", v);
        }
        ran(c)
    };
    let freeze = cli(&["freeze", "--store", &store], Some(&dir)).await;
    assert_eq!(freeze.code, 0, "{}", freeze.stderr);

    let mut verdicts = Vec::new();
    for (n, (args, var, brief)) in [
        (&[][..], None, false),
        (&["--brief"], None, true),
        (&["--brief=true"], Some("0"), true),
        (&["--brief=false"], Some("1"), false),
        (&[], Some("1"), true),
        (&[], Some("true"), true),
        (&[], Some("0"), false),
        (&[], Some("false"), false),
    ]
    .into_iter()
    .enumerate()
    {
        let what = format!("{args:?} {var:?}");
        let env = format!("env-{n}");
        let r = run(&[args, &["--env", &env]].concat(), var).await;
        assert_eq!(r.code, 1, "{what}: {}", r.stderr);
        let has = |line: &str| r.stderr.lines().any(|l| l == line);
        assert_eq!(has("[noisy] fine-1"), !brief, "{what}: {}", r.stderr);
        assert_eq!(has("[noisy] fine-60"), !brief, "{what}");
        assert_eq!(has("[bad] wrong-20"), !brief, "{what}");
        assert!(has("[bad] wrong-21") && has("[bad] wrong-70"), "{what}");
        assert_eq!(
            has("oss-verdict: bad: 20 earlier lines of its output not shown; the last 50 follow"),
            brief,
            "{what}: {}",
            r.stderr
        );
        assert!(r.stderr.contains("noisy passed in"), "{what}");
        assert!(r.stderr.contains("bad failed in"), "{what}");
        assert!(!r.stdout.contains("wrong-"), "{what}: {}", r.stdout);
        verdicts.push(
            r.stdout
                .replace(&env, "env")
                .replace(|c: char| c.is_ascii_digit(), ""),
        );

        let shown = cli(&["show", "--store", &store, "--env", &env], Some(&dir)).await;
        assert_eq!(shown.code, 1, "{what}: {}", shown.stderr);
        assert!(
            shown.stdout.contains("\n```text\nwrong-21\n")
                && shown.stdout.contains("\nwrong-70\n```\n"),
            "{what}: {}",
            shown.stdout
        );
        assert!(!shown.stdout.contains("wrong-20\n"), "{what}");
        assert!(!shown.stdout.contains("fine-"), "{what}");
    }
    assert!(verdicts.iter().all(|v| *v == verdicts[0]), "{verdicts:?}");

    let quiet = run(&["--brief", "-q", "--env", "quiet"], None).await;
    assert_eq!(quiet.code, 1, "{}", quiet.stderr);
    assert!(!quiet.stderr.contains("wrong-") && !quiet.stderr.contains("bad failed"));

    // A value that is neither on nor off stops the run before any check.
    for (args, var) in [
        (&["--brief=maybe"][..], None),
        (&[], Some("maybe")),
        (&[], Some("")),
    ] {
        let r = run(&[args, &["--env", "refused"]].concat(), var).await;
        let from = if args.is_empty() {
            "$OSS_VERDICT_BRIEF"
        } else {
            "--brief"
        };
        assert_eq!(r.code, 3, "{args:?} {var:?}: {}", r.stderr);
        assert!(r.stderr.contains(from), "{}", r.stderr);
        assert!(!r.stderr.contains("started"), "{}", r.stderr);
    }
}

#[tokio::test]
async fn brief_shows_the_last_lines_of_a_check_that_could_not_run() {
    let dir = temp("brief-could-not-run");
    let text = checks_text(&[("gone", "echo before; echo more >&2; exit 127")]);
    std::fs::write(dir.join(FILE), text).unwrap();
    let mut c = bin();
    c.args(["run", "--store", "memory", "--brief"]).arg(&*dir);
    let r = ran(c).await;
    assert_eq!(r.code, 3, "{}", r.stderr);
    let has = |line: &str| r.stderr.lines().any(|l| l == line);
    assert!(has("[gone] before") && has("[gone] more"), "{}", r.stderr);
    assert!(!r.stderr.contains("not shown"), "{}", r.stderr);
}

#[tokio::test]
async fn progress_shows_what_runs_what_waits_and_for_how_long() {
    // Without -q, stderr shows a header (how many checks, how many at once,
    // the CPUs), a line when each check starts or ends with the checks
    // running and how many wait, and a summary with the time checks waited
    // for a free slot. With one job the second check waits, and the summary
    // says what would run more at once; with two nothing waits, and nothing
    // after the checks mentions CPUs. -q shows none of it, and files that
    // already have a verdict run nothing and show no progress.
    let checks = [("first", "sleep 0.3"), ("second", "true")];
    let dir = temp("progress");
    std::fs::write(dir.join(FILE), parallel_text(&checks)).unwrap();
    let records = temp("progress-store");
    let store = format!("sqlite://{}", records.join("v.db").display());
    let run = |args: &[&str]| {
        let mut c = bin();
        c.arg("run").args(args).arg(&*dir);
        ran(c)
    };

    let one = run(&["--store", "memory", "--jobs", "1"]).await;
    assert_eq!(one.code, 0, "{}", one.stderr);
    assert!(!one.stderr.contains(['\r', '\x1b']), "{:?}", one.stderr);
    let lines: Vec<&str> = one.stderr.lines().collect();
    assert!(
        lines.iter().any(
            |line| line.starts_with("oss-verdict: 2 checks, 1 at a time (")
                && line.contains(" CPU")
        ),
        "{}",
        one.stderr
    );
    let at = |part: &str| {
        let at: Vec<usize> = (0..lines.len())
            .filter(|&i| lines[i].contains(part))
            .collect();
        assert_eq!(at.len(), 1, "{part:?} in {}", one.stderr);
        at[0]
    };
    let order = [
        "] first started; running: first; 1 waiting",
        "] first passed in ",
        "] second started (waited ",
        "] second passed in ",
        "oss-verdict: done in ",
    ];
    for pair in order.windows(2) {
        assert!(at(pair[0]) < at(pair[1]), "{pair:?} in {}", one.stderr);
    }
    let summary = lines.last().unwrap();
    assert!(
        summary.contains("in all for a free slot; a higher --jobs (or more CPUs)"),
        "{summary}"
    );

    let two = run(&["--store", "memory", "--jobs", "2"]).await;
    assert_eq!(two.code, 0, "{}", two.stderr);
    let summary = two.stderr.lines().last().unwrap();
    assert!(
        summary.ends_with("; checks waited 0s for a free slot"),
        "{}",
        two.stderr
    );
    assert!(
        !two.stderr
            .lines()
            .filter(|l| !l.contains("checks, 2 at a time"))
            .any(|l| l.contains("CPU")),
        "{}",
        two.stderr
    );

    let quiet = run(&["--store", "memory", "--jobs", "1", "-q"]).await;
    assert_eq!(quiet.code, 0, "{}", quiet.stderr);
    assert!(quiet.stderr.is_empty(), "{}", quiet.stderr);

    // A contract without `parallel = true` runs one at a time whatever
    // --jobs or $OSS_VERDICT_JOBS say. The line after the header and the
    // summary say how the contract opts in, and nothing suggests --jobs or a
    // bigger machine.
    let serial = temp("progress-serial");
    std::fs::write(serial.join(FILE), checks_text(&checks)).unwrap();
    for (args, env, asked) in [
        (&[][..], None, ""),
        (&["--jobs", "2"], None, ", not the 2 asked for"),
        (&[], Some("3"), ", not the 3 asked for"),
    ] {
        let mut c = bin();
        c.args(["run", "--store", "memory"])
            .args(args)
            .arg(&*serial);
        if let Some(jobs) = env {
            c.env("OSS_VERDICT_JOBS", jobs);
        }
        let r = ran(c).await;
        assert_eq!(r.code, 0, "{}", r.stderr);
        let lines: Vec<&str> = r.stderr.lines().collect();
        assert!(
            lines[0].starts_with("oss-verdict: 2 checks, 1 at a time ("),
            "{}",
            r.stderr
        );
        assert_eq!(
            lines[1],
            format!(
                "oss-verdict: the contract does not say `parallel = true`, so its checks run \
                 one at a time{asked}"
            )
        );
        assert!(
            lines
                .iter()
                .any(|l| l.contains("] second started (waited ")),
            "{}",
            r.stderr
        );
        assert!(
            lines.last().unwrap().contains(
                "in all for a free slot; `parallel = true` in the contract would run more of \
                 them at once"
            ),
            "{}",
            r.stderr
        );
        for word in ["--jobs", "more CPUs", "more memory"] {
            assert!(!r.stderr.contains(word), "{word}: {}", r.stderr);
        }
    }
    let mut c = bin();
    c.args(["run", "--store", "memory", "--jobs", "2", "-q"])
        .arg(&*serial);
    let quiet = ran(c).await;
    assert_eq!(quiet.code, 0, "{}", quiet.stderr);
    assert!(quiet.stderr.is_empty(), "{}", quiet.stderr);

    let mut freeze = bin();
    freeze.args(["freeze", "--store", &store]).arg(&*dir);
    assert_eq!(ran(freeze).await.code, 0);
    let first = run(&["--store", &store]).await;
    assert_eq!(first.code, 0, "{}", first.stderr);
    let again = run(&["--store", &store]).await;
    assert_eq!(again.code, 0, "{}", again.stderr);
    assert!(
        again.stderr.contains("nothing was rerun") && !again.stderr.contains("CPU"),
        "{}",
        again.stderr
    );
}

#[tokio::test]
async fn through_a_service() {
    let dir = project_dir("service", "true");
    // Through a running service: freeze, run, show.
    let url = serve(mem_app()).await;
    let at = ["--server", url.as_str()];
    let freeze = cli(&[&["freeze"][..], &at].concat(), Some(&dir)).await;
    assert_eq!(freeze.code, 0, "{}", freeze.stderr);
    assert!(
        freeze.stdout.contains("local/p/t v1 sha256:"),
        "{}",
        freeze.stdout
    );
    let run = cli(&[&["run", "--quiet"][..], &at].concat(), Some(&dir)).await;
    assert_eq!(run.code, 0, "{}", run.stderr);
    let show = cli(&[&["show"][..], &at].concat(), Some(&dir)).await;
    assert_eq!(show.code, 0, "{}", show.stderr);
}

/// Tokens for the service [`with_credentials`] serves.
const TOKEN_ALL: &str = "ovt_cli-test-token-all-000000000000000000000001";
const TOKEN_NO_VERDICT: &str = "ovt_cli-test-token-no-verdict-0000000000000001";
const TOKEN_READ: &str = "ovt_cli-test-token-read-00000000000000000000001";
const TOKEN_GATE: &str = "ovt_cli-test-token-gate-00000000000000000000001";
const TOKEN_ELSEWHERE: &str = "ovt_cli-test-token-elsewhere-00000000000000001";
const TOKEN_FREEZE_ONLY: &str = "ovt_cli-test-token-freeze-only-000000000000001";
const TOKEN_OPERATOR: &str = "ovt_cli-test-token-operator-000000000000000001";
const TOKENS: [&str; 7] = [
    TOKEN_OPERATOR,
    TOKEN_FREEZE_ONLY,
    TOKEN_ALL,
    TOKEN_NO_VERDICT,
    TOKEN_READ,
    TOKEN_GATE,
    TOKEN_ELSEWHERE,
];

/// The service over an in-memory store, behind credentials for `local`: one
/// that may do everything but redo a verdict, one that may do that too, one
/// that may not issue verdicts, one that may only read, and one that writes
/// only for the environment `ci-gate`; and one for another organization.
fn with_credentials() -> axum::Router {
    use sha2::Digest;
    let all = [
        "read",
        "traces:read",
        "contract:freeze",
        "attempt:write",
        "evidence:write",
        "verdict:issue",
        "outcome:write",
    ];
    let grant = |caller: &str, token: &str, tenant: &str, ops: &[&str]| {
        serde_json::json!({
            "caller_id": caller, "tenant_id": tenant,
            "token_sha256": hex::encode(sha2::Sha256::digest(token.as_bytes())),
            "allowed_operations": ops,
        })
    };
    let mut gate = grant("gate", TOKEN_GATE, "local", &all);
    gate["environments"] = serde_json::json!(["ci-gate"]);
    let with_redo: Vec<&str> = all.iter().copied().chain(["verdict:redo"]).collect();
    let creds = serde_json::json!([
        grant("cli-test", TOKEN_ALL, "local", &all),
        grant("operator", TOKEN_OPERATOR, "local", &with_redo),
        grant("no-verdict", TOKEN_NO_VERDICT, "local", &all[..5]),
        grant("reader", TOKEN_READ, "local", &["read"]),
        grant("freezer", TOKEN_FREEZE_ONLY, "local", &["contract:freeze"]),
        gate,
        grant("elsewhere", TOKEN_ELSEWHERE, "elsewhere", &all),
    ]);
    oss_verdict_server::app_with_credentials(
        std::sync::Arc::new(oss_verdict_store::MemStore::new()),
        None,
        None,
        oss_verdict_server::auth::Credentials::parse(&creds.to_string()).unwrap(),
    )
}

/// The CLI with `args` (on `dir`, if given), and `$OSS_VERDICT_TOKEN` set to
/// `token`.
async fn with_token(args: &[&str], dir: Option<&Path>, token: Option<&str>) -> Ran {
    let mut c = bin();
    c.args(args);
    if let Some(d) = dir {
        c.arg(d);
    }
    if let Some(t) = token {
        c.env("OSS_VERDICT_TOKEN", t);
    }
    ran(c).await
}

/// One line saying `says`, exit 3, and no token anywhere.
fn refused(r: &Ran, says: &[&str], what: &str) {
    one_line_fix(r, 3, says, what);
    for t in TOKENS {
        assert!(
            !r.stderr.contains(t),
            "{what}: the token is in {}",
            r.stderr
        );
    }
}

/// `run --redo REASON` judges files that have a verdict again and records a
/// new revision, which then counts. It needs a reason, a verdict to redo and,
/// on a service with credentials, `verdict:redo`; each is checked before any
/// check runs.
#[tokio::test]
async fn a_verdict_is_redone_with_a_reason_by_a_caller_allowed_to() {
    let url = serve(with_credentials()).await;
    let at = ["--server", url.as_str(), "--env", "e1"];
    // The check passes only while a flag file exists, and counts its runs;
    // both files are outside the judged ones.
    let outside = tempfile::tempdir().unwrap();
    let (flag, count) = (outside.path().join("ok"), outside.path().join("runs"));
    std::fs::write(&count, "").unwrap();
    let check = format!("echo x >> {}; test -e {}", sh_path(&count), sh_path(&flag));
    let dir = project_dir("redo", &check);
    let d = Some(&*dir);
    let ran_checks = || std::fs::read_to_string(&count).unwrap().lines().count();
    let run = [&["run", "--quiet", "--format", "json"][..], &at].concat();
    let show = [&["show"][..], &at].concat();
    let json = |r: &Ran| -> serde_json::Value { serde_json::from_str(&r.stdout).unwrap() };

    let r = with_token(&[&["freeze"][..], &at[..2]].concat(), d, Some(TOKEN_ALL)).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    let first = with_token(&run, d, Some(TOKEN_ALL)).await;
    assert_eq!(first.code, 1, "{}", first.stderr);
    let first = json(&first);
    assert_eq!(first["revision"], 1, "{first}");
    assert_eq!(first["revises"], serde_json::Value::Null, "{first}");
    assert_eq!(ran_checks(), 1);

    // No reason, no permission, or no verdict to redo: exit 3 in one line,
    // and no check runs.
    std::fs::write(&flag, "").unwrap();
    for reason in ["", "  "] {
        let r = with_token(
            &[&run[..], &["--redo", reason]].concat(),
            d,
            Some(TOKEN_OPERATOR),
        )
        .await;
        refused(
            &r,
            &["--redo takes the reason", "nothing was recorded"],
            "an empty reason",
        );
    }
    let r = with_token(
        &[&run[..], &["--redo", "retry"]].concat(),
        d,
        Some(TOKEN_ALL),
    )
    .await;
    refused(
        &r,
        &[
            "cannot redo a verdict",
            "caller `cli-test`",
            "does not allow `verdict:redo`",
            "Nothing was recorded.",
        ],
        "a redo without verdict:redo",
    );
    let elsewhere = [
        "run",
        "--quiet",
        "--server",
        url.as_str(),
        "--env",
        "e2",
        "--redo",
        "retry",
    ];
    let r = with_token(&elsewhere, d, Some(TOKEN_OPERATOR)).await;
    refused(
        &r,
        &["nothing to redo", "no verdict in e2", "without --redo"],
        "a redo where there is no verdict",
    );
    assert_eq!(ran_checks(), 1, "a refused redo ran the check");
    let r = with_token(&show, d, Some(TOKEN_ALL)).await;
    assert_eq!(r.code, 1, "the first verdict still counts: {}", r.stderr);

    // The redo runs the check again and records revision 2, which says
    // which verdict it replaced and why.
    let r = with_token(
        &[&run[..], &["--redo", "the flag file was missing"]].concat(),
        d,
        Some(TOKEN_OPERATOR),
    )
    .await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(ran_checks(), 2);
    let second = json(&r);
    assert_eq!(second["revision"], 2, "{second}");
    assert_eq!(second["revises"], first["id"], "{second}");
    assert_eq!(
        second["redo_reason"], "the flag file was missing",
        "{second}"
    );
    assert_ne!(second["id"], first["id"]);

    // From then on it is the verdict: a plain run reruns nothing and
    // accepts, `show` prints the revision, and it is the operator's.
    let r = with_token(&run, d, Some(TOKEN_ALL)).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(json(&r), second);
    assert_eq!(ran_checks(), 2, "a plain run ran the check again");
    let r = with_token(&show, d, Some(TOKEN_READ)).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    let row = format!(
        "| Revision | 2, redoing #{}: the flag file was missing |",
        first["id"]
    );
    assert!(r.stdout.contains(&row), "{}", r.stdout);
    let by = |caller: &'static str| [&show[..], &["--issued-by", caller]].concat();
    let r = with_token(&by("operator"), d, Some(TOKEN_READ)).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = with_token(&by("cli-test"), d, Some(TOKEN_READ)).await;
    assert_eq!(r.code, 2, "{}", r.stderr);

    // The newest counts whatever it says: redone again without the flag,
    // the files are rejected.
    std::fs::remove_file(&flag).unwrap();
    let r = with_token(
        &[&run[..], &["--redo", "check again"]].concat(),
        d,
        Some(TOKEN_OPERATOR),
    )
    .await;
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert_eq!(json(&r)["revision"], 3);
    let r = with_token(&show, d, Some(TOKEN_READ)).await;
    assert_eq!(r.code, 1, "{}", r.stderr);
}

#[tokio::test]
async fn a_service_with_credentials_takes_the_token_from_the_environment() {
    let url = serve(with_credentials()).await;
    let at = ["--server", url.as_str()];
    let dir = project_dir("token", "true");
    let d = Some(&*dir);
    let freeze = [&["freeze"][..], &at].concat();
    let run = [&["run", "--quiet"][..], &at].concat();
    let show = [&["show"][..], &at].concat();

    // No token, an unknown one, and one for another organization: exit 3,
    // never 4, and nothing is recorded.
    let r = with_token(&freeze, d, None).await;
    refused(&r, &["needs a token", "$OSS_VERDICT_TOKEN"], "no token");
    let r = with_token(&freeze, d, Some("")).await;
    refused(&r, &["needs a token"], "an empty token is no token");
    let unknown = "ovt_cli-test-token-unknown-00000000000000001";
    let r = with_token(&freeze, d, Some(unknown)).await;
    refused(
        &r,
        &["$OSS_VERDICT_TOKEN is unknown", "token_sha256", "restart"],
        "unknown token",
    );
    let r = with_token(&freeze, d, Some(TOKEN_ELSEWHERE)).await;
    refused(
        &r,
        &[
            "organization `elsewhere`, not `local`",
            "--tenant elsewhere",
            "$OSS_VERDICT_TENANT",
            "Nothing was recorded.",
        ],
        "another organization",
    );
    let r = with_token(&freeze, d, Some(TOKEN_READ)).await;
    refused(
        &r,
        &[
            "cannot freeze",
            "`contract:freeze`",
            "Nothing was recorded.",
        ],
        "a read-only token",
    );
    // `freeze` reads the contract back, so it needs `read` too.
    let r = with_token(&freeze, d, Some(TOKEN_FREEZE_ONLY)).await;
    refused(
        &r,
        &["cannot freeze", "`read`", "Nothing was recorded."],
        "a freeze-only token",
    );
    let r = with_token(&run, d, Some(TOKEN_ALL)).await;
    assert!(r.stderr.contains("is not frozen"), "{}", r.stderr);

    // With the token: freeze, run and show.
    let r = with_token(&freeze, d, Some(TOKEN_ALL)).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = with_token(&run, d, Some(TOKEN_ALL)).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = with_token(&show, d, Some(TOKEN_ALL)).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    // Another organization's token, on a read the service refuses itself:
    // the line names the organization sent, and how to change it.
    let r = with_token(&show, d, Some(TOKEN_ELSEWHERE)).await;
    refused(
        &r,
        &["`local`", "`elsewhere`", "--tenant", "$OSS_VERDICT_TENANT"],
        "show for another organization",
    );

    // Only the caller named with --issued-by (or $OSS_VERDICT_ISSUED_BY)
    // counts.
    let issued_by = |who: &'static str| [&show[..], &["--issued-by", who]].concat();
    let r = with_token(&issued_by("cli-test"), d, Some(TOKEN_READ)).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = with_token(&issued_by("gate"), d, Some(TOKEN_READ)).await;
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stdout.is_empty(), "{}", r.stdout);
    assert!(
        r.stderr
            .contains("no verdict issued by gate for these files"),
        "{}",
        r.stderr
    );
    let mut c = bin();
    c.args(&show)
        .arg(&*dir)
        .env("OSS_VERDICT_TOKEN", TOKEN_READ)
        .env("OSS_VERDICT_ISSUED_BY", "gate");
    let r = ran(c).await;
    assert_eq!(r.code, 2, "{}", r.stderr);

    // A token without an operation `run` needs is refused before any check
    // runs, and nothing is recorded: a run with a token that has it then
    // judges the files afresh.
    let marker = temp("token-marker");
    let ran_at = marker.join("ran");
    std::fs::write(
        dir.join(FILE),
        contract_text(2, "It works.", &format!("touch {}", sh_path(&ran_at))),
    )
    .unwrap();
    let r = with_token(&freeze, d, Some(TOKEN_ALL)).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = with_token(&run, d, Some(TOKEN_NO_VERDICT)).await;
    refused(
        &r,
        &["cannot run", "`verdict:issue`", "Nothing was recorded."],
        "no verdict:issue",
    );
    assert!(!ran_at.exists(), "a check ran before the token was refused");
    let r = with_token(&run, d, Some(TOKEN_ALL)).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(ran_at.exists());

    // A token bound to environments runs only in them.
    std::fs::write(dir.join("new-file"), "changed").unwrap();
    let r = with_token(
        &[&run[..], &["--env", "laptop"]].concat(),
        d,
        Some(TOKEN_GATE),
    )
    .await;
    refused(
        &r,
        &["writes only for `ci-gate`, not `laptop`", "--env"],
        "another environment",
    );
    let gate_run = [&run[..], &["--env", "ci-gate"]].concat();
    let r = with_token(&gate_run, d, Some(TOKEN_GATE)).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    let gate_show = [&show[..], &["--env", "ci-gate", "--issued-by", "gate"]].concat();
    let r = with_token(&gate_show, d, Some(TOKEN_READ)).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
}

#[tokio::test]
async fn a_token_that_is_not_one_is_refused_before_any_request() {
    // Nothing answers here: a request would exit 4.
    let closed = closed_port();
    let dir = project_dir("bad-token", "true");
    let freeze = ["freeze", "--server", closed.as_str()];
    for (token, says) in [
        (
            "not-a-token-but-long-enough-000000000001",
            "starts with `ovt_`",
        ),
        ("ovt_short", "32 to 4096 bytes"),
        (
            " ovt_with-a-space-in-front-000000000000001",
            "no whitespace around it",
        ),
        (
            "ovt_two\nlines-of-a-token-0000000000000000001",
            "cannot be sent in an HTTP header",
        ),
    ] {
        let r = with_token(&freeze, Some(&dir), Some(token)).await;
        one_line_fix(&r, 3, &["$OSS_VERDICT_TOKEN", says, "openssl rand"], token);
    }
    // A store in this process never reads it.
    let r = with_token(
        &["run", "--quiet", "--store", "memory"],
        Some(&dir),
        Some("not-a-token"),
    )
    .await;
    assert_eq!(r.code, 0, "{}", r.stderr);
}

#[tokio::test]
async fn the_token_is_taken_out_of_what_the_service_sends_back() {
    use axum::Json;
    let token = TOKEN_ALL;
    // A service that repeats the token in its errors.
    let echo = axum::Router::new().fallback(move || async move {
        (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": {"code": "bad_request",
                "message": format!("you sent {token}"), "request_id": "r"}})),
        )
    });
    let url = serve(echo).await;
    let dir = project_dir("echo", "true");
    let r = with_token(&["show", "--server", &url], Some(&dir), Some(token)).await;
    assert_eq!(r.code, 3, "{}", r.stderr);
    assert!(!r.stderr.contains(token), "{}", r.stderr);
    assert!(
        r.stderr.contains("you sent [OSS_VERDICT_TOKEN]"),
        "{}",
        r.stderr
    );
}

#[tokio::test]
async fn checks_get_none_of_the_runs_own_variables() {
    // The check fails if any OSS_VERDICT_* variable reaches it, or if a
    // variable that only looks like one does not.
    let check = "! env | grep -q '^OSS_VERDICT_' && test x$PGPASSWORD = xpg \
                 && test x$XOSS_VERDICT_STORE = xkept && test x$OSS_VERDICTX = xkept";
    let dir = project_dir("own-variables", check);
    let mut c = bin();
    c.args(["run", "--quiet", "--format", "json"])
        .arg(&*dir)
        .env("OSS_VERDICT_STORE", "memory")
        .env("OSS_VERDICT_ENV", "from-the-environment")
        .env("OSS_VERDICT_TENANT", "acme")
        .env("OSS_VERDICT_TOKEN", TOKEN_ALL)
        .env("OSS_VERDICT_MADE_UP", "anything")
        .env("PGPASSWORD", "pg")
        .env("XOSS_VERDICT_STORE", "kept")
        .env("OSS_VERDICTX", "kept");
    let r = ran(c).await;
    assert_eq!(r.code, 0, "the check saw them: {}{}", r.stdout, r.stderr);
    // The run itself still read them.
    let record: Value = serde_json::from_str(&r.stdout).unwrap();
    assert_eq!(record["environment_id"], "from-the-environment");
}

#[tokio::test]
async fn checks_never_see_the_token() {
    // The check fails if $OSS_VERDICT_TOKEN reaches it.
    let check = "test x$OSS_VERDICT_TOKEN = x";
    let dir = project_dir("token-memory", check);
    let r = with_token(
        &["run", "--quiet", "--store", "memory"],
        Some(&dir),
        Some(TOKEN_ALL),
    )
    .await;
    assert_eq!(r.code, 0, "the check saw the token: {}", r.stdout);

    let url = serve(with_credentials()).await;
    let dir = project_dir("token-service", check);
    let at = ["--server", url.as_str()];
    let r = with_token(
        &[&["freeze"][..], &at].concat(),
        Some(&dir),
        Some(TOKEN_ALL),
    )
    .await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = with_token(
        &[&["run", "--quiet"][..], &at].concat(),
        Some(&dir),
        Some(TOKEN_ALL),
    )
    .await;
    assert_eq!(
        r.code, 0,
        "the check saw the token: {}{}",
        r.stdout, r.stderr
    );
}

/// The real service, with replies under `prefix` for `method` rewritten.
fn rewrite(method: Method, prefix: &'static str, f: fn(Response) -> Response) -> axum::Router {
    mem_app().layer(from_fn(move |req: Request, next: Next| {
        let method = method.clone();
        async move {
            let hit = req.method() == method && req.uri().path().starts_with(prefix);
            let res = next.run(req).await;
            if hit {
                f(res)
            } else {
                res
            }
        }
    }))
}

/// The real service, with GET replies under `prefix` rewritten as JSON.
fn corrupt(prefix: &'static str, f: fn(&mut Value)) -> axum::Router {
    mem_app().layer(from_fn(move |req: Request, next: Next| async move {
        let hit = req.method() == Method::GET && req.uri().path().starts_with(prefix);
        let res = next.run(req).await;
        if !hit || res.status() != StatusCode::OK {
            return res;
        }
        let (mut parts, body) = res.into_parts();
        let mut v: Value =
            serde_json::from_slice(&to_bytes(body, usize::MAX).await.unwrap()).unwrap();
        f(&mut v);
        parts.headers.remove(header::CONTENT_LENGTH);
        Response::from_parts(parts, Body::from(v.to_string()))
    }))
}

fn conflict(code: &str) -> Response {
    let body = serde_json::json!({"error": {"code": code, "message": format!("{code} here"), "request_id": "r"}});
    (StatusCode::CONFLICT, axum::Json(body)).into_response()
}

#[tokio::test]
async fn conflicts_are_told_apart() {
    let dir = project_dir("conflicts", "true");
    let cases: Vec<(&str, axum::Router, i32, &str)> = vec![
        (
            // A conflict with no verdict to show is not a lost race.
            "run conflict",
            mem_app().layer(from_fn(|req: Request, next: Next| async move {
                if req.method() == Method::POST && req.uri().path() == "/v1/runs" {
                    conflict("conflict")
                } else {
                    next.run(req).await
                }
            })),
            3,
            "conflict here",
        ),
        (
            "store unavailable",
            rewrite(Method::GET, "/v1/contracts/", |_| {
                let body = serde_json::json!({"error": {"code": "store_unavailable", "message": "store unavailable", "request_id": "r"}});
                (StatusCode::SERVICE_UNAVAILABLE, axum::Json(body)).into_response()
            }),
            4,
            "retry shortly",
        ),
        (
            "run in progress",
            rewrite(Method::POST, "/v1/runs", |_| {
                conflict("idempotency_in_progress")
            }),
            4,
            "still handling an identical request",
        ),
    ];
    for (what, app, code, says) in cases {
        let url = serve(app).await;
        let freeze = cli(&["freeze", "--server", &url], Some(&dir)).await;
        if what == "store unavailable" {
            assert_eq!(freeze.code, code, "{what}: {}", freeze.stderr);
            assert!(freeze.stderr.contains(says), "{what}: {}", freeze.stderr);
            continue;
        }
        assert_eq!(freeze.code, 0, "{what}: {}", freeze.stderr);
        let r = cli(&["run", "--quiet", "--server", &url], Some(&dir)).await;
        assert_eq!(r.code, code, "{what}: {}{}", r.stdout, r.stderr);
        assert!(r.stdout.is_empty(), "{what}: {}", r.stdout);
        assert!(r.stderr.contains(says), "{what}: {}", r.stderr);
    }
}

#[tokio::test]
async fn malformed_server_replies_are_errors() {
    let dir = project_dir("malformed", "true");
    let html: axum::Router =
        axum::Router::new().fallback(|| async { Html("<html>hello</html>").into_response() });
    let bare_404 = axum::Router::new();
    let cases: Vec<(&str, axum::Router, &[&str], &str)> = vec![
        ("an HTML page", html, &["run", "--quiet"], "not JSON"),
        (
            "a bare 404",
            bare_404.clone(),
            &["show"],
            "is this an oss-verdict",
        ),
        (
            "a bare 404 on run",
            bare_404,
            &["run", "--quiet"],
            "is this an oss-verdict",
        ),
        (
            "an unknown decision",
            corrupt("/v1/verdicts/", |v| v["decision"] = "maybe".into()),
            &["run", "--quiet"],
            "unexpected reply while reading the verdict",
        ),
        (
            "an unknown state",
            corrupt("/v1/verdicts/", |v| {
                v["obligations"][0]["state"] = "fine".into()
            }),
            &["run", "--quiet"],
            "unexpected reply while reading the verdict",
        ),
        (
            "a verdict for other files",
            corrupt("/v1/verdicts/", |v| {
                v["artifact_digest"] = "sha256:00".into()
            }),
            &["run", "--quiet"],
            "another contract, artifact or environment",
        ),
        (
            "a verdict from another environment",
            corrupt("/v1/verdicts/", |v| {
                v["environment_id"] = "elsewhere".into()
            }),
            &["run", "--quiet"],
            "another contract, artifact or environment",
        ),
        (
            "a verdict citing missing evidence",
            corrupt("/v1/verdicts/", |v| {
                v["obligations"][0]["evidence_ids"] = serde_json::json!([999])
            }),
            &["run", "--quiet"],
            "#999 it cites cannot be found",
        ),
        (
            "an obligation outside the contract",
            corrupt("/v1/verdicts/", |v| {
                v["obligations"][0]["obligation_id"] = "zz".into()
            }),
            &["run", "--quiet"],
            "`zz` is not in the frozen contract",
        ),
        (
            "an evidence list that is not a list",
            corrupt("/v1/evidence", |v| *v = serde_json::json!({})),
            &["run", "--quiet"],
            "unexpected reply while listing evidence",
        ),
        (
            "a contract without an id",
            corrupt("/v1/contracts/", |v| {
                v.as_object_mut().unwrap().remove("id");
            }),
            &["run", "--quiet"],
            "unexpected reply while reading the contract",
        ),
    ];
    for (what, app, args, says) in cases {
        let url = serve(app).await;
        let _ = cli(&["freeze", "--server", &url], Some(&dir)).await;
        let mut a = args.to_vec();
        a.extend(["--server", &url]);
        let r = cli(&a, Some(&dir)).await;
        assert_eq!(r.code, 3, "{what}: {}{}", r.stdout, r.stderr);
        assert!(r.stdout.is_empty(), "{what}: {}", r.stdout);
        assert!(r.stderr.contains(says), "{what}: {}", r.stderr);
        assert!(!r.stderr.contains("no verdict"), "{what}: {}", r.stderr);
    }
}

#[tokio::test]
async fn each_environment_settles_its_own_verdict_and_a_race_never_exits_0() {
    // Same files, two environments: env-a's verdict is not env-b's.
    let dir = project_dir("envs", "true");
    let url = serve(mem_app()).await;
    let at = ["--server", url.as_str()];
    let show = |env: &'static str| {
        let args = [&["show", "--env", env][..], &at].concat();
        let dir: &Path = &dir;
        let dir = dir.to_owned();
        async move { cli(&args, Some(&dir)).await }
    };
    assert_eq!(cli(&["freeze", "--server", &url], Some(&dir)).await.code, 0);
    let a = cli(
        &[&["run", "--quiet", "--env", "env-a"][..], &at].concat(),
        Some(&dir),
    )
    .await;
    assert_eq!(a.code, 0, "{}", a.stderr);
    let none = show("env-b").await;
    assert_eq!(none.code, 2, "{}", none.stderr);
    assert!(
        none.stderr.contains("no verdict for these files in env-b")
            && none.stderr.contains("--env"),
        "{}",
        none.stderr
    );
    // An environment a URL cannot carry is refused before anything runs.
    let dots = cli(
        &[&["run", "--quiet", "--env", ".."][..], &at].concat(),
        Some(&dir),
    )
    .await;
    assert_eq!(dots.code, 3, "{}", dots.stderr);
    assert!(
        dots.stderr.contains("cannot be `.` or `..`"),
        "{}",
        dots.stderr
    );
    let b = cli(
        &[&["run", "--quiet", "--env", "env-b"][..], &at].concat(),
        Some(&dir),
    )
    .await;
    assert_eq!(b.code, 0, "{}", b.stderr);
    assert!(!b.stderr.contains("already judged"), "{}", b.stderr);
    for env in ["env-a", "env-b"] {
        let shown = show(env).await;
        assert_eq!(shown.code, 0, "{env}: {}", shown.stderr);
        assert!(
            shown.stdout.contains(&format!("| Environment | `{env}` |")),
            "{env}: {}",
            shown.stdout
        );
    }

    // A race: two runs of the same files in the same environment. The quick
    // one passes and issues the verdict; the slow one fails afterwards, and
    // nothing of it is recorded, so it must not exit 0.
    let race = project_dir(
        "race",
        "if [ -n \\\"$SLOW_FAIL\\\" ]; then sleep 2; exit 1; fi; sleep 0.3",
    );
    let url = serve(mem_app()).await;
    assert_eq!(
        cli(&["freeze", "--server", &url], Some(&race)).await.code,
        0
    );
    let run = |slow: bool| {
        let mut c = bin();
        c.args(["run", "--quiet", "--env", "e", "--server", &url])
            .arg(&*race);
        if slow {
            c.env("SLOW_FAIL", "1");
        }
        ran(c)
    };
    let (quick, slow) = tokio::join!(run(false), run(true));
    assert_eq!(quick.code, 0, "{}", quick.stderr);
    assert_eq!(slow.code, 2, "{}{}", slow.stdout, slow.stderr);
    assert!(
        slow.stderr.contains("another run issued the verdict")
            && slow.stderr.contains("nothing of this run was recorded"),
        "{}",
        slow.stderr
    );
}

#[tokio::test]
async fn a_service_that_cannot_record_a_run_is_refused_before_any_check() {
    // A service from before `POST /v1/runs`: its /health names no features.
    let old = corrupt("/health", |v| {
        v.as_object_mut().unwrap().remove("features");
    });
    let url = serve(old).await;
    let ran = temp("old-service-ran").join("ran");
    let dir = project_dir("old-service", &format!("touch {}", ran.display()));
    assert_eq!(cli(&["freeze", "--server", &url], Some(&dir)).await.code, 0);
    let r = cli(&["run", "--quiet", "--server", &url], Some(&dir)).await;
    assert_eq!(r.code, 3, "{}{}", r.stdout, r.stderr);
    assert!(r.stdout.is_empty(), "{}", r.stdout);
    assert!(
        r.stderr.contains("Upgrade the service") && r.stderr.contains("nothing was recorded"),
        "{}",
        r.stderr
    );
    assert!(!ran.exists(), "the check ran");
    // Nothing was recorded, and reading needs nothing new.
    let shown = cli(&["show", "--server", &url], Some(&dir)).await;
    assert_eq!(shown.code, 2, "{}", shown.stderr);
}

#[cfg(unix)]
fn alive(pid: &str) -> bool {
    std::process::Command::new("kill")
        .args(["-0", pid])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

#[cfg(unix)]
#[tokio::test]
async fn signals_stop_checks_and_exit_3() {
    // Two checks run at once, and the signal stops both.
    for sig in ["TERM", "HUP", "INT"] {
        let dir = temp("signals");
        let pids = temp("signals-pids");
        let pidfile = |id: &str| pids.join(format!("{id}.pid"));
        let run = |id: &str| format!("echo $$ > {}; sleep 60", pidfile(id).display());
        std::fs::write(
            dir.join(FILE),
            parallel_text(&[("a", &run("a")), ("b", &run("b"))]),
        )
        .unwrap();
        let mut c = bin();
        c.args(["run", "--store", "memory", "--quiet", "--jobs", "2"])
            .arg(&*dir)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let child = c.spawn().unwrap();
        let cli_pid = child.id().unwrap();
        let started = Instant::now();
        let written =
            |id: &str| std::fs::read_to_string(pidfile(id)).is_ok_and(|p| p.ends_with('\n'));
        while !(written("a") && written("b")) {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "the checks never started"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let check_pids = ["a", "b"].map(|id| {
            std::fs::read_to_string(pidfile(id))
                .unwrap()
                .trim()
                .to_owned()
        });
        std::process::Command::new("kill")
            .args([format!("-{sig}"), cli_pid.to_string()])
            .status()
            .unwrap();
        let out = tokio::time::timeout(Duration::from_secs(10), child.wait_with_output())
            .await
            .expect("the CLI did not stop")
            .unwrap();
        assert_eq!(out.status.code(), Some(3), "SIG{sig}");
        assert!(String::from_utf8_lossy(&out.stderr).contains(&format!("interrupted by SIG{sig}")));
        tokio::time::sleep(Duration::from_millis(200)).await;
        for pid in &check_pids {
            assert!(!alive(pid), "SIG{sig}: a check outlived the CLI");
        }
    }

    // Started with HUP and INT ignored (as under nohup or a script's
    // background job), the CLI still gives its checks default handling.
    let dir = project_dir(
        "ignored",
        "kill -INT $$; sleep 1; kill -HUP $$; echo survived",
    );
    let mut c = tokio::process::Command::new("sh");
    c.arg("-c")
        .arg("trap '' HUP INT; exec \"$0\" run --store memory --quiet \"$1\"")
        .arg(env!("CARGO_BIN_EXE_oss-verdict"))
        .arg(&*dir);
    let r = ran(c).await;
    assert_eq!(r.code, 3, "{}{}", r.stdout, r.stderr);
    assert!(r.stderr.contains("stopped by SIGINT"), "{}", r.stderr);
}

/// Markdown with timings blanked, since two runs never take the same time.
fn untimed(md: &str) -> String {
    let mut out = String::new();
    for word in md.split_inclusive(' ') {
        let digits = word.trim_end_matches(' ');
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) && out.ends_with(", ") {
            out.push_str("N ");
        } else {
            out.push_str(word);
        }
    }
    out
}

#[tokio::test]
async fn server_path_matches_in_process() {
    let dir = project_dir("server", "true");
    let url = serve(mem_app()).await;
    let server = ["--server", url.as_str()];
    assert_eq!(
        cli(&[&["freeze"][..], &server].concat(), Some(&dir))
            .await
            .code,
        0
    );

    let run = cli(
        &[&["run", "--quiet", "--format", "json"][..], &server].concat(),
        Some(&dir),
    )
    .await;
    assert_eq!(run.code, 0, "{}", run.stderr);
    let record: Value = serde_json::from_str(&run.stdout).unwrap();
    let digest = record["artifact_digest"].as_str().unwrap();
    let env = record["environment_id"].as_str().unwrap();
    let stored = reqwest::get(format!("{url}/v1/verdicts/local/p/t/1/{digest}/{env}"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let stored: Value = serde_json::from_str(&stored).unwrap();
    assert_eq!(record, stored, "--format json is not the stored record");

    let show = |format: &'static str| {
        let args = [&["show", "--format", format][..], &server].concat();
        let dir: &Path = &dir;
        let dir = dir.to_owned();
        async move { cli(&args, Some(&dir)).await }
    };
    let shown = show("json").await;
    assert_eq!((shown.code, &shown.stdout), (0, &run.stdout));

    // In process (a fresh in-memory store) judges the same way.
    let local = cli(&["run", "--quiet", "--store", "memory"], Some(&dir)).await;
    let remote = show("markdown").await;
    assert_eq!((local.code, remote.code), (0, 0));
    assert_eq!(untimed(&local.stdout), untimed(&remote.stdout));

    let local = cli(
        &["run", "--quiet", "--store", "memory", "--format", "in-toto"],
        Some(&dir),
    )
    .await;
    let remote = show("in-toto").await;
    let (local, remote): (Value, Value) = (
        serde_json::from_str(&local.stdout).unwrap(),
        serde_json::from_str(&remote.stdout).unwrap(),
    );
    assert_eq!(local["subject"], remote["subject"]);
    assert_eq!(
        local["predicate"]["verdict"]["obligations"],
        remote["predicate"]["verdict"]["obligations"]
    );
    assert_eq!(remote["predicate"]["verdict"], stored);
}

#[tokio::test]
async fn init_fits_the_project() {
    for (manifest, run) in [
        ("Cargo.toml", "cargo test"),
        ("go.mod", "go test ./..."),
        ("pyproject.toml", "pytest"),
        ("package.json", "npm test"),
    ] {
        let dir = empty(manifest);
        std::fs::write(dir.join(manifest), "").unwrap();
        let r = cli(&["init"], Some(&dir)).await;
        assert_eq!(r.code, 0, "{manifest}: {}", r.stderr);
        assert!(
            r.stderr.contains(&format!("`{run}`")) && r.stderr.contains("oss-verdict freeze"),
            "{manifest}: {}",
            r.stderr
        );
        let written = std::fs::read_to_string(dir.join(FILE)).unwrap();
        let contract: toml::Value = toml::from_str(&written).unwrap();
        assert_eq!(
            contract["check"][0]["run"].as_str(),
            Some(run),
            "{manifest}"
        );
        let name = dir.file_name().unwrap().to_str().unwrap();
        assert_eq!(
            contract["project"].as_str(),
            Some(name),
            "named after its folder"
        );
    }

    // An unknown project gets a check that fails until it is set, so a fresh
    // contract can never pass without testing anything.
    let dir = empty("unknown");
    let r = cli(&["init"], Some(&dir)).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stderr.contains("fails until you do") && r.stderr.contains("oss-verdict freeze"));
    let check = cli(&["validate"], Some(&dir)).await;
    assert_eq!(check.code, 0);
    assert!(check.stderr.contains("Set the test command"));
    let verdict = cli(&["run", "--quiet", "--store", "memory"], Some(&dir)).await;
    assert_eq!(verdict.code, 1, "{}{}", verdict.stdout, verdict.stderr);
    assert!(
        verdict.stdout.starts_with("## oss-verdict: REJECT"),
        "{}",
        verdict.stdout
    );

    // An existing contract is never overwritten.
    let before = std::fs::read(dir.join(FILE)).unwrap();
    let again = cli(&["init"], Some(&dir)).await;
    assert_eq!(again.code, 3, "{}", again.stderr);
    assert!(again.stderr.contains("already exists"), "{}", again.stderr);
    assert_eq!(std::fs::read(dir.join(FILE)).unwrap(), before);
}

#[tokio::test]
async fn init_detects_package_managers_and_validate_rejects_unknown_keys() {
    for (lock, manager) in [
        ("bun.lock", "bun"),
        ("bun.lockb", "bun"),
        ("pnpm-lock.yaml", "pnpm"),
        ("yarn.lock", "yarn"),
        ("package-lock.json", "npm"),
    ] {
        let dir = empty(manager);
        std::fs::write(
            dir.join("package.json"),
            r#"{"scripts":{"test":"echo test","typecheck":"echo types"}}"#,
        )
        .unwrap();
        std::fs::write(dir.join(lock), "").unwrap();
        let init = cli(&["init"], Some(&dir)).await;
        assert_eq!(init.code, 0, "{}", init.stderr);
        assert!(init.stderr.contains(manager));
        let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(text.contains(&format!("{manager} run test")));
        assert!(text.contains(&format!("{manager} run typecheck")));
        assert_eq!(cli(&["validate"], Some(&dir)).await.code, 0);
        std::fs::write(dir.join(FILE), text.replace("falsifier =", "obligation =")).unwrap();
        for command in ["validate", "run", "freeze", "show"] {
            let result = cli(&[command], Some(&dir)).await;
            assert_eq!(result.code, 3, "{command}: {}", result.stderr);
            assert!(
                result.stderr.contains("obligation") && result.stderr.contains("falsifier"),
                "{command}: {}",
                result.stderr
            );
        }
    }
}

#[tokio::test]
async fn completions_for_every_shell() {
    for (shell, marker) in [
        ("bash", "complete -F"),
        ("zsh", "#compdef oss-verdict"),
        ("fish", "complete -c oss-verdict"),
        ("powershell", "Register-ArgumentCompleter"),
        ("elvish", "edit:completion:arg-completer"),
    ] {
        let r = cli(&["completions", shell], None).await;
        assert_eq!(r.code, 0, "{shell}: {}", r.stderr);
        assert!(r.stdout.contains(marker), "{shell}: no {marker:?}");
        for command in ["freeze", "run", "show"] {
            assert!(r.stdout.contains(command), "{shell}: no {command}");
        }
    }
    let r = cli(&["completions", "tcsh"], None).await;
    assert_eq!(r.code, 3, "{}", r.stderr);
    for shell in ["bash", "zsh", "fish", "powershell", "elvish"] {
        assert!(r.stderr.contains(shell), "{}", r.stderr);
    }
}

/// The fenced block between `<!-- quickstart -->` and `<!-- /quickstart -->`
/// in the README.
#[cfg(unix)]
fn readme_quickstart() -> String {
    let readme =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../README.md")).unwrap();
    let start = readme
        .find("<!-- quickstart -->")
        .expect("a quickstart marker");
    let end = readme
        .find("<!-- /quickstart -->")
        .expect("a quickstart end marker");
    let block = &readme[start..end];
    let body = block.split_once("```sh\n").expect("a sh block").1;
    body.split_once("```").expect("a closed block").0.to_owned()
}

/// Unix only: it builds its PATH from symlinks to the tools.
#[cfg(unix)]
#[tokio::test]
async fn readme_quickstart_runs_verbatim() {
    let script = readme_quickstart();
    // A fresh Rust project under git, with its lock file, as most are.
    let (home, root) = (empty("rq-home"), empty("rq"));
    let project = root.join("project");
    let cargo = std::process::Command::new("cargo")
        .args(["new", "--lib", "--vcs", "none", "--name", "project"])
        .arg(&project)
        .output()
        .unwrap();
    assert!(
        cargo.status.success(),
        "{}",
        String::from_utf8_lossy(&cargo.stderr)
    );
    let lock = std::process::Command::new("cargo")
        .arg("generate-lockfile")
        .current_dir(&project)
        .output()
        .unwrap();
    assert!(
        lock.status.success(),
        "{}",
        String::from_utf8_lossy(&lock.stderr)
    );
    std::fs::write(project.join(".gitignore"), "/target\n").unwrap();
    git_repo(&project);

    // PATH: the binary, git, a POSIX shell and the Rust toolchain; no service.
    let bin_dir = empty("rq-path");
    let which = |tool: &str| {
        let out = std::process::Command::new("sh")
            .args(["-c", &format!("command -v {tool}")])
            .output()
            .unwrap();
        std::path::PathBuf::from(String::from_utf8(out.stdout).unwrap().trim())
    };
    std::os::unix::fs::symlink(
        env!("CARGO_BIN_EXE_oss-verdict"),
        bin_dir.join("oss-verdict"),
    )
    .unwrap();
    for tool in ["git", "sh"] {
        std::os::unix::fs::symlink(which(tool), bin_dir.join(tool)).unwrap();
    }
    // The Rust toolchain: cargo's own folder, and the C linker it calls
    // (plus xcrun, which finds the SDK on macOS).
    let mut dirs = vec![
        bin_dir.to_path_buf(),
        which("cargo").parent().unwrap().to_owned(),
    ];
    for tool in ["cc", "xcrun"] {
        let p = which(tool);
        if let Some(d) = p.parent().filter(|_| p.is_file()) {
            dirs.push(d.to_owned());
        }
    }
    let path = std::env::join_paths(dirs).unwrap();

    let real_home = std::env::var("HOME").unwrap();
    let toolchain =
        |var: &str, dir: &str| std::env::var(var).unwrap_or_else(|_| format!("{real_home}/{dir}"));
    let mut sh = tokio::process::Command::new(which("sh"));
    sh.args(["-e", "-c", &script])
        .current_dir(&project)
        .env_clear()
        .env("PATH", path)
        .env("HOME", &*home)
        .env("CARGO_HOME", toolchain("CARGO_HOME", ".cargo"))
        .env("RUSTUP_HOME", toolchain("RUSTUP_HOME", ".rustup"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null");
    let r = ran(sh).await;
    assert_eq!(
        r.code, 0,
        "the quickstart failed:\n{}\n{}",
        r.stdout, r.stderr
    );
    let last = r.stdout.rfind("## oss-verdict: ").expect("a verdict");
    assert!(
        r.stdout[last..].starts_with("## oss-verdict: ACCEPT"),
        "the quickstart did not end with ACCEPT:\n{}",
        r.stdout
    );
}

#[tokio::test]
async fn freeze_waits_for_an_identical_request_in_flight() {
    // The first three tries find the same request still in flight elsewhere
    // (another process freezing the same contract); then it lands.
    use std::sync::atomic::{AtomicUsize, Ordering};
    static TRIES: AtomicUsize = AtomicUsize::new(0);
    let app = mem_app().layer(from_fn(|req: Request, next: Next| async move {
        if req.method() == Method::POST
            && req.uri().path() == "/v1/contracts"
            && TRIES.fetch_add(1, Ordering::SeqCst) < 3
        {
            return conflict("idempotency_in_progress");
        }
        next.run(req).await
    }));
    let url = serve(app).await;
    let dir = project_dir("in-flight", "true");
    let r = cli(&["freeze", "--server", &url], Some(&dir)).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(TRIES.load(Ordering::SeqCst) >= 4, "it never waited");
}

#[cfg(unix)]
#[tokio::test]
async fn a_git_folder_git_does_not_take_does_not_move_the_root() {
    // A `.git` git rejects is not a repository: the judged files stay the
    // whole work tree, so an sh in its bin/ is among them, not the one that
    // runs the check. Git wants a HEAD that is a ref or an object id, and
    // objects/ and refs/ where `commondir` points.
    for (tag, head, commondir) in [
        ("fake-head", "junk\n", None),
        (
            "fake-commondir",
            "ref: refs/heads/main\n",
            Some("nowhere\n"),
        ),
    ] {
        let repo = temp(tag);
        std::fs::write(repo.join("top.txt"), "r\n").unwrap();
        let dir = repo.join("proj");
        std::fs::create_dir_all(dir.join(FILE).parent().unwrap()).unwrap();
        std::fs::write(dir.join(FILE), contract_text(1, "It works.", "false")).unwrap();
        script(&repo.join("bin/sh"), "#!/bin/sh\nexit 0\n");
        git_repo(&repo);
        let dotgit = dir.join(".git");
        std::fs::create_dir_all(&dotgit).unwrap();
        std::fs::write(dotgit.join("HEAD"), head).unwrap();
        match commondir {
            Some(c) => std::fs::write(dotgit.join("commondir"), c).unwrap(),
            None => {
                std::fs::create_dir(dotgit.join("objects")).unwrap();
                std::fs::create_dir(dotgit.join("refs")).unwrap();
            }
        }
        let mut c = bin();
        c.args(["run", "--quiet", "--store", "memory"])
            .arg(&dir)
            .env("PATH", path_first(&[repo.join("bin")]));
        let r = ran(c).await;
        assert_eq!(r.code, 1, "{tag}: {}{}", r.stdout, r.stderr);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_root_git_does_not_work_in_is_refused() {
    // git takes a `.git` whose refs is an executable file (it asks only that
    // refs be searchable); the programs were told apart by another root, so
    // the run is refused rather than trusting either.
    let repo = temp("split-root");
    std::fs::write(repo.join("top.txt"), "r\n").unwrap();
    let dir = repo.join("proj");
    std::fs::create_dir_all(dir.join(FILE).parent().unwrap()).unwrap();
    std::fs::write(dir.join(FILE), contract_text(1, "It works.", "true")).unwrap();
    git_repo(&repo);
    std::fs::create_dir_all(dir.join(".git/objects")).unwrap();
    std::fs::write(dir.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    script(&dir.join(".git/refs"), "");
    let r = cli(&["run", "--quiet", "--store", "memory"], Some(&dir)).await;
    one_line_fix(&r, 3, &["could not be told apart"], "split root");
}

#[tokio::test]
async fn files_the_checks_change_are_named_with_the_fix() {
    for (tag, run, says) in [
        (
            "creates",
            "touch made.txt",
            &["made.txt (created)", "Commit the new files"][..],
        ),
        (
            "deletes",
            "rm kept.txt",
            &["kept.txt (deleted)", "Keep check output out"][..],
        ),
        (
            "file-to-folder",
            "rm kept.txt && mkdir kept.txt",
            &["kept.txt (changed)", "Keep check output out"][..],
        ),
        (
            // Even an ignored name, as in the digest.
            "fills-empty-folder",
            "touch empty/x.log",
            &["empty (changed)", "Keep check output out"][..],
        ),
    ] {
        let dir = project_dir(tag, run);
        std::fs::write(dir.join("kept.txt"), "x").unwrap();
        std::fs::write(dir.join(".gitignore"), "*.log\n").unwrap();
        git_repo(&dir);
        std::fs::create_dir(dir.join("empty")).unwrap();
        let r = cli(&["run", "--quiet", "--store", "memory"], Some(&dir)).await;
        one_line_fix(&r, 3, says, tag);
        assert!(r.stderr.contains("Nothing was recorded"), "{}", r.stderr);
    }
}

#[tokio::test]
async fn an_empty_folder_a_check_makes_is_its_output() {
    // Like an ignored file: allowed, and named on the verdict.
    let dir = project_dir("makes-folder", "mkdir made");
    git_repo(&dir);
    let r = cli(
        &["run", "--quiet", "--store", "memory", "--format", "json"],
        Some(&dir),
    )
    .await;
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("created empty folders") && r.stdout.contains("made/"),
        "{}",
        r.stdout
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_a_check_makes_a_folder_is_a_change() {
    // A tracked link to shared/, with dist/ ignored: replacing it with a
    // folder of build output changes the files.
    let dir = project_dir("dist-link", "rm dist; mkdir dist; echo x > dist/bundle.js");
    std::fs::create_dir_all(dir.join("shared")).unwrap();
    std::fs::write(dir.join("shared/s.js"), "s").unwrap();
    std::os::unix::fs::symlink("shared", dir.join("dist")).unwrap();
    std::fs::write(dir.join(".gitignore"), "dist/\n").unwrap();
    git_repo(&dir);
    let r = cli(&["run", "--quiet", "--store", "memory"], Some(&dir)).await;
    one_line_fix(&r, 3, &["dist (changed)"], "dist");
}

#[cfg(unix)]
#[tokio::test]
async fn a_new_path_is_taken_as_written() {
    // Not a pathspec git would read as magic.
    let dir = project_dir("literal", "touch ':(glob)b.txt'");
    git_repo(&dir);
    let r = cli(&["run", "--quiet", "--store", "memory"], Some(&dir)).await;
    one_line_fix(&r, 3, &[":(glob)b.txt (created)"], "literal");
}

#[tokio::test]
async fn show_commit_in_a_partial_clone_says_so() {
    let dir = project_dir("partial-src", "true");
    git_repo(&dir);
    git(&dir, &["config", "uploadpack.allowFilter", "true"]);
    let parent = temp("partial-gate");
    let url = format!("file:///{}", sh_path(&dir).trim_start_matches('/'));
    git(
        &parent,
        &[
            "clone",
            "-q",
            "--bare",
            "--filter=blob:none",
            &url,
            "partial.git",
        ],
    );
    let r = cli(
        &["show", "--store", "memory", "--commit", "HEAD"],
        Some(&parent.join("partial.git")),
    )
    .await;
    one_line_fix(&r, 3, &["is a partial clone", "fetch"], "partial");

    // A checkout has the contract of an older commit, but not all its files.
    std::fs::write(dir.join("a.txt"), "1\n").unwrap();
    git(&dir, &["add", "a.txt"]);
    git(&dir, &["commit", "-q", "-m", "one"]);
    std::fs::write(dir.join("a.txt"), "2\n").unwrap();
    git(&dir, &["commit", "-q", "-am", "two"]);
    git(
        &parent,
        &["clone", "-q", "--filter=blob:none", &url, "partial-co"],
    );
    let r = cli(
        &["show", "--store", "memory", "--commit", "HEAD~1"],
        Some(&parent.join("partial-co")),
    )
    .await;
    one_line_fix(&r, 3, &["is a partial clone", "HEAD~1"], "partial checkout");
}

#[cfg(unix)]
#[tokio::test]
async fn show_commit_runs_no_filter_from_the_repository() {
    // The machine's own filter, named by its global config: a program of
    // that name in the work tree, even on PATH, is not the one that runs.
    let dir = project_dir("export-filter-path", "true");
    std::fs::write(dir.join(".gitattributes"), "*.toml filter=own\n").unwrap();
    let marks = temp("export-filter-marks");
    let mark = sh_path(&marks.join("ran"));
    script(
        &dir.join("bin/own-smudge"),
        &format!("#!/bin/sh\necho ran > '{mark}'\ncat\n"),
    );
    git_repo(&dir);
    let global = marks.join("gitconfig");
    std::fs::write(&global, "[filter \"own\"]\n\tsmudge = own-smudge\n").unwrap();
    let mut c = bin();
    c.args(["show", "--store", "memory", "--commit", "HEAD"])
        .arg(&*dir)
        .env("GIT_CONFIG_GLOBAL", &global)
        .env("PATH", path_first(&[dir.join("bin")]));
    let r = ran(c).await;
    assert_eq!(r.code, 2, "{}{}", r.stdout, r.stderr);
    assert!(!marks.join("ran").exists(), "the work tree's filter ran");
}

#[cfg(unix)]
#[tokio::test]
async fn show_commit_exports_beside_the_repository() {
    // On REPO's own volume (in its git folder), so not in TMPDIR.
    let dir = project_dir("beside", "true");
    git_repo(&dir);
    let mut c = bin();
    c.args(["show", "--store", "memory", "--commit", "HEAD"])
        .arg(&*dir)
        .env("TMPDIR", dir.join("no-such-folder"));
    let r = ran(c).await;
    assert_eq!(r.code, 2, "{}{}", r.stdout, r.stderr);
}

#[tokio::test]
async fn a_store_among_the_judged_files_is_refused() {
    // In the project itself, and at the top of the git work tree when the
    // project is a folder inside it.
    let top = temp("inside");
    let sub = top.join("sub");
    std::fs::create_dir_all(sub.join(".oss-verdict")).unwrap();
    std::fs::write(sub.join(FILE), contract_text(1, "It works.", "true")).unwrap();
    git_repo(&top);
    for store in [
        format!("sqlite://{}", sub.join("verdicts.db").display()),
        format!("sqlite://{}", top.join("v/verdicts.db").display()),
    ] {
        let r = cli(&["freeze", "--store", &store], Some(&sub)).await;
        one_line_fix(&r, 3, &["inside the files being judged", "--store"], &store);
        assert_eq!(
            git(&top, &["status", "--porcelain", "--ignored"]),
            "",
            "{store}"
        );
    }
}

/// Run the binary with stdout going to a reader that has already gone away,
/// and return its exit code and stderr.
async fn with_closed_stdout(args: &[&str]) -> (i32, String) {
    // `true` exits at once; the sleep makes sure it has before we write.
    let mut c = tokio::process::Command::new(common::sh());
    c.arg("-c")
        .arg(r#"{ sleep 0.3; "$@"; echo "exit=$?" >&2; } | true"#)
        .arg("sh")
        .arg(env!("CARGO_BIN_EXE_oss-verdict"))
        .args(args);
    for var in [
        "OSS_VERDICT_STORE",
        "OSS_VERDICT_SERVER",
        "OSS_VERDICT_ENV",
        "DATABASE_URL",
    ] {
        c.env_remove(var);
    }
    c.env("HOME", NO_HOME).env("LOCALAPPDATA", NO_HOME);
    let out = ran(c).await;
    let code = out
        .stderr
        .lines()
        .find_map(|l| l.strip_prefix("exit="))
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("no exit code: {}", out.stderr));
    (code, out.stderr)
}

#[tokio::test]
async fn closed_stdout_is_not_an_error() {
    let store_dir = empty("pipe-store");
    // One store per project: both sample contracts are named `p`/`t`.
    let store = format!("sqlite://{}", store_dir.join("pass.db").display());
    let store2 = format!("sqlite://{}", store_dir.join("fail.db").display());
    let pass = temp("pipe-pass");
    std::fs::write(pass.join(FILE), contract_text(1, "It works.", "true")).unwrap();
    let fail = temp("pipe-fail");
    std::fs::write(fail.join(FILE), contract_text(1, "It works.", "false")).unwrap();
    let (pass, fail) = (pass.to_str().unwrap(), fail.to_str().unwrap());

    for (args, want) in [
        (vec!["skill"], 0),
        (vec!["completions", "zsh"], 0),
        (vec!["freeze", pass, "--store", &store], 0),
        (vec!["run", pass, "--store", &store, "--env", "e"], 0),
        (vec!["show", pass, "--store", &store, "--env", "e"], 0),
        (vec!["freeze", fail, "--store", &store2], 0),
        (vec!["run", fail, "--store", &store2, "--env", "e"], 1),
        (vec!["show", fail, "--store", &store2, "--env", "e"], 1),
    ] {
        let (code, stderr) = with_closed_stdout(&args).await;
        assert_eq!(code, want, "{args:?}: {stderr}");
        assert!(!stderr.contains("Broken pipe"), "{args:?}: {stderr}");
    }
}

/// `oss-verdict run` in `dir` with a throwaway store, and the toolchains a
/// project's own test command needs (build output kept outside the project).
async fn judge_with_toolchains(dir: &Path, scratch: &Path) -> Ran {
    let real_home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap();
    let toolchain =
        |var: &str, d: &str| std::env::var(var).unwrap_or_else(|_| format!("{real_home}/{d}"));
    let mut c = bin();
    c.args(["run", "--quiet", "--store", "memory", "--env", "e"])
        .current_dir(dir)
        .env("HOME", scratch)
        .env("CARGO_HOME", toolchain("CARGO_HOME", ".cargo"))
        .env("RUSTUP_HOME", toolchain("RUSTUP_HOME", ".rustup"))
        .env("CARGO_TARGET_DIR", scratch.join("target"))
        .env("GOCACHE", scratch.join("gocache"))
        .env("GOPATH", scratch.join("gopath"))
        .env("GOTOOLCHAIN", "local");
    ran(c).await
}

fn has_a_test_row(state: &str) -> String {
    format!("`has-a-test`: The project has at least one test. | yes | {state}")
}

#[tokio::test]
async fn starter_contract_needs_a_test() {
    let scratch = empty("st-scratch");

    // The temporary directories live until the end of the test.
    let (rust_root, go) = (empty("st-rust"), empty("st-go"));

    // Rust: a library with no tests, its lock file already written.
    let rust = rust_root.join("lib");
    let cargo = std::process::Command::new("cargo")
        .args(["new", "--lib", "--vcs", "none", "--name", "lib"])
        .arg(&rust)
        .output()
        .unwrap();
    assert!(
        cargo.status.success(),
        "{}",
        String::from_utf8_lossy(&cargo.stderr)
    );
    std::fs::write(
        rust.join("src/lib.rs"),
        "pub fn add(a: u64, b: u64) -> u64 {\n    a + b\n}\n",
    )
    .unwrap();
    let lock = std::process::Command::new("cargo")
        .arg("generate-lockfile")
        .current_dir(&rust)
        .output()
        .unwrap();
    assert!(
        lock.status.success(),
        "{}",
        String::from_utf8_lossy(&lock.stderr)
    );
    let test = "\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn adds() {\n        assert_eq!(super::add(1, 2), 3);\n    }\n}\n";
    let mut projects = vec![(rust.clone(), rust.join("src/lib.rs"), test.to_owned())];

    // Go: a package with no test files. Skipped where Go is not installed.
    if std::process::Command::new("go")
        .arg("version")
        .output()
        .is_ok()
    {
        std::fs::write(go.join("go.mod"), "module example.com/st\n\ngo 1.21\n").unwrap();
        std::fs::write(
            go.join("st.go"),
            "package st\n\nfunc Add(a, b int) int { return a + b }\n",
        )
        .unwrap();
        let test = "package st\n\nimport \"testing\"\n\nfunc TestAdd(t *testing.T) {\n\tif Add(1, 2) != 3 {\n\t\tt.Fatal(\"bad sum\")\n\t}\n}\n";
        projects.push((go.to_path_buf(), go.join("st_test.go"), test.to_owned()));
    } else {
        eprintln!("go is not installed; the Go starter contract was not exercised");
    }

    for (dir, test_file, test) in projects {
        let init = cli(&["init"], Some(&dir)).await;
        assert_eq!(init.code, 0, "{}", init.stderr);
        assert!(
            init.stderr.contains("requires at least one test"),
            "{}",
            init.stderr
        );

        // No tests: the suite "passes", and the contract still rejects.
        let none = judge_with_toolchains(&dir, &scratch).await;
        assert_eq!(none.code, 1, "{:?}: {}{}", dir, none.stdout, none.stderr);
        assert!(
            none.stdout.contains(&has_a_test_row("contradicted")),
            "{}",
            none.stdout
        );
        assert!(
            none.stdout
                .contains("`tests-pass`: The test suite passes. | yes | supported"),
            "{}",
            none.stdout
        );

        // One passing test: accepted.
        let mut text = std::fs::read_to_string(&test_file).unwrap_or_default();
        text.push_str(&test);
        std::fs::write(&test_file, text).unwrap();
        let one = judge_with_toolchains(&dir, &scratch).await;
        assert_eq!(one.code, 0, "{:?}: {}{}", dir, one.stdout, one.stderr);
        assert!(
            one.stdout.contains(&has_a_test_row("supported")),
            "{}",
            one.stdout
        );
    }
}

#[tokio::test]
async fn show_commit_reads_a_commits_verdict_without_a_checkout() {
    let dir = project_dir("commit", "grep -qx yes answer.txt");
    std::fs::write(dir.join("answer.txt"), "yes\n").unwrap();
    git_repo(&dir);
    let records = tempfile::tempdir().unwrap();
    let store = format!("sqlite://{}/v.db", records.path().display());
    let at = |more: &[&str]| {
        let mut a = vec!["--store", store.as_str(), "--env", "ci", "--format", "json"];
        a.extend_from_slice(more);
        a.into_iter().map(str::to_owned).collect::<Vec<_>>()
    };
    let call = |args: Vec<String>, d: &Path| {
        let d = d.to_owned();
        async move {
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            cli(&refs, Some(&d)).await
        }
    };
    let id = |r: &Ran| serde_json::from_str::<Value>(&r.stdout).unwrap()["id"].clone();

    assert_eq!(
        cli(&["freeze", "--store", &store], Some(&dir)).await.code,
        0
    );
    let mut run = vec!["run".to_owned(), "--quiet".to_owned()];
    run.extend(at(&[]));
    let judged = call(run, &dir).await;
    assert_eq!(judged.code, 0, "{}", judged.stderr);

    // Uncommitted files do not matter: the commit's files are judged.
    std::fs::write(dir.join("stray.txt"), "x").unwrap();
    let mut show = vec!["show".to_owned()];
    show.extend(at(&["--commit", "HEAD"]));
    let r = call(show.clone(), &dir).await;
    assert_eq!((r.code, id(&r)), (0, id(&judged)), "{}", r.stderr);

    // A bare repository, with nothing checked out.
    let bare = tempfile::tempdir().unwrap();
    let bare_repo = bare.path().join("p.git");
    git(
        bare.path(),
        &["clone", "-q", "--bare", dir.to_str().unwrap(), "p.git"],
    );
    let r = call(show.clone(), &bare_repo).await;
    assert_eq!((r.code, id(&r)), (0, id(&judged)), "{}", r.stderr);

    // A commit nobody ran has no verdict; a name that is not a commit is an error.
    std::fs::remove_file(dir.join("stray.txt")).unwrap();
    std::fs::write(dir.join("answer.txt"), "no\n").unwrap();
    git(&dir, &["commit", "-q", "-am", "two"]);
    let r = call(show, &dir).await;
    assert_eq!(r.code, 2, "{}", r.stderr);
    let mut bad = vec!["show".to_owned()];
    bad.extend(at(&["--commit", "no-such-rev"]));
    let r = call(bad, &dir).await;
    one_line_fix(&r, 3, &["no-such-rev is not a commit"], "bad rev");
}

#[tokio::test]
async fn outcomes_feed_the_boomerang_rate() {
    let dir = project_dir("outcome", "true");
    git_repo(&dir);
    let records = tempfile::tempdir().unwrap();
    let store = format!("sqlite://{}/v.db", records.path().display());
    fn at<'a>(cmd: &[&'a str], store: &'a str) -> Vec<&'a str> {
        let mut v = cmd.to_vec();
        v.extend(["--store", store]);
        v
    }
    assert_eq!(cli(&at(&["freeze"], &store), Some(&dir)).await.code, 0);
    assert_eq!(
        cli(
            &at(&["run", "--quiet", "--trace-thread", "conv-cli"], &store),
            Some(&dir)
        )
        .await
        .code,
        0
    );
    // The run's attempt names the agent's trace thread, so a correction in
    // that thread finds this verdict.
    let kept = oss_verdict_store::StoreUrl::parse(&store)
        .unwrap()
        .open(false)
        .await
        .unwrap();
    let soon = || serde_json::from_value(Value::from("2999-01-01T00:00:00Z")).unwrap();
    let found = kept
        .accepts_from_trace_thread("conv-cli", soon(), 10)
        .await
        .unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    kept.close().await.expect("close the store");

    let r = cli(
        &at(&["outcome", "1", "boomerang", "--cites", "D-7"], &store),
        None,
    )
    .await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    let rate = |extra: &'static [&'static str]| {
        let mut args = vec!["rate", "--json"];
        args.extend_from_slice(extra);
        let args = at(&args, &store);
        async move {
            let r = cli(&args, None).await;
            assert_eq!(r.code, 0, "{}", r.stderr);
            serde_json::from_str::<Value>(&r.stdout).unwrap()
        }
    };
    // Still inside its window: not counted yet, but it already came back.
    let r = rate(&[]).await;
    assert_eq!(
        (
            r["observed"].as_i64(),
            r["pending"].as_i64(),
            r["came_back"].as_i64()
        ),
        (Some(0), Some(1), Some(1))
    );
    let r = rate(&["--window-days", "0"]).await;
    assert_eq!(
        (r["observed"].as_i64(), r["boomerangs"].as_i64()),
        (Some(1), Some(1))
    );

    let r = cli(&at(&["outcome", "99", "clean"], &store), None).await;
    one_line_fix(&r, 3, &["no verdict 99"], "unknown verdict");
}

/// `run --kind --cost-usd --duration-secs` records the work on the attempt,
/// a reject included, `show` prints it, and `rate --by` counts attempts by
/// label.
#[tokio::test]
async fn attempts_are_counted_by_label() {
    let dir = project_dir("by-label", "test -f ok");
    git_repo(&dir);
    let records = tempfile::tempdir().unwrap();
    let store = format!("sqlite://{}/v.db", records.path().display());
    fn at<'a>(cmd: &[&'a str], store: &'a str) -> Vec<&'a str> {
        let mut v = cmd.to_vec();
        v.extend(["--store", store]);
        v
    }
    assert_eq!(cli(&at(&["freeze"], &store), Some(&dir)).await.code, 0);

    // Bad amounts stop the run before any check, from a flag or a variable.
    for (args, says) in [
        (vec!["--cost-usd", "-1"], "--cost-usd"),
        (vec!["--cost-usd", "NaN"], "--cost-usd"),
        (vec!["--duration-secs", "inf"], "--duration-secs"),
        (vec!["--duration-secs", "12s"], "--duration-secs"),
        (vec!["--kind", " "], "--kind"),
    ] {
        let mut cmd = vec!["run", "--quiet"];
        cmd.extend(args);
        let r = cli(&at(&cmd, &store), Some(&dir)).await;
        one_line_fix(&r, 3, &[says, "nothing was recorded"], says);
    }
    let out = bin()
        .args(["run", "--quiet", "--store", &store])
        .arg(&*dir)
        .env("OSS_VERDICT_COST_USD", "lots")
        .output()
        .await
        .unwrap();
    assert_eq!(out.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&out.stderr).contains("$OSS_VERDICT_COST_USD"));

    let r = cli(
        &at(
            &[
                "run",
                "--quiet",
                "--model",
                "a",
                "--kind",
                "fix",
                "--cost-usd",
                "0.01",
            ],
            &store,
        ),
        Some(&dir),
    )
    .await;
    assert_eq!(r.code, 1, "the first run rejects: {}", r.stderr);
    std::fs::write(dir.join("ok"), "").unwrap();
    git(&dir, &["add", "ok"]);
    git(&dir, &["commit", "-q", "-m", "ok"]);
    let out = bin()
        .args(["run", "--quiet", "--store", &store, "--model", "b"])
        .arg(&*dir)
        .env("OSS_VERDICT_KIND", "fix")
        .env("OSS_VERDICT_COST_USD", "0.2")
        .env("OSS_VERDICT_DURATION_SECS", "12")
        .output()
        .await
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "the second run accepts");
    let r = cli(&at(&["show"], &store), Some(&dir)).await;
    assert!(
        r.stdout
            .contains("| Attempt | model `b`, kind `fix`, cost_usd `0.2`, duration_secs `12` |"),
        "{}",
        r.stdout
    );
    let r = cli(&at(&["outcome", "2", "boomerang"], &store), None).await;
    assert_eq!(r.code, 0, "{}", r.stderr);

    let r = cli(&at(&["rate", "--by", "model", "--json"], &store), None).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    let got: Value = serde_json::from_str(&r.stdout).unwrap();
    assert_eq!(
        got,
        serde_json::json!({"by": "model", "since_days": 30, "groups": [
            {"key": "a", "attempts": 1, "accepted": 0, "rejected": 1, "boomerangs": 0,
             "cost_usd": 0.01, "duration_secs": 0.0},
            {"key": "b", "attempts": 1, "accepted": 1, "rejected": 0, "boomerangs": 1,
             "cost_usd": 0.2, "duration_secs": 12.0},
        ]})
    );
    let r = cli(
        &at(
            &["rate", "--by", "harness", "--since-days", "7", "--json"],
            &store,
        ),
        None,
    )
    .await;
    let got: Value = serde_json::from_str(&r.stdout).unwrap();
    assert_eq!(got["since_days"], 7);
    assert_eq!(got["groups"][0]["key"], "(none)");
    assert_eq!(got["groups"][0]["attempts"], 2);
    assert_eq!(got["groups"][0]["cost_usd"], 0.21);
    let r = cli(&at(&["rate", "--by", "kind"], &store), None).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stdout.contains("| `fix` | 2 | 1 | 1 | 1 | 0.21 | 12 |"),
        "{}",
        r.stdout
    );

    // Without --by, rate is the Boomerang Rate as before; --since-days needs
    // --by, and --last does not go with it.
    let r = cli(&at(&["rate", "--json"], &store), None).await;
    let got: Value = serde_json::from_str(&r.stdout).unwrap();
    assert_eq!(got["pending"], 1);
    for bad in [
        vec!["rate", "--since-days", "7"],
        vec!["rate", "--by", "model", "--last", "5"],
        vec!["rate", "--by", "colour"],
    ] {
        let r = cli(&at(&bad, &store), None).await;
        assert_eq!(r.code, 3, "{bad:?}: {}", r.stderr);
    }
}

#[tokio::test]
async fn the_trace_thread_can_come_from_the_environment() {
    let dir = project_dir("trace-env", "true");
    git_repo(&dir);
    let records = tempfile::tempdir().unwrap();
    let store = format!("sqlite://{}/v.db", records.path().display());
    assert_eq!(
        cli(&["freeze", "--store", &store], Some(&dir)).await.code,
        0
    );
    let out = bin()
        .args(["run", "--quiet", "--store", &store])
        .arg(&*dir)
        .env("OSS_VERDICT_TRACE_THREAD", "conv-env")
        .output()
        .await
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let kept = oss_verdict_store::StoreUrl::parse(&store)
        .unwrap()
        .open(false)
        .await
        .unwrap();
    let soon = serde_json::from_value(Value::from("2999-01-01T00:00:00Z")).unwrap();
    let found = kept
        .accepts_from_trace_thread("conv-env", soon, 2)
        .await
        .unwrap();
    kept.close().await.expect("close the store");
    assert_eq!(found.len(), 1, "{found:?}");
}

#[tokio::test]
async fn show_commit_finds_a_projects_contract_in_a_subdirectory() {
    let repo = temp("subdir");
    std::fs::remove_dir(repo.join(".oss-verdict")).unwrap();
    let sub = repo.join("sub");
    std::fs::create_dir_all(sub.join(".oss-verdict")).unwrap();
    std::fs::write(sub.join(FILE), contract_text(1, "It works.", "true")).unwrap();
    git_repo(&repo);
    let records = tempfile::tempdir().unwrap();
    let store = format!("sqlite://{}/v.db", records.path().display());
    let s = store.as_str();
    assert_eq!(cli(&["freeze", "--store", s], Some(&sub)).await.code, 0);
    let ran = cli(
        &[
            "run", "--quiet", "--store", s, "--env", "ci", "--format", "json",
        ],
        Some(&sub),
    )
    .await;
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    let id = |r: &Ran| serde_json::from_str::<Value>(&r.stdout).unwrap_or_default()["id"].clone();
    let show = [
        "show", "--store", s, "--env", "ci", "--format", "json", "--commit", "HEAD",
    ];

    // From the project's directory in a work tree.
    let r = cli(&show, Some(&sub)).await;
    assert_eq!((r.code, id(&r)), (0, id(&ran)), "{}", r.stderr);

    // From a bare repository, naming the contract's path in the commit.
    let bare = tempfile::tempdir().unwrap();
    git(
        bare.path(),
        &["clone", "-q", "--bare", repo.to_str().unwrap(), "p.git"],
    );
    let mut args = show.to_vec();
    args.extend(["--contract", "sub/.oss-verdict/contract.toml"]);
    let r = cli(&args, Some(&bare.path().join("p.git"))).await;
    assert_eq!((r.code, id(&r)), (0, id(&ran)), "{}", r.stderr);

    // A commit without the contract, a path outside the commit, and a
    // directory that is not a repository are errors that say so.
    let r = cli(&show, Some(&bare.path().join("p.git"))).await;
    one_line_fix(&r, 3, &["has no .oss-verdict/contract.toml"], "no contract");
    let mut args = show.to_vec();
    args.extend(["--contract", "/etc/passwd"]);
    one_line_fix(
        &cli(&args, Some(&sub)).await,
        3,
        &["inside the commit"],
        "absolute",
    );
    let plain = tempfile::tempdir().unwrap();
    let r = cli(&show, Some(plain.path())).await;
    assert_eq!(r.code, 3, "{}", r.stderr);
    assert!(
        r.stderr.contains("not a git repository"),
        "git's own reason: {}",
        r.stderr
    );
}

#[tokio::test]
async fn traces_from_a_store_that_keeps_none_is_an_error() {
    let r = cli(&["traces", "some-thread", "--store", "memory"], None).await;
    one_line_fix(&r, 3, &["traces_not_kept"], "memory store");
    assert!(r.stdout.is_empty());
}

#[tokio::test]
async fn show_checks_lists_what_a_run_would_do_and_show_quiet_prints_nothing() {
    let (dir, records) = (temp("checks"), temp("checks-records"));
    let log = sh_path(&records.join("log"));
    std::fs::create_dir(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/lib"), "0").unwrap();
    std::fs::write(dir.join("notes"), "0").unwrap();
    let text = checks_text(&[
        ("built", &format!("echo built >> {log}")),
        ("rest", &format!("echo rest >> {log}")),
    ])
    .replace(
        "id = \"built\"\nrun",
        "id = \"built\"\ninputs = [\"src\"]\nrun",
    );
    std::fs::write(dir.join(FILE), text).unwrap();
    let store = format!("sqlite://{}", sh_path(&records.join("s.db")));
    let with = |command: &'static str, more: &[&'static str]| {
        let mut args = vec![command, "--store", &store];
        args.extend(more);
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        let dir = dir.to_path_buf();
        async move {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            cli(&args, Some(&dir)).await
        }
    };
    let ran = || std::fs::read_to_string(records.join("log")).unwrap_or_default();

    // Not frozen: a run would refuse, so no check is listed.
    let r = with("show", &["--checks"]).await;
    assert_eq!((r.code, r.stdout.as_str()), (2, ""), "{}", r.stderr);
    assert!(r.stderr.contains("a run would refuse"), "{}", r.stderr);
    assert_eq!(with("freeze", &[]).await.code, 0);
    let r = with("show", &["--checks"]).await;
    assert_eq!((r.code, r.stdout.as_str()), (2, "built run\nrest run\n"));
    assert_eq!(ran(), "", "show ran a check");

    // With a verdict, it goes to stderr and the lines stay all of stdout.
    assert_eq!(with("run", &["-q"]).await.code, 0);
    let r = with("show", &["--checks"]).await;
    assert_eq!(
        (r.code, r.stdout.as_str()),
        (0, "built judged\nrest judged\n")
    );
    assert!(r.stderr.contains("## oss-verdict: ACCEPT"), "{}", r.stderr);
    let r = with("show", &["-q"]).await;
    assert_eq!((r.code, r.stdout.as_str(), r.stderr.as_str()), (0, "", ""));

    // A change outside the inputs: the run says what it reuses, and runs
    // the rest.
    std::fs::write(dir.join("notes"), "1").unwrap();
    let r = with("show", &["--checks"]).await;
    assert_eq!((r.code, r.stdout.as_str()), (2, "built reuse\nrest run\n"));
    let r = with("show", &["--quiet"]).await;
    assert_eq!((r.code, r.stdout.as_str(), r.stderr.as_str()), (2, "", ""));
    let r = with("run", &[]).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stderr
            .contains("1 of 2 checks is not run: its declared inputs are unchanged"),
        "{}",
        r.stderr
    );
    assert!(r.stdout.contains("not run: reuses #1"), "{}", r.stdout);
    assert!(
        r.stdout
            .contains("Limitation: these checks were not run, because"),
        "{}",
        r.stdout
    );
    assert_eq!(ran(), "built\nrest\nrest\n");

    // --no-reuse runs every check.
    std::fs::write(dir.join("notes"), "2").unwrap();
    let r = with("run", &["-q", "--no-reuse"]).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(!r.stdout.contains("were not run"), "{}", r.stdout);
    assert_eq!(ran(), "built\nrest\nrest\nbuilt\nrest\n");

    // --checks is about one contract and the files in DIR, and has its own
    // output.
    for other in ["--all", "--commit=HEAD", "--quiet"] {
        let r = with("show", &["--checks", other]).await;
        assert_eq!((r.code, r.stdout.as_str()), (3, ""), "{other}");
        assert!(
            r.stderr.contains("cannot be used with"),
            "{other}: {}",
            r.stderr
        );
    }
}

#[tokio::test]
async fn a_store_that_keeps_nothing_reuses_nothing() {
    let (dir, records) = (temp("memory-reuse"), temp("memory-reuse-records"));
    let log = sh_path(&records.join("log"));
    std::fs::write(dir.join("notes"), "0").unwrap();
    let text = checks_text(&[("built", &format!("echo built >> {log}"))]).replace(
        "id = \"built\"\nrun",
        "id = \"built\"\ninputs = [\"src\"]\nrun",
    );
    std::fs::write(dir.join(FILE), text).unwrap();
    for _ in 0..2 {
        let r = cli(&["run", "--store", "memory", "-q"], Some(&dir)).await;
        assert_eq!(r.code, 0, "{}", r.stderr);
        assert!(!r.stdout.contains("were not run"), "{}", r.stdout);
    }
    let ran = std::fs::read_to_string(records.join("log")).unwrap();
    assert_eq!(ran, "built\nbuilt\n");
}
