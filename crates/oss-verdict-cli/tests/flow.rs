//! The run flow against the in-process API.

mod common;

use common::*;
use oss_verdict_cli::api::Api;
use oss_verdict_cli::artifact::{self, Source};
use oss_verdict_cli::contract::{Project, FILE};
use oss_verdict_cli::flow::{self, Origin};
use oss_verdict_cli::{intoto, render, Error};
use oss_verdict_schema::verdict::{Decision, ObligationState};
use std::path::Path;

async fn evidence_count(api: &Api, contract_id: i64) -> usize {
    let path = format!("/v1/evidence?tenant=local&contract={contract_id}");
    let list = api.get(&path, "test").await.unwrap().unwrap();
    list.as_array().unwrap().len()
}

async fn frozen_id(api: &Api, version: u32) -> Option<i64> {
    let path = format!("/v1/contracts/local/p/t/{version}");
    api.get(&path, "test")
        .await
        .unwrap()
        .map(|c| c["id"].as_i64().unwrap())
}

#[tokio::test]
async fn json_is_the_record_and_markdown_shows_it() {
    let dir = temp("record");
    let p = project(&dir, 1, "It works.", "true");
    let api = Api::memory();
    let r = flow::run(&api, &p, &opts("env-a", Source::Manifest))
        .await
        .unwrap();
    assert_eq!(r.decision, Decision::Accept);

    let path = format!("/v1/verdicts/local/p/t/1/{}", r.artifact.digest);
    let stored = api.get(&path, "test").await.unwrap().unwrap();
    assert_eq!(r.record, stored, "the record is what the service stored");
    assert_eq!(
        render::output(&r, render::Format::Json),
        format!("{:#}\n", stored)
    );

    let md = render::markdown(&r);
    assert!(md.starts_with("## oss-verdict: ACCEPT"), "{md}");
    assert!(md.contains(&r.artifact.digest), "{md}");
    assert!(md.contains("`env-a`"), "{md}");
    for j in &r.judged {
        assert_eq!(j.state, ObligationState::Supported);
        let id = j.evidence_ids[0];
        assert!(md.contains(&format!("#{id} `c` pass")), "{md}");
    }
    assert!(md.contains("`o1`: It works. | yes | supported"), "{md}");
    assert!(
        md.contains("`o2`: Optional extra. | no | supported"),
        "{md}"
    );
}

#[tokio::test]
async fn rerun_reuses_the_verdict() {
    let dir = temp("rerun");
    let p = project(&dir, 1, "It works.", "true");
    let api = Api::memory();
    let o = opts("env-a", Source::Manifest);
    let first = flow::run(&api, &p, &o).await.unwrap();
    let count = evidence_count(&api, first.contract.id).await;
    let again = flow::run(&api, &p, &o).await.unwrap();
    assert_eq!(again.origin, Origin::AlreadyJudged);
    assert_eq!(again.record, first.record);
    assert_eq!(evidence_count(&api, first.contract.id).await, count);
    assert!(again.notes.is_empty(), "{:?}", again.notes);
    assert!(render::markdown(&again).contains("already judged"));
}

#[tokio::test]
async fn changed_contract_needs_a_new_version() {
    let dir = temp("version");
    let api = Api::memory();
    let o = opts("env-a", Source::Manifest);
    let base = contract_text(1, "It works.", "true");
    std::fs::write(dir.join(FILE), &base).unwrap();
    flow::run(&api, &Project::load(&dir).unwrap(), &o)
        .await
        .unwrap();

    for (edit, why) in [
        (base.replace("It works.", "It works well."), "claim"),
        (base.replace("run = \"true\"", "run = \"true \""), "run"),
        (
            base.replace("run = \"true\"", "run = \"true\"\nexpect = \"x\""),
            "expect",
        ),
        (
            base.replace("run = \"true\"", "run = \"true\"\ntimeout_secs = 5"),
            "timeout",
        ),
        (
            base.replace("version = 1", "version = 1\ndecision_refs = [\"d\"]"),
            "decision_refs",
        ),
        (
            base.replace("mandatory = false", "mandatory = true"),
            "mandatory",
        ),
    ] {
        std::fs::write(dir.join(FILE), &edit).unwrap();
        let err = flow::run(&api, &Project::load(&dir).unwrap(), &o)
            .await
            .unwrap_err();
        assert!(
            matches!(&err, Error::Usage(m) if m.contains("bump `version`")),
            "{why}: {err}"
        );
    }
    std::fs::write(dir.join(FILE), base.replace("version = 1", "version = 2")).unwrap();
    flow::run(&api, &Project::load(&dir).unwrap(), &o)
        .await
        .unwrap();
}

