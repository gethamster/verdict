//! Repository layout, saved decisions and checks against the merge base.
mod common;
use common::*;
use std::{fs, path::Path};

const OLD: &str = ".oss-verdict";
const NEW: &str = ".verdict";

fn project(root: &Path, folder: &str, thread: &str) {
    let path = root.join(folder);
    fs::create_dir_all(&path).unwrap();
    fs::write(
        path.join("contract.toml"),
        format!(
            r#"project = "api"
thread = "{thread}"
version = 1
[[check]]
id = "receipt"
run = "exit 0"
[[obligation]]
id = "saved"
claim = "The receipt exists."
falsifier = "The receipt is missing."
check = "receipt"
"#
        ),
    )
    .unwrap();
}

fn sample() -> (tempfile::TempDir, tempfile::TempDir) {
    isolate();
    (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap())
}

async fn call(d: &Path, store: &Path, args: &[&str], code: i32) -> Ran {
    let mut c = bin();
    c.current_dir(d)
        .env(
            "OSS_VERDICT_STORE",
            format!("sqlite://{}", sh_path(&store.join("records.db"))),
        )
        .args(args);
    let r = ran(c).await;
    assert_eq!(r.code, code, "{args:?}\n{}\n{}", r.stdout, r.stderr);
    r
}

#[tokio::test]
async fn new_project() {
    let (p, db) = sample();
    let (d, s) = (p.path(), db.path());
    fs::write(
        d.join("package.json"),
        r#"{"scripts":{"test":"node --test"}}"#,
    )
    .unwrap();
    call(d, s, &["init"], 0).await;
    assert!(d.join(NEW).join("contract.toml").is_file());
    assert!(d.join(NEW).join(".gitignore").is_file());
    assert!(!d.join(OLD).exists());
    call(d, s, &["init"], 3).await;
    call(d, s, &["validate", "--all"], 0).await;
    for args in [
        &["skill"][..],
        &["init", "--help"],
        &["status", "--help"],
        &["run", "--help"],
    ] {
        let r = call(d, s, args, 0).await;
        assert!(!r.stdout.contains(OLD), "{args:?}");
    }
}

#[tokio::test]
async fn history_and_base() {
    let (p, db) = sample();
    let (d, s) = (p.path(), db.path());
    project(d, OLD, "main");
    project(d, &format!("{OLD}/changes/retry"), "retry");
    git_repo(d);
    call(d, s, &["init"], 3).await;
    assert!(!d.join(NEW).exists());
    call(d, s, &["validate", "--all"], 0).await;
    call(d, s, &["freeze", "--all"], 0).await;
    let before = call(d, s, &["run", "--all"], 0).await;
    assert_eq!(before.stdout.lines().count(), 2);
    call(d, s, &["status", "--json"], 0).await;
    fs::rename(d.join(OLD), d.join(NEW)).unwrap();
    call(d, s, &["show", "--commit", "HEAD"], 0).await;
    let old = call(d, s, &["show", "--commit", "HEAD", "--all"], 0).await;
    assert_eq!(before.stdout, old.stdout);
    call(d, s, &["status", "--json"], 2).await;
    let migrated = call(d, s, &["run", "--all", "--base", "HEAD"], 0).await;
    assert_eq!(before.stdout, migrated.stdout);
    git(d, &["add", "--all"]);
    git(d, &["commit", "-qm", "Move the contracts"]);
    call(d, s, &["show", "--commit", "HEAD", "--all"], 0).await;
    call(d, s, &["show", "--commit", "HEAD^", "--all"], 0).await;
    fs::remove_dir_all(d.join(NEW).join("changes")).unwrap();
    for rev in ["HEAD", "HEAD^"] {
        let missing = call(d, s, &["run", "--all", "--base", rev], 3).await;
        assert!(missing.stderr.contains("retry"), "{}", missing.stderr);
    }
}

#[tokio::test]
async fn ambiguous_layout() {
    let (p, db) = sample();
    let (d, s) = (p.path(), db.path());
    project(d, OLD, "main");
    project(d, &format!("{NEW}/changes/retry"), "retry");
    call(d, s, &["validate", "--all"], 3).await;
    project(d, NEW, "main");
    call(d, s, &["freeze", "--all"], 3).await;
    call(d, s, &["status", "--json"], 3).await;
    git_repo(d);
    call(d, s, &["show", "--commit", "HEAD"], 3).await;
    call(d, s, &["show", "--all", "--commit", "HEAD"], 3).await;
    // An explicit selection remains available for diagnosis.
    call(
        d,
        s,
        &["validate", "--contract", &format!("{NEW}/contract.toml")],
        0,
    )
    .await;
}
