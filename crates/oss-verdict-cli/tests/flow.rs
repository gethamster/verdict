//! The run flow against the in-process API, without spawning the binary.

use oss_verdict_cli::api::Api;
use oss_verdict_cli::artifact::{self, Source};
use oss_verdict_cli::contract::{Project, FILE};
use oss_verdict_cli::{flow, render};
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "ov-cli-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(d.join(".oss-verdict")).unwrap();
    d
}

/// Two obligations, one optional, sharing one check.
fn project(dir: &Path, version: u32, claim: &str, check: &str) -> Project {
    std::fs::write(
        dir.join(FILE),
        format!(
            r#"project = "p"
thread = "t"
version = {version}

[[check]]
id = "c"
run = "{check}"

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
        ),
    )
    .unwrap();
    Project::load(dir).unwrap()
}

#[tokio::test]
async fn json_is_the_record_and_markdown_shows_it() {
    let dir = temp("record");
    let p = project(&dir, 1, "It works.", "true");
    let api = Api::memory();
    let r = flow::run(&api, &p, "env-a", Source::Manifest)
        .await
        .unwrap();

    // The report carries the stored verdict exactly as the API serves it.
    let path = format!(
        "/v1/verdicts/local/p/t/1/{}",
        oss_verdict_cli::api::segment(&r.artifact.digest)
    );
    let stored = api.get(&path).await.unwrap();
    assert_eq!(stored.status, 200);
    assert_eq!(r.verdict, stored.body);
    let shown = flow::show(&api, &p, "env-a", Source::Manifest)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(shown.verdict, stored.body);

    // The Markdown shows the decision, the artifact and every obligation with
    // its state and the evidence weighed.
    let md = render::markdown(&p.contract, &r);
    assert!(md.contains("## oss-verdict: ACCEPT"), "{md}");
    assert!(md.contains(&r.artifact.digest));
    for row in r.verdict["obligations"].as_array().unwrap() {
        let id = row["obligation_id"].as_str().unwrap();
        let state = row["state"].as_str().unwrap();
        let line = md.lines().find(|l| l.contains(&format!("`{id}`"))).unwrap();
        assert!(line.contains(state), "{line}");
        for e in row["evidence_ids"].as_array().unwrap() {
            assert!(line.contains(&format!("#{e} `c` pass")), "{line}");
        }
    }
    assert_eq!(r.verdict["obligations"].as_array().unwrap().len(), 2);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn rerun_reuses_the_verdict() {
    let dir = temp("rerun");
    let p = project(&dir, 1, "It works.", "true");
    let api = Api::memory();
    let first = flow::run(&api, &p, "env-a", Source::Manifest)
        .await
        .unwrap();
    let second = flow::run(&api, &p, "env-a", Source::Manifest)
        .await
        .unwrap();
    assert!(!first.reused && second.reused);
    assert_eq!(first.verdict["id"], second.verdict["id"]);
    assert_eq!(first.evidence, second.evidence, "no new evidence rows");
    assert_eq!(first.evidence.len(), 2);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn changed_contract_needs_a_new_version() {
    let dir = temp("version");
    let api = Api::memory();
    let p = project(&dir, 1, "It works.", "true");
    flow::run(&api, &p, "env-a", Source::Manifest)
        .await
        .unwrap();

    let changed = project(&dir, 1, "It works, differently.", "true");
    let err = flow::run(&api, &changed, "env-a", Source::Manifest)
        .await
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("already frozen") && err.contains("bump `version`"),
        "{err}"
    );
    // The frozen contract still has the original claim.
    let stored = api.get("/v1/contracts/local/p/t/1").await.unwrap();
    assert_eq!(stored.body["obligations"][0]["claim"], "It works.");

    let bumped = project(&dir, 2, "It works, differently.", "true");
    assert!(flow::run(&api, &bumped, "env-a", Source::Manifest)
        .await
        .is_ok());
    std::fs::remove_dir_all(&dir).unwrap();
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.email=t@example.com", "-c", "user.name=t"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn artifact_digest_is_faithful_and_leaves_git_alone() {
    let dir = temp("digest");
    git(&dir, &["init", "-q"]);
    std::fs::write(dir.join(".gitignore"), "*.log\n").unwrap();
    std::fs::write(dir.join("a.txt"), "one\n").unwrap();
    git(&dir, &["add", "."]);
    git(&dir, &["commit", "-qm", "init"]);
    std::fs::write(dir.join("staged.txt"), "staged\n").unwrap();
    git(&dir, &["add", "staged.txt"]);

    let index = || std::fs::read(dir.join(".git/index")).unwrap();
    let status = || git(&dir, &["status", "--porcelain"]);
    let (index0, status0) = (index(), status());
    let d = || artifact::digest(&dir, Source::Auto).unwrap();

    let base = d();
    assert_eq!(base.kind, "git_tree");
    assert_eq!(d(), base, "deterministic");
    assert_eq!(
        (index(), status()),
        (index0.clone(), status0.clone()),
        "git untouched"
    );

    std::fs::write(dir.join("a.txt"), "two\n").unwrap();
    let edited = d();
    assert_ne!(edited, base, "a tracked edit changes the digest");
    std::fs::write(dir.join("a.txt"), "one\n").unwrap();
    assert_eq!(d(), base, "reverting restores it");

    std::fs::write(dir.join("new.txt"), "x\n").unwrap();
    let untracked = d();
    assert_ne!(untracked, base, "an untracked file changes the digest");
    std::fs::write(dir.join("debug.log"), "noise\n").unwrap();
    assert_eq!(d(), untracked, "an ignored file does not");

    assert_eq!(index(), index0, "the real index is never written");
    // Outside git, the manifest is deterministic and sensitive to edits too.
    let m = || artifact::digest(&dir, Source::Manifest).unwrap();
    assert_eq!(m(), m());
    let before = m();
    std::fs::write(dir.join("new.txt"), "y\n").unwrap();
    assert_ne!(m(), before);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn the_same_files_can_be_judged_under_two_contracts() {
    let dir = temp("two");
    let api = Api::memory();
    let first = project(&dir, 1, "It works.", "true");
    flow::run(&api, &first, "env-a", Source::Manifest)
        .await
        .unwrap();
    let mut second = project(&dir, 1, "It works.", "true");
    second.contract.thread = "other".into();
    let r = flow::run(&api, &second, "env-a", Source::Manifest)
        .await
        .unwrap();
    assert_eq!(r.decision(), "accept");
    std::fs::remove_dir_all(&dir).unwrap();
}