#[tokio::test]
async fn could_not_run_records_nothing_and_is_not_sticky() {
    let dir = temp("cnr");
    // The tool lives outside the project, so fixing it leaves the files alone.
    let tools = temp("cnr-tools");
    let tool = tools.join("tool.sh");
    let api = Api::memory();
    let o = opts("env-a", Source::Manifest);
    let p = project(&dir, 1, "It works.", &format!("sh {}", tool.display()));
    let before = artifact::digest(&dir, Source::Manifest).unwrap();

    let err = flow::run(&api, &p, &o).await.unwrap_err();
    let msg = err.to_string();
    assert!(matches!(err, Error::Local(_)), "{msg}");
    assert!(
        msg.contains("`c`") && msg.contains("Nothing was recorded"),
        "{msg}"
    );
    let id = frozen_id(&api, 1).await.unwrap();
    assert_eq!(evidence_count(&api, id).await, 0, "evidence was recorded");
    let path = format!("/v1/verdicts/local/p/t/1/{}", before.digest);
    assert_eq!(
        api.get(&path, "test").await.unwrap(),
        None,
        "a verdict was issued"
    );

    // A timeout is the same: nothing is recorded.
    let slow = temp("cnr-slow");
    std::fs::write(
        slow.join(FILE),
        contract_text(1, "It works.", "sleep 5")
            .replace("run = \"sleep 5\"", "run = \"sleep 5\"\ntimeout_secs = 1"),
    )
    .unwrap();
    let slow_api = Api::memory();
    let err = flow::run(&slow_api, &Project::load(&slow).unwrap(), &o)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("timed out"), "{err}");
    assert_eq!(evidence_count(&slow_api, 1).await, 0);

    // Fix the cause; the same files now get a verdict.
    std::fs::write(&tool, "exit 0\n").unwrap();
    let r = flow::run(&api, &p, &o).await.unwrap();
    assert_eq!(r.artifact, before);
    assert_eq!(r.decision, Decision::Accept);
}

#[tokio::test]
async fn report_shows_what_was_judged_not_what_was_asked() {
    // The contract file lives outside the files being judged, so editing it
    // leaves the artifact alone.
    let dir = temp("judged");
    let outside = temp("judged-contract").join("contract.toml");
    std::fs::write(&outside, contract_text(1, "It works.", "true")).unwrap();
    let p = Project::load_from(&dir, &outside).unwrap();
    let api = Api::memory();
    flow::run(&api, &p, &opts("env-a", Source::Manifest))
        .await
        .unwrap();

    // Another environment, same files: the verdict is shown with the
    // environment it was judged in, and nothing claims env-b.
    let r = flow::run(&api, &p, &opts("env-b", Source::Manifest))
        .await
        .unwrap();
    assert_eq!(r.origin, Origin::AlreadyJudged);
    assert_eq!(r.environments().into_iter().collect::<Vec<_>>(), ["env-a"]);
    assert!(
        r.notes
            .iter()
            .any(|n| n.contains("env-b") && n.contains("not checked")),
        "{:?}",
        r.notes
    );
    let md = render::markdown(&r);
    assert!(md.contains("| Environment | `env-a` |"), "{md}");
    assert!(!md.contains("env-b"), "{md}");
    assert!(!intoto::statement(&r).to_string().contains("env-b"));

    // Edit the local claim and flags without a version bump: `show` still
    // prints what was judged, and says the file differs.
    let edited = contract_text(1, "Edited claim.", "true").replace("mandatory = false", "");
    std::fs::write(&outside, edited).unwrap();
    let local = Project::load_from(&dir, &outside).unwrap();
    let shown = flow::show(&api, &local, Source::Manifest)
        .await
        .unwrap()
        .unwrap();
    let md = render::markdown(&shown);
    assert!(
        md.contains("It works.") && !md.contains("Edited claim."),
        "{md}"
    );
    assert!(md.contains("`o2`: Optional extra. | no |"), "{md}");
    assert!(
        shown
            .notes
            .iter()
            .any(|n| n.contains("differs from the frozen v1")),
        "{:?}",
        shown.notes
    );
}

