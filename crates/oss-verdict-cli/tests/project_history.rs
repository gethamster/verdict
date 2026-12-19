//! Worktrees without a locally available target still have a known HEAD.
mod common;
use common::*;
use oss_verdict_cli::contract::FILE;
use std::path::Path;

async fn check(dir: &Path, expected: i32) {
    let mut cmd = bin();
    cmd.current_dir(dir)
        .args(["run", "--all", "--store", "memory"]);
    let r = ran(cmd).await;
    assert_eq!(r.code, expected, "{}", r.stderr);
    if expected == 3 {
        assert!(
            r.stderr.contains("changes/other/contract.toml"),
            "{}",
            r.stderr
        );
    }
}

#[tokio::test]
async fn detached_shallow_and_unborn_checkouts_require_only_known_contracts() {
    let d = temp("detached");
    std::fs::write(d.join(FILE), checks_text(&[("one", "true")])).unwrap();
    git(&d, &["init", "-q"]);
    check(&d, 0).await;
    git(&d, &["add", "."]);
    git(&d, &["commit", "-qm", "standing"]);
    git(&d, &["checkout", "--detach", "-q"]);
    check(&d, 0).await;
    git(&d, &["checkout", "-qb", "stable"]);
    let path = ".verdict/changes/other/contract.toml";
    std::fs::create_dir_all(d.join(path).parent().unwrap()).unwrap();
    let other = checks_text(&[("two", "true")])
        .lines()
        .filter(|l| !l.starts_with("thread"))
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(d.join(path), format!("thread = \"other\"\n{other}\n")).unwrap();
    git(&d, &["add", "."]);
    git(&d, &["commit", "-qm", "change"]);
    let clone = temp("shallow");
    git(
        &clone,
        &[
            "clone",
            "--depth=1",
            "--no-local",
            d.to_str().unwrap(),
            "app",
        ],
    );
    let app = clone.join("app");
    assert_eq!(git(&app, &["rev-parse", "--is-shallow-repository"]), "true");
    git(&app, &["checkout", "--detach", "-q"]);
    check(&app, 0).await;
    git(&app, &["rm", "-q", path]);
    check(&app, 3).await;
}