/// Digest the repo, asserting the real index is byte-for-byte untouched.
fn digest(dir: &Path) -> String {
    let before = index_bytes(dir);
    let a = artifact::digest(dir, Source::Auto).unwrap();
    assert_eq!(index_bytes(dir), before, "the git index changed");
    assert_eq!(a.kind_name(), "git_tree");
    a.digest
}

#[tokio::test]
async fn digest_sees_every_edit() {
    let dir = temp("edits");
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    for (f, body) in [
        ("a.txt", "a\n"),
        ("sub/b.txt", "b\n"),
        ("with space.txt", "s\n"),
        ("secret.log", "tracked\n"),
    ] {
        std::fs::write(dir.join(f), body).unwrap();
    }
    git_repo(&dir);
    std::fs::write(dir.join(".gitignore"), "*.log\n").unwrap();
    git(&dir, &["add", ".gitignore"]);
    git(&dir, &["commit", "-q", "-m", "ignore logs"]);

    let clean = digest(&dir);
    assert_eq!(digest(&dir), clean, "not deterministic");
    let tree = match artifact::digest(&dir, Source::Auto).unwrap().kind {
        artifact::Kind::GitTree { tree, .. } => tree,
        k => panic!("{k:?}"),
    };
    assert_eq!(tree, git(&dir, &["rev-parse", "HEAD^{tree}"]));

    // Each edit changes the digest; undoing it restores the clean digest.
    type Change = Box<dyn Fn(&Path)>;
    let edits: Vec<(&str, Change, Change)> = vec![
        (
            "content",
            Box::new(|d| std::fs::write(d.join("a.txt"), "changed\n").unwrap()),
            Box::new(|d| std::fs::write(d.join("a.txt"), "a\n").unwrap()),
        ),
        (
            "deletion in a subdirectory",
            Box::new(|d| std::fs::remove_file(d.join("sub/b.txt")).unwrap()),
            Box::new(|d| std::fs::write(d.join("sub/b.txt"), "b\n").unwrap()),
        ),
        (
            "mode",
            Box::new(|d| chmod(&d.join("a.txt"), 0o755)),
            Box::new(|d| chmod(&d.join("a.txt"), 0o644)),
        ),
        (
            "name with a space",
            Box::new(|d| std::fs::write(d.join("with space.txt"), "t\n").unwrap()),
            Box::new(|d| std::fs::write(d.join("with space.txt"), "s\n").unwrap()),
        ),
        (
            "tracked file that matches .gitignore",
            Box::new(|d| std::fs::write(d.join("secret.log"), "edited\n").unwrap()),
            Box::new(|d| std::fs::write(d.join("secret.log"), "tracked\n").unwrap()),
        ),
        (
            "untracked file",
            Box::new(|d| std::fs::write(d.join("new.txt"), "n\n").unwrap()),
            Box::new(|d| std::fs::remove_file(d.join("new.txt")).unwrap()),
        ),
        (
            "assume-unchanged file",
            Box::new(|d| {
                git(d, &["update-index", "--assume-unchanged", "a.txt"]);
                std::fs::write(d.join("a.txt"), "hidden edit\n").unwrap();
            }),
            Box::new(|d| {
                std::fs::write(d.join("a.txt"), "a\n").unwrap();
                git(d, &["update-index", "--no-assume-unchanged", "a.txt"]);
            }),
        ),
        (
            "skip-worktree file",
            Box::new(|d| {
                git(d, &["update-index", "--skip-worktree", "a.txt"]);
                std::fs::write(d.join("a.txt"), "hidden edit\n").unwrap();
            }),
            Box::new(|d| {
                std::fs::write(d.join("a.txt"), "a\n").unwrap();
                git(d, &["update-index", "--no-skip-worktree", "a.txt"]);
            }),
        ),
    ];
    for (what, edit, undo) in &edits {
        edit(&dir);
        assert_ne!(digest(&dir), clean, "{what} did not change the digest");
        undo(&dir);
        assert_eq!(digest(&dir), clean, "undoing {what} did not restore it");
    }

    // An ignored untracked file is not part of the artifact.
    std::fs::write(dir.join("build.log"), "noise\n").unwrap();
    assert_eq!(digest(&dir), clean, "an ignored file changed the digest");
}

fn chmod(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[tokio::test]
async fn manifest_is_plain_and_names_what_changed() {
    let dir = temp("manifest");
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    let a = artifact::digest(&dir, Source::Manifest).unwrap();
    // Entries named .git are skipped at any depth.
    std::fs::create_dir_all(dir.join("vendor/.git")).unwrap();
    std::fs::write(dir.join("vendor/.git/HEAD"), "x\n").unwrap();
    assert_eq!(
        artifact::digest(&dir, Source::Manifest).unwrap().digest,
        a.digest
    );
    // A symlink counts by its target.
    std::os::unix::fs::symlink("a.txt", dir.join("link")).unwrap();
    let linked = artifact::digest(&dir, Source::Manifest).unwrap();
    assert_eq!(artifact::changed(&a, &linked), ["link"]);
    // Anything that is not a file, directory or symlink is refused, rather
    // than read (a FIFO would block forever).
    let fifo = dir.join("pipe");
    assert!(std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap()
        .success());
    let err = artifact::digest(&dir, Source::Manifest).unwrap_err();
    assert!(
        err.to_string()
            .contains("only files, directories and symlinks"),
        "{err}"
    );
    std::fs::remove_file(&fifo).unwrap();

    // A check that writes into the project is caught, and the file is named.
    let p = project(&dir, 1, "It works.", "echo x > out.txt");
    let err = flow::run(&Api::memory(), &p, &opts("env-a", Source::Manifest))
        .await
        .unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("changed the files") && msg.contains("out.txt"),
        "{msg}"
    );
}

#[tokio::test]
async fn git_failure_is_an_error_not_a_manifest() {
    let dir = temp("git-fail");
    std::fs::write(dir.join(FILE), contract_text(1, "It works.", "true")).unwrap();
    git_repo(&dir);
    let run = |extra: &[(&str, &Path)]| {
        let mut c = bin();
        c.args(["run", "--ephemeral", "--quiet", "--dir"]).arg(&dir);
        for (k, v) in extra {
            c.env(k, v);
        }
        ran(c)
    };
    // Sanity: the repo works and is judged as a git tree.
    let ok = run(&[]).await;
    assert_eq!(ok.code, 0, "{}", ok.stderr);
    assert!(ok.stdout.contains("(git tree)"), "{}", ok.stdout);

    // A broken git config.
    let bad = temp("git-bad-config").join("gitconfig");
    std::fs::write(&bad, "[core\n").unwrap();
    let r = run(&[("GIT_CONFIG_GLOBAL", &bad)]).await;
    assert_eq!(r.code, 3, "{}{}", r.stdout, r.stderr);
    assert!(r.stdout.is_empty(), "{}", r.stdout);
    assert!(
        r.stderr.contains("git") && r.stderr.contains("failed"),
        "{}",
        r.stderr
    );

    // git missing in a work tree.
    let only_sh = path_with_only_sh();
    let r = run(&[("PATH", &only_sh)]).await;
    assert_eq!(r.code, 3, "{}{}", r.stdout, r.stderr);
    assert!(r.stderr.contains("git is not installed"), "{}", r.stderr);

    // Outside a work tree, no git is needed: the files are a manifest.
    let plain = temp("git-none");
    std::fs::write(plain.join(FILE), contract_text(1, "It works.", "true")).unwrap();
    let mut c = bin();
    c.args(["run", "--ephemeral", "--quiet", "--dir"])
        .arg(&plain)
        .env("PATH", &only_sh);
    let r = ran(c).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stdout.contains("(manifest)"), "{}", r.stdout);
}
