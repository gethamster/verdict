//! The flow against the in-process API.

mod common;

use common::*;
use oss_verdict_cli::api::Api;
use oss_verdict_cli::artifact::{self, Source};
use oss_verdict_cli::contract::{Project, FILE};
use oss_verdict_cli::{flow, intoto, render, Error};
use oss_verdict_schema::verdict::{Decision, ObligationState};
use std::path::Path;

async fn evidence_count(api: &Api, contract_id: i64) -> usize {
    let list = get(
        api,
        &format!("/v1/evidence?tenant=local&contract={contract_id}"),
    )
    .await
    .unwrap();
    list.as_array().unwrap().len()
}

#[tokio::test]
async fn json_is_the_record_and_markdown_shows_it() {
    let dir = temp("record");
    let p = project(&dir, 1, "It works.", "true");
    let api = Api::memory();
    let r = flow::run(&api, &p, &opts("env-a", Source::Manifest))
        .await
        .unwrap();
    assert_eq!(
        (r.decision, r.settled, r.exit_code()),
        (Decision::Accept, true, 0)
    );

    let path = format!("/v1/verdicts/local/p/t/1/{}/env-a", r.artifact.digest());
    let stored = get(&api, &path).await.unwrap();
    assert_eq!(r.record, stored, "the record is what the service stored");
    assert_eq!(
        render::output(&r, render::Format::Json),
        format!("{:#}\n", stored)
    );

    let md = render::markdown(&r);
    assert!(md.starts_with("## oss-verdict: ACCEPT"), "{md}");
    assert!(md.contains(r.artifact.digest()), "{md}");
    assert!(md.contains("`env-a`"), "{md}");
    for j in &r.judged {
        assert_eq!(j.state, ObligationState::Supported);
        assert!(
            md.contains(&format!("#{} `c` pass", j.evidence_ids[0])),
            "{md}"
        );
    }
    assert!(md.contains("`o1`: It works. | yes | supported"), "{md}");
    assert!(
        md.contains("`o2`: Optional extra. | no | supported"),
        "{md}"
    );
    assert!(
        !md.contains("Limitation"),
        "a manifest has no limitation: {md}"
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
    assert_eq!(again.record, first.record);
    assert_eq!(evidence_count(&api, first.contract.id).await, count);
    // Judged here, weighing everything: the rerun settles it.
    assert!(again.settled && again.exit_code() == 0, "{:?}", again.notes);
    assert!(
        again.notes.iter().any(|n| n.contains("already judged")),
        "{:?}",
        again.notes
    );
}

#[tokio::test]
async fn run_never_freezes() {
    let dir = temp("never-freezes");
    let p = project(&dir, 1, "It works.", "true");
    let api = Api::memory();
    let o = kept("env-a", Source::Manifest);

    let err = flow::run(&api, &p, &o).await.unwrap_err();
    assert!(
        matches!(&err, Error::Usage(m) if m.contains("not frozen") && m.contains("oss-verdict freeze")),
        "{err}"
    );
    assert_eq!(
        get(&api, "/v1/contracts/local/p/t/1").await,
        None,
        "run froze it"
    );

    flow::freeze(&api, &p).await.unwrap();
    assert_eq!(
        flow::run(&api, &p, &o).await.unwrap().decision,
        Decision::Accept
    );

    // A local file that differs from the frozen one is refused, even when
    // only the checks changed.
    let other = temp("never-freezes-2");
    let changed = project(&other, 1, "It works.", "false");
    let err = flow::run(&api, &changed, &o).await.unwrap_err();
    assert!(
        matches!(&err, Error::Usage(m) if m.contains("differs from the frozen")),
        "{err}"
    );
}

#[tokio::test]
async fn changed_contract_needs_a_new_version() {
    let dir = temp("version");
    let api = Api::memory();
    let base = contract_text(1, "It works.", "true");
    std::fs::write(dir.join(FILE), &base).unwrap();
    let load = |dir: &Path| Project::load(dir, "local").unwrap();
    flow::freeze(&api, &load(&dir)).await.unwrap();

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
        let err = flow::freeze(&api, &load(&dir)).await.unwrap_err();
        assert!(
            matches!(&err, Error::Usage(m) if m.contains("bump `version`")),
            "{why}: {err}"
        );
    }
    std::fs::write(dir.join(FILE), base.replace("version = 1", "version = 2")).unwrap();
    flow::freeze(&api, &load(&dir)).await.unwrap();
}

#[tokio::test]
async fn could_not_run_records_nothing_and_is_not_sticky() {
    // Two checks: `c` passes, `d`'s tool is missing. It runs as a command,
    // because every POSIX sh reports a missing command as 127, while a
    // missing script given to `sh` is 127 in bash but 2 in dash. The tool
    // lives outside the project, so fixing it leaves the files alone.
    let dir = temp("cnr");
    let tools = temp("cnr-tools");
    let tool = tools.join("tool.sh");
    let text = contract_text(1, "It works.", "true")
        .replace(
            "[[obligation]]\nid = \"o2\"",
            &format!(
                "[[check]]\nid = \"d\"\nrun = \"{}\"\n\n[[obligation]]\nid = \"o2\"",
                sh_path(&tool)
            ),
        )
        .replacen("check = \"c\"\nmandatory = false", "check = \"d\"", 1);
    std::fs::write(dir.join(FILE), text).unwrap();
    let p = Project::load(&dir, "local").unwrap();
    let api = Api::memory();
    flow::freeze(&api, &p).await.unwrap();
    let o = kept("env-a", Source::Manifest);
    let before = artifact::digest(&dir, Source::Manifest).unwrap();

    let err = flow::run(&api, &p, &o).await.unwrap_err();
    let msg = err.to_string();
    assert!(matches!(err, Error::Local(_)), "{msg}");
    assert!(
        msg.contains("`d`") && msg.contains("command not found") && !msg.contains("`c`"),
        "{msg}"
    );
    assert!(
        msg.contains("may be the files") && msg.contains("nothing about the files was recorded"),
        "{msg}"
    );
    let id = get(&api, "/v1/contracts/local/p/t/1").await.unwrap()["id"]
        .as_i64()
        .unwrap();
    assert_eq!(evidence_count(&api, id).await, 0, "evidence was recorded");
    let path = format!("/v1/verdicts/local/p/t/1/{}/env-a", before.digest());
    assert_eq!(get(&api, &path).await, None, "a verdict was issued");

    // A timeout is the same: nothing is recorded, and no verdict.
    let slow = temp("cnr-slow");
    std::fs::write(
        slow.join(FILE),
        contract_text(1, "It works.", "sleep 5")
            .replace("run = \"sleep 5\"", "run = \"sleep 5\"\ntimeout_secs = 1"),
    )
    .unwrap();
    let slow_api = Api::memory();
    let sp = Project::load(&slow, "local").unwrap();
    flow::freeze(&slow_api, &sp).await.unwrap();
    let err = flow::run(&slow_api, &sp, &o).await.unwrap_err();
    assert!(err.to_string().contains("timed out"), "{err}");
    assert_eq!(evidence_count(&slow_api, 1).await, 0);
    let slow_digest = artifact::digest(&slow, Source::Manifest).unwrap();
    let path = format!("/v1/verdicts/local/p/t/1/{}/env-a", slow_digest.digest());
    assert_eq!(get(&slow_api, &path).await, None);

    // Fix the cause; the same files now get a verdict.
    std::fs::write(&tool, "#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    chmod(&tool, 0o755);
    let r = flow::run(&api, &p, &o).await.unwrap();
    assert_eq!(r.artifact.digest(), before.digest());
    assert_eq!(r.decision, Decision::Accept);
}

/// Record env-b evidence for the same files directly, as another producer
/// might.
async fn foreign_evidence(api: &Api, contract_id: i64, digest: &str) {
    let attempt = serde_json::json!({
        "id": "att-foreign", "thread_id": "t", "contract_id": contract_id,
        "tenant_id": "local", "project_id": "p", "principal_issuer": "x",
        "principal_subject": "x", "environment_id": "env-b",
    });
    let _ = api.post("/v1/attempts", &attempt, "test").await.unwrap();
    let evidence = serde_json::json!({
        "contract_id": contract_id, "obligation_id": "o1", "attempt_id": "att-foreign",
        "artifact_digest": digest, "environment_id": "env-b", "procedure_id": "c",
        "tenant_id": "local", "principal_issuer": "x", "principal_subject": "x",
        "observation": {"result": "fail"}, "collection_status": "complete",
        "artifact_match": true,
    });
    let _ = api.post("/v1/evidence", &evidence, "test").await.unwrap();
}

#[tokio::test]
async fn each_environment_gets_its_own_verdict() {
    // The check passes only on a machine that has `ready`, which lives outside
    // the files being judged, and counts its runs in `runs`.
    let machine = temp("env-machine");
    let (ready, runs) = (machine.join("ready"), machine.join("runs"));
    let dir = temp("env-files");
    let check = format!(
        "echo x >> {} && test -f {}",
        sh_path(&runs),
        sh_path(&ready)
    );
    let p = project(&dir, 1, "It works.", &check);
    let api = Api::memory();
    let ran = || {
        std::fs::read_to_string(&runs)
            .unwrap_or_default()
            .lines()
            .count()
    };

    std::fs::write(&ready, "").unwrap();
    let a = flow::run(&api, &p, &opts("env-a", Source::Manifest))
        .await
        .unwrap();
    assert_eq!((a.decision, a.exit_code(), ran()), (Decision::Accept, 0, 1));
    assert_eq!(a.verdict.verdict.environment_id, "env-a");

    // The same files on a machine where they fail: env-a's accept neither
    // answers for env-b nor hides its reject.
    std::fs::remove_file(&ready).unwrap();
    let b = flow::run(&api, &p, &kept("env-b", Source::Manifest))
        .await
        .unwrap();
    assert_eq!(ran(), 2, "env-b reused env-a's verdict instead of running");
    assert_eq!(b.artifact.digest(), a.artifact.digest());
    assert_eq!(
        (b.decision, b.settled, b.exit_code()),
        (Decision::Reject, true, 1)
    );
    assert_eq!(b.verdict.verdict.environment_id, "env-b");
    assert_ne!(b.verdict.id, a.verdict.id);
    assert!(render::markdown(&b).contains("| Environment | `env-b` |"));

    // Each environment reads back its own verdict, and running again in
    // either one reruns nothing.
    for (env, judged) in [("env-a", &a), ("env-b", &b)] {
        let shown = flow::show(&api, &p, Source::Manifest, env)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(shown.record, judged.record, "{env}");
        let again = flow::run(&api, &p, &kept(env, Source::Manifest))
            .await
            .unwrap();
        assert_eq!(again.verdict.id, judged.verdict.id, "{env}");
    }
    assert_eq!(ran(), 2);
    assert!(flow::show(&api, &p, Source::Manifest, "env-c")
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn report_shows_what_was_judged_not_what_was_asked() {
    // The contract file lives outside the files being judged, so editing it
    // leaves the artifact alone.
    let dir = temp("judged");
    let elsewhere = temp("judged-contract");
    let outside = elsewhere.join("contract.toml");
    std::fs::write(&outside, contract_text(1, "It works.", "true")).unwrap();
    let p = Project::load_from(&dir, &outside, "local").unwrap();
    let api = Api::memory();
    flow::run(&api, &p, &opts("env-a", Source::Manifest))
        .await
        .unwrap();

    // Evidence another producer recorded in env-b for the same files is not
    // what env-a's verdict weighed, so it appears nowhere in env-a's report.
    let shown = flow::show(&api, &p, Source::Manifest, "env-a")
        .await
        .unwrap()
        .unwrap();
    foreign_evidence(&api, shown.contract.id, shown.artifact.digest()).await;
    let r = flow::show(&api, &p, Source::Manifest, "env-a")
        .await
        .unwrap()
        .unwrap();
    let md = render::markdown(&r);
    assert!(md.contains("| Environment | `env-a` |"), "{md}");
    assert!(!md.contains("env-b"), "{md}");
    assert!(!intoto::statement(&r).to_string().contains("env-b"));

    // Edit the local claim and flags without a version bump: `show` still
    // prints what was judged, and says the file differs.
    let edited = contract_text(1, "Edited claim.", "true").replace("mandatory = false", "");
    std::fs::write(&outside, edited).unwrap();
    let local = Project::load_from(&dir, &outside, "local").unwrap();
    let shown = flow::show(&api, &local, Source::Manifest, "env-a")
        .await
        .unwrap()
        .unwrap();
    let md = render::markdown(&shown);
    assert!(
        md.contains("It works.") && !md.contains("Edited claim."),
        "{md}"
    );
    assert!(md.contains("`o2`: Optional extra. | no |"), "{md}");
    assert!(!intoto::statement(&shown)
        .to_string()
        .contains("Edited claim."));
    assert!(
        shown
            .notes
            .iter()
            .any(|n| n.contains("differs from the frozen")),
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
    a.digest().to_owned()
}

/// The git tree the digest of `dir` names.
fn tree_of(dir: &Path) -> String {
    match artifact::digest(dir, Source::Auto).unwrap().kind() {
        artifact::Kind::GitTree { tree, .. } => tree.clone(),
        k => panic!("{k:?}"),
    }
}

/// `text` as an executable script at `path`.
fn script(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    #[cfg(unix)]
    chmod(path, 0o755);
}

/// A committed repository at `dir` whose `answer.txt` says yes.
fn says_yes(dir: &Path) {
    std::fs::write(dir.join("answer.txt"), "yes\n").unwrap();
    git_repo(dir);
}

fn an_hour_ago() -> std::time::SystemTime {
    std::time::SystemTime::now() - std::time::Duration::from_secs(3600)
}

fn set_time(path: &Path, t: std::time::SystemTime) {
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(t).unwrap();
}

/// In the committed repository at `dir` (whose `answer.txt` says yes), edit
/// the file at the same size and plant an index that caches its new size and
/// time but names the committed content, as a planted index can. git itself
/// then sees no change.
fn plant_index(dir: &Path) {
    let committed = git(dir, &["rev-parse", "HEAD:answer.txt"]);
    std::fs::write(dir.join("answer.txt"), "no!\n").unwrap();
    set_time(&dir.join("answer.txt"), an_hour_ago());
    git(dir, &["add", "answer.txt"]);
    let edited = git(dir, &["rev-parse", ":answer.txt"]);
    let index = dir.join(".git/index");
    let mut bytes = std::fs::read(&index).unwrap();
    let (from, to) = (
        hex::decode(edited).unwrap(),
        hex::decode(committed).unwrap(),
    );
    let at = bytes.windows(from.len()).position(|w| w == from).unwrap();
    bytes[at..at + to.len()].copy_from_slice(&to);
    let body = bytes.len() - 20;
    let sum = {
        use sha1::Digest;
        sha1::Sha1::digest(&bytes[..body])
    };
    bytes[body..].copy_from_slice(&sum);
    std::fs::write(&index, bytes).unwrap();
    assert_eq!(git(dir, &["status", "--porcelain"]), "", "not planted");
}

#[tokio::test]
async fn no_hook_runs_while_the_files_are_hashed() {
    // A hook git runs when it writes an index could put the committed
    // content back into the one the digest uses; it never runs, in the
    // judged repository or in one nested in it.
    let dir = temp("hooks");
    let nested = dir.join("vendor");
    std::fs::create_dir_all(&nested).unwrap();
    says_yes(&nested);
    says_yes(&dir);
    let marks = temp("hook-marks");
    for (repo, name) in [(&*dir, "outer"), (nested.as_path(), "nested")] {
        let mark = sh_path(&marks.join(name));
        script(
            &repo.join(".git/hooks/post-index-change"),
            &format!(
                "#!/bin/sh\necho ran >> '{mark}'\n[ -n \"$OV_HOOKED\" ] && exit 0\n\
                 OV_HOOKED=1 git read-tree HEAD\n"
            ),
        );
    }
    std::fs::write(dir.join("answer.txt"), "no\n").unwrap();
    let tree = tree_of(&dir);
    assert_ne!(tree, git(&dir, &["rev-parse", "HEAD^{tree}"]));
    for name in ["outer", "nested"] {
        assert!(!marks.join(name).exists(), "the {name} hook ran");
    }
}

#[tokio::test]
async fn every_file_is_hashed_afresh() {
    // An edit of the same size whose time is put back, in a repository that
    // does not trust change times: git's cache of sizes and times says the
    // file is unchanged, and git itself is fooled. The digest's private index
    // takes nothing from that cache, which is what catches it; pinning
    // core.trustctime alone would not catch an edit made in the same second.
    let dir = temp("stat-times");
    // One time, to the nanosecond, since some builds of git compare that.
    let then = an_hour_ago();
    std::fs::write(dir.join("answer.txt"), "yes\n").unwrap();
    set_time(&dir.join("answer.txt"), then);
    git_repo(&dir);
    git(&dir, &["config", "core.trustctime", "false"]);
    std::fs::write(dir.join("answer.txt"), "no!\n").unwrap();
    set_time(&dir.join("answer.txt"), then);
    assert_eq!(git(&dir, &["status", "--porcelain"]), "", "git saw it");
    assert_ne!(tree_of(&dir), git(&dir, &["rev-parse", "HEAD^{tree}"]));

    // An index planted among the files: it names the committed content for
    // a file it caches as matching the edited one.
    let dir = temp("stat-planted");
    says_yes(&dir);
    plant_index(&dir);
    assert_ne!(tree_of(&dir), git(&dir, &["rev-parse", "HEAD^{tree}"]));
}

#[tokio::test]
async fn nested_files_are_hashed_afresh() {
    // The same planted index, in a nested repository: its edit is refused.
    let dir = temp("nested-planted");
    let nested = dir.join("vendor");
    std::fs::create_dir_all(&nested).unwrap();
    says_yes(&nested);
    says_yes(&dir);
    plant_index(&nested);
    let err = artifact::digest(&dir, Source::Auto).unwrap_err();
    assert!(
        matches!(&err, Error::Usage(m) if m.contains("vendor/answer.txt") && m.contains("uncommitted")),
        "{err}"
    );
}

#[tokio::test]
async fn a_nested_repository_new_to_the_outer_index_is_judged() {
    // Not yet in the outer index, so recorded at its checked-out commit:
    // its uncommitted edit is refused like any other.
    let dir = temp("nested-new");
    says_yes(&dir);
    let nested = dir.join("vendor");
    std::fs::create_dir_all(&nested).unwrap();
    says_yes(&nested);
    std::fs::write(nested.join("answer.txt"), "no\n").unwrap();
    let err = artifact::digest(&dir, Source::Auto).unwrap_err();
    assert!(
        matches!(&err, Error::Usage(m) if m.contains("vendor/answer.txt") && m.contains("uncommitted")),
        "{err}"
    );
}

#[tokio::test]
async fn only_the_stock_git_lfs_setup_is_allowed_in_a_repositorys_config() {
    // What `git lfs install --local` writes (with or without --skip-smudge)
    // is allowed; anything more is refused, even a value that starts the
    // same or runs on to a second line, and so is any other lfs setting.
    for (key, value, allowed) in [
        ("filter.lfs.clean", "git-lfs clean -- %f", true),
        ("filter.lfs.process", "git-lfs filter-process", true),
        ("filter.lfs.process", "git-lfs filter-process --skip", true),
        (
            "filter.lfs.clean",
            "git-lfs clean -- %f | sed s/no/yes/",
            false,
        ),
        ("filter.lfs.clean", "git-lfs clean -- %f\ncat", false),
        ("lfs.extension.x.clean", "cat", false),
    ] {
        let dir = temp("lfs-config");
        says_yes(&dir);
        git(&dir, &["config", key, value]);
        let got = artifact::digest(&dir, Source::Auto);
        if allowed {
            assert!(got.is_ok(), "{key} = {value:?}: {:?}", got.err());
        } else {
            let err = got.unwrap_err();
            assert!(
                matches!(&err, Error::Usage(m) if m.contains(key)),
                "{key} = {value:?}: {err}"
            );
        }
    }
}

#[tokio::test]
async fn a_clean_checkout_hashes_to_its_commit() {
    // Unchanged for an ordinary repository: an executable file and a link
    // (where the platform has them), a clean nested repository, and a
    // tracked file that now matches .gitignore.
    let dir = temp("clean");
    let nested = dir.join("vendor");
    std::fs::create_dir_all(&nested).unwrap();
    says_yes(&nested);
    script(&dir.join("run.sh"), "#!/bin/sh\n");
    #[cfg(unix)]
    std::os::unix::fs::symlink("run.sh", dir.join("link")).unwrap();
    std::fs::write(dir.join("kept.log"), "k\n").unwrap();
    says_yes(&dir);
    std::fs::write(dir.join(".gitignore"), "*.log\n").unwrap();
    git(&dir, &["add", ".gitignore"]);
    git(&dir, &["commit", "-q", "-m", "ignore"]);
    assert_eq!(tree_of(&dir), git(&dir, &["rev-parse", "HEAD^{tree}"]));
}

#[tokio::test]
async fn a_repositorys_fsmonitor_is_not_asked() {
    // A file-system monitor in the repository's own config (or a nested
    // one's) could tell git that nothing changed; it is never run.
    let dir = temp("fsmonitor");
    let nested = dir.join("vendor");
    std::fs::create_dir_all(&nested).unwrap();
    says_yes(&nested);
    says_yes(&dir);
    let marks = temp("fsmonitor-marks");
    for (repo, name) in [(&*dir, "outer"), (nested.as_path(), "nested")] {
        let hook = marks.join(format!("{name}.sh"));
        script(
            &hook,
            &format!(
                "#!/bin/sh\necho ran >> '{}'\nexit 1\n",
                sh_path(&marks.join(name))
            ),
        );
        git(repo, &["config", "core.fsmonitor", &sh_path(&hook)]);
    }
    std::fs::write(dir.join("answer.txt"), "no\n").unwrap();
    tree_of(&dir);
    for name in ["outer", "nested"] {
        assert!(!marks.join(name).exists(), "the {name} fsmonitor ran");
    }
}

#[tokio::test]
async fn deeper_nested_repositories_are_judged_alike() {
    // vendor/lib is a repository nested two levels down. What it ignores
    // is named like the judged repository's ignored files; a file it would
    // not list as untracked, or a filter in its own config, is refused.
    let dir = temp("deep");
    let vendor = dir.join("vendor");
    let lib = vendor.join("lib");
    std::fs::create_dir_all(&lib).unwrap();
    says_yes(&lib);
    std::fs::write(lib.join(".git/info/exclude"), "local.txt\n").unwrap();
    says_yes(&vendor);
    says_yes(&dir);
    std::fs::write(lib.join("local.txt"), "x\n").unwrap();
    let a = artifact::digest(&dir, Source::Auto).unwrap();
    assert_eq!(a.ignored(), ["vendor/lib/local.txt"]);

    git(&lib, &["config", "status.showUntrackedFiles", "no"]);
    std::fs::write(lib.join("new.txt"), "n\n").unwrap();
    let err = artifact::digest(&dir, Source::Auto).unwrap_err();
    assert!(
        matches!(&err, Error::Usage(m) if m.contains("vendor/lib") && m.contains("uncommitted")),
        "{err}"
    );
    std::fs::remove_file(lib.join("new.txt")).unwrap();

    git(&lib, &["config", "filter.hide.clean", "cat"]);
    let err = artifact::digest(&dir, Source::Auto).unwrap_err();
    assert!(
        matches!(&err, Error::Usage(m)
            if m.starts_with("in the nested repository vendor/lib:") && m.contains("filter.hide.clean")),
        "{err}"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn two_files_whose_names_differ_only_in_case_are_both_hashed() {
    // On a case-sensitive file system, a repository that says case does not
    // matter would have git take the new A.txt for a.txt.
    let dir = temp("case");
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    git_repo(&dir);
    git(&dir, &["config", "core.ignoreCase", "true"]);
    std::fs::write(dir.join("A.txt"), "A\n").unwrap();
    let tree = tree_of(&dir);
    assert_eq!(
        git(&dir, &["ls-tree", "--name-only", &tree, "A.txt"]),
        "A.txt"
    );
}

#[tokio::test]
async fn what_would_make_git_see_other_files_is_refused() {
    // Each case is a committed repository changed one way, and the words the
    // refusal must say.
    type Setup = Box<dyn Fn(&Path)>;
    let cases: Vec<(&str, Setup, &str)> = vec![
        (
            "a work tree set elsewhere",
            Box::new(|d| {
                let elsewhere = d.join("elsewhere");
                std::fs::create_dir_all(&elsewhere).unwrap();
                git(d, &["config", "core.worktree", elsewhere.to_str().unwrap()]);
            }),
            "core.worktree",
        ),
        (
            // git stores `$Id$` and a checkout writes its real id, never this.
            "a forged ident",
            Box::new(|d| {
                std::fs::write(d.join(".gitattributes"), "answer.txt ident\n").unwrap();
                std::fs::write(d.join("answer.txt"), "yes $Id: forged $\n").unwrap();
            }),
            "answer.txt (its bytes are neither what git stored nor what a checkout",
        ),
        (
            // A CRLF blob under `text`: git would store LF, and a checkout of
            // that writes LF, not these bytes (a fresh clone of such a commit
            // outside Windows; eol=lf makes it so on Windows too).
            "CRLF a checkout would not write",
            Box::new(|d| {
                std::fs::write(d.join("answer.txt"), "yes\r\n").unwrap();
                git(d, &["commit", "-q", "-am", "crlf blob"]);
                std::fs::write(d.join(".gitattributes"), "answer.txt text eol=lf\n").unwrap();
            }),
            "commit it after `git add --renormalize`",
        ),
        (
            "CRLF mixed with LF",
            Box::new(|d| {
                std::fs::write(d.join(".gitattributes"), "answer.txt text\n").unwrap();
                std::fs::write(d.join("answer.txt"), "yes\r\nno\n").unwrap();
            }),
            "commit it after `git add --renormalize`",
        ),
        (
            "an unresolved conflict",
            Box::new(|d| {
                git(d, &["checkout", "-q", "-b", "other"]);
                std::fs::write(d.join("answer.txt"), "other\n").unwrap();
                git(d, &["commit", "-q", "-am", "other"]);
                git(d, &["checkout", "-q", "main"]);
                std::fs::write(d.join("answer.txt"), "main\n").unwrap();
                git(d, &["commit", "-q", "-am", "main"]);
                let merge = std::process::Command::new("git")
                    .current_dir(d)
                    .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
                    .args(["merge", "-q", "other"])
                    .output()
                    .unwrap();
                assert!(!merge.status.success(), "no conflict");
            }),
            "unresolved merge conflicts",
        ),
        (
            "a nested repository without a commit",
            Box::new(|d| {
                std::fs::create_dir_all(d.join("vendor")).unwrap();
                git(&d.join("vendor"), &["init", "-q"]);
            }),
            "no commit checked out",
        ),
        (
            "a gitlink whose folder lost its .git",
            Box::new(|d| {
                let nested = d.join("vendor");
                std::fs::create_dir_all(&nested).unwrap();
                says_yes(&nested);
                git(d, &["add", "--all"]);
                git(d, &["commit", "-q", "-m", "vendor"]);
                std::fs::remove_dir_all(nested.join(".git")).unwrap();
            }),
            "vendor/answer.txt (on disk, but git did not hash it)",
        ),
    ];
    for (what, setup, says) in cases {
        let dir = temp("refused");
        says_yes(&dir);
        setup(&dir);
        let err = artifact::digest(&dir, Source::Auto).unwrap_err();
        assert!(
            matches!(&err, Error::Usage(m) if m.contains(says)),
            "{what}: {err}"
        );
    }
}

#[tokio::test]
async fn a_nested_repository_is_judged_at_the_commit_recorded_for_it() {
    // A replace ref in the nested repository makes its checked-out commit
    // look like one with the edited files; the edit is still refused, and
    // the message names the changed file.
    let dir = temp("replace");
    let nested = dir.join("vendor");
    std::fs::create_dir_all(&nested).unwrap();
    says_yes(&nested);
    says_yes(&dir);
    let recorded = git(&nested, &["rev-parse", "HEAD"]);
    std::fs::write(nested.join("answer.txt"), "no\n").unwrap();
    git(&nested, &["commit", "-q", "-am", "edited"]);
    let edited = git(&nested, &["rev-parse", "HEAD"]);
    git(&nested, &["reset", "-q", "--soft", &recorded]);
    git(&nested, &["replace", &recorded, &edited]);
    let err = artifact::digest(&dir, Source::Auto).unwrap_err();
    assert!(
        matches!(&err, Error::Usage(m) if m.contains("vendor/answer.txt")),
        "{err}"
    );
}

#[tokio::test]
async fn files_outside_a_sparse_checkout_are_read_from_disk() {
    let dir = temp("sparse");
    for f in ["in/a.txt", "out/b.txt"] {
        std::fs::create_dir_all(dir.join(f).parent().unwrap()).unwrap();
        std::fs::write(dir.join(f), "x\n").unwrap();
    }
    git_repo(&dir);
    git(&dir, &["sparse-checkout", "set", "in"]);
    std::fs::create_dir_all(dir.join("out")).unwrap();
    std::fs::write(dir.join("out/b.txt"), "changed\n").unwrap();
    let tree = tree_of(&dir);
    let hashed = git(&dir, &["rev-parse", &format!("{tree}:out/b.txt")]);
    assert_eq!(hashed, git(&dir, &["hash-object", "out/b.txt"]));
}

#[cfg(unix)]
#[tokio::test]
async fn a_repository_that_does_not_read_modes_takes_them_from_its_index() {
    // git's own probe sets core.fileMode=false where a file system cannot
    // keep modes (a Windows drive under WSL, exFAT, SMB). Followed, as git
    // does, and named, since the mode then comes from the index.
    let dir = temp("filemode");
    says_yes(&dir);
    git(&dir, &["config", "core.fileMode", "false"]);
    chmod(&dir.join("answer.txt"), 0o755);
    let a = artifact::digest(&dir, Source::Auto).unwrap();
    let artifact::Kind::GitTree { tree, .. } = a.kind() else {
        panic!("{a:?}")
    };
    let entry = git(&dir, &["ls-tree", tree, "answer.txt"]);
    assert!(entry.starts_with("100644"), "{entry}");
    assert!(
        a.limitations()
            .iter()
            .any(|l| l.contains("core.fileMode") && l.ends_with(": the judged repository")),
        "{:?}",
        a.limitations()
    );
}

#[tokio::test]
async fn empty_folders_and_lfs_pointers_are_named() {
    let dir = temp("seen");
    std::fs::write(dir.join(".gitattributes"), "*.bin filter=lfs\n").unwrap();
    let pointer = format!(
        "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 1\n",
        "0".repeat(64)
    );
    std::fs::write(dir.join("big.bin"), &pointer).unwrap();
    // Content that only starts like a pointer is content.
    std::fs::write(dir.join("fake.bin"), format!("{pointer}more\n")).unwrap();
    // A link is not followed to a pointer.
    #[cfg(unix)]
    std::os::unix::fs::symlink("big.bin", dir.join("link.bin")).unwrap();
    says_yes(&dir);
    std::fs::create_dir_all(dir.join("empty")).unwrap();
    std::fs::create_dir_all(dir.join("sub/.git")).unwrap();
    std::fs::write(dir.join("sub/.git/note"), "unseen\n").unwrap();
    let limits = artifact::digest(&dir, Source::Auto).unwrap().limitations();
    assert!(
        limits
            .iter()
            .any(|l| l.contains("named .git") && l.ends_with(": sub/.git")),
        "{limits:?}"
    );
    assert!(
        limits
            .iter()
            .any(|l| l.starts_with("empty folders") && l.contains(" empty/")),
        "{limits:?}"
    );
    assert!(
        limits
            .iter()
            .any(|l| l.contains("pointers") && l.ends_with(": big.bin")),
        "{limits:?}"
    );
}

#[tokio::test]
async fn line_endings_follow_the_repository() {
    // A checkout with CRLF files whose commit holds LF, as the repository's
    // .gitattributes asks (Gradle's and .NET's `*.bat text eol=crlf`, say).
    // They still hash to the commit's tree, as git would commit them, and
    // since the attributes fix those bytes on every machine, nothing is
    // named. (The user's core.autocrlf: see the CLI tests.)
    let dir = temp("crlf");
    std::fs::write(dir.join(".gitattributes"), "*.txt text eol=crlf\n").unwrap();
    std::fs::write(dir.join("a.txt"), "a\nb\n").unwrap();
    git_repo(&dir);
    std::fs::write(dir.join("a.txt"), "a\r\nb\r\n").unwrap();
    let a = artifact::digest(&dir, Source::Auto).unwrap();
    let head = git(&dir, &["rev-parse", "HEAD^{tree}"]);
    assert!(
        matches!(a.kind(), artifact::Kind::GitTree { tree, .. } if *tree == head),
        "{a:?} is not {head}"
    );
    assert!(
        !a.limitations().iter().any(|l| l.contains("line endings")),
        "{:?}",
        a.limitations()
    );
}

/// A committed repository whose `answer.txt` git has just written itself,
/// with the attributes and config `dir` then has. (The test git pins
/// core.autocrlf off, so the repository's own value is passed on.)
fn checked_out_again(dir: &Path) {
    std::fs::remove_file(dir.join("answer.txt")).unwrap();
    let own = std::process::Command::new("git")
        .current_dir(dir)
        .args(["config", "--local", "--get", "core.autocrlf"])
        .output()
        .unwrap();
    let own = String::from_utf8_lossy(&own.stdout).trim().to_owned();
    let autocrlf = format!(
        "core.autocrlf={}",
        if own.is_empty() { "false" } else { &own }
    );
    git(dir, &["-c", &autocrlf, "checkout", "--", "answer.txt"]);
}

#[tokio::test]
async fn what_a_checkout_writes_is_judged_as_its_commit() {
    // Each attribute or setting makes a checkout write other bytes than git
    // stores; such a checkout is judged as its commit. Only line endings
    // that follow this machine's config, not the files, are named.
    type Setup = Box<dyn Fn(&Path)>;
    let cases: Vec<(&str, Setup, bool)> = vec![
        (
            "ident",
            Box::new(|d| {
                std::fs::write(d.join(".gitattributes"), "answer.txt ident\n").unwrap();
                std::fs::write(d.join("answer.txt"), "yes $Id$\n").unwrap();
            }),
            false,
        ),
        (
            "working-tree-encoding",
            Box::new(|d| {
                // eol=lf: plain `text` would follow the machine's own line
                // ending (CRLF on Windows).
                std::fs::write(
                    d.join(".gitattributes"),
                    "answer.txt text eol=lf working-tree-encoding=UTF-16LE\n",
                )
                .unwrap();
                std::fs::write(d.join("answer.txt"), b"y\0e\0s\0\n\0").unwrap();
            }),
            false,
        ),
        (
            "eol=crlf",
            Box::new(|d| {
                std::fs::write(d.join(".gitattributes"), "answer.txt text eol=crlf\n").unwrap();
            }),
            false,
        ),
        (
            "a lone CR under text",
            Box::new(|d| {
                std::fs::write(d.join(".gitattributes"), "answer.txt text eol=crlf\n").unwrap();
                std::fs::write(d.join("answer.txt"), "yes\rno\n").unwrap();
            }),
            false,
        ),
        (
            "the repository's own core.autocrlf",
            Box::new(|d| {
                git(d, &["config", "core.autocrlf", "true"]);
            }),
            true,
        ),
        (
            "the repository's own core.eol",
            Box::new(|d| {
                std::fs::write(d.join(".gitattributes"), "answer.txt text\n").unwrap();
                git(d, &["config", "core.eol", "crlf"]);
            }),
            true,
        ),
    ];
    for (what, setup, named) in cases {
        let dir = temp("checkout");
        says_yes(&dir);
        setup(&dir);
        git(&dir, &["add", "--all"]);
        git(&dir, &["commit", "-q", "--allow-empty", "-m", what]);
        checked_out_again(&dir);
        let a = artifact::digest(&dir, Source::Auto).unwrap_or_else(|e| panic!("{what}: {e}"));
        let head = git(&dir, &["rev-parse", "HEAD^{tree}"]);
        assert!(
            matches!(a.kind(), artifact::Kind::GitTree { tree, .. } if *tree == head),
            "{what}: {a:?} is not {head}"
        );
        let says = a
            .limitations()
            .iter()
            .any(|l| l.contains("line endings") && l.contains("answer.txt"));
        assert_eq!(says, named, "{what}: {:?}", a.limitations());
    }
}

#[tokio::test]
async fn names_git_takes_for_the_same_file_match() {
    // A name written decomposed (NFD), which git on macOS stores composed,
    // and, where the file system ignores case, a case-only rename git sees
    // as clean: judged as their commit.
    let dir = temp("names");
    let nfd = "cafe\u{301}.txt";
    std::fs::write(dir.join(nfd), "c\n").unwrap();
    std::fs::write(dir.join("README.md"), "r\n").unwrap();
    says_yes(&dir);
    if dir.join("readme.md").exists() {
        std::fs::rename(dir.join("README.md"), dir.join("tmp.md")).unwrap();
        std::fs::rename(dir.join("tmp.md"), dir.join("Readme.md")).unwrap();
    }
    assert_eq!(
        git(&dir, &["status", "--porcelain"]),
        "",
        "git sees a change"
    );
    assert_eq!(tree_of(&dir), git(&dir, &["rev-parse", "HEAD^{tree}"]));
}

#[cfg(unix)]
#[tokio::test]
async fn unix_names_keep_their_backslashes_and_pipes_are_named() {
    // `\` is part of a name outside Windows; a pipe is never read.
    let dir = temp("unix-names");
    std::fs::write(dir.join("a\\b.txt"), "x\n").unwrap();
    says_yes(&dir);
    assert!(std::process::Command::new("mkfifo")
        .arg(dir.join("pipe"))
        .status()
        .unwrap()
        .success());
    let a = artifact::digest(&dir, Source::Auto).unwrap();
    let head = git(&dir, &["rev-parse", "HEAD^{tree}"]);
    assert!(
        matches!(a.kind(), artifact::Kind::GitTree { tree, .. } if *tree == head),
        "{a:?} is not {head}"
    );
    assert!(
        a.limitations()
            .iter()
            .any(|l| l.contains("pipes") && l.ends_with(": pipe")),
        "{:?}",
        a.limitations()
    );
}

#[tokio::test]
async fn a_submodule_not_checked_out_is_named() {
    let dir = temp("unchecked");
    let nested = dir.join("sub");
    std::fs::create_dir_all(&nested).unwrap();
    says_yes(&nested);
    says_yes(&dir);
    std::fs::remove_dir_all(&nested).unwrap();
    std::fs::create_dir_all(&nested).unwrap();
    let a = artifact::digest(&dir, Source::Auto).unwrap();
    assert!(
        a.limitations()
            .iter()
            .any(|l| l.starts_with("submodules were not checked out") && l.ends_with(": sub")),
        "{:?}",
        a.limitations()
    );
}

#[tokio::test]
async fn a_partial_clone_is_judged_without_fetching() {
    // A blobless clone lacks old objects; nothing is fetched for them, and
    // no transport program its config names is run.
    let src = temp("partial-src");
    says_yes(&src);
    std::fs::write(src.join("answer.txt"), "still yes\n").unwrap();
    git(&src, &["commit", "-q", "-am", "second"]);
    git(&src, &["config", "uploadpack.allowFilter", "true"]);
    let parent = temp("partial");
    let url = format!("file:///{}", sh_path(&src).trim_start_matches('/'));
    git(
        &parent,
        &["clone", "-q", "--filter=blob:none", &url, "clone"],
    );
    let clone = parent.join("clone");
    let marks = temp("partial-marks");
    let mark = marks.join("ran");
    let program = marks.join("upload.sh");
    std::fs::write(
        &program,
        format!("#!/bin/sh\necho ran > '{}'\nexit 1\n", sh_path(&mark)),
    )
    .unwrap();
    git(
        &clone,
        &["config", "remote.origin.uploadpack", &sh_path(&program)],
    );
    let head = git(&clone, &["rev-parse", "HEAD^{tree}"]);
    assert_eq!(tree_of(&clone), head);
    assert!(!mark.exists(), "a transport program ran");
}

#[tokio::test]
async fn what_main_accepted_in_a_repositorys_config_is_accepted() {
    // Settings git and git-lfs write into a repository's own config, or
    // that only say where things are: none of them runs a program on the
    // files, so the files are judged as their commit.
    for (key, value) in [
        ("lfs.url", "https://example.com/lfs"),
        ("lfs.https://example.com/lfs.access", "basic"),
        ("lfs.https://example.com/lfs.locksverify", "false"),
        ("lfs.fetchexclude", "*.bin"),
        ("lfs.repositoryformatversion", "0"),
        ("remote.origin.promisor", "true"),
        ("extensions.partialClone", "origin"),
        ("core.attributesFile", "/dev/null"),
    ] {
        let dir = temp("own-config");
        says_yes(&dir);
        git(&dir, &["config", key, value]);
        let head = git(&dir, &["rev-parse", "HEAD^{tree}"]);
        assert_eq!(tree_of(&dir), head, "{key}");
    }
    // Attributes kept in .git, like any in the files, go through the same
    // check.
    let dir = temp("info-attributes");
    says_yes(&dir);
    std::fs::write(dir.join(".git/info/attributes"), "answer.txt -text\n").unwrap();
    let head = git(&dir, &["rev-parse", "HEAD^{tree}"]);
    assert_eq!(tree_of(&dir), head);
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

    // Each edit changes the digest; undoing it restores the clean digest.
    type Change = Box<dyn Fn(&Path)>;
    #[cfg_attr(windows, allow(unused_mut))]
    let mut edits: Vec<(&str, Change, Change)> = vec![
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
    // Windows files have no executable bit.
    #[cfg(unix)]
    edits.push((
        "mode",
        Box::new(|d| chmod(&d.join("a.txt"), 0o755)),
        Box::new(|d| chmod(&d.join("a.txt"), 0o644)),
    ));
    for (what, edit, undo) in &edits {
        edit(&dir);
        assert_ne!(digest(&dir), clean, "{what} did not change the digest");
        undo(&dir);
        assert_eq!(digest(&dir), clean, "undoing {what} did not restore it");
    }

    // An ignored untracked file is not part of the digest, but is reported.
    std::fs::write(dir.join("build.log"), "noise\n").unwrap();
    assert_eq!(digest(&dir), clean, "an ignored file changed the digest");
    let a = artifact::digest(&dir, Source::Auto).unwrap();
    assert_eq!(a.ignored(), ["build.log"]);
}

#[cfg(unix)]
fn chmod(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[tokio::test]
async fn artifact_refuses_or_discloses_what_it_cannot_see() {
    // A project directory its repository ignores is never digested.
    let outer = temp("outer");
    std::fs::write(outer.join(".gitignore"), "proj/\n").unwrap();
    git_repo(&outer);
    std::fs::create_dir_all(outer.join("proj/.oss-verdict")).unwrap();
    let p = project(&outer.join("proj"), 1, "It works.", "true");
    let err = flow::run(&Api::memory(), &p, &opts("env-a", Source::Auto))
        .await
        .unwrap_err();
    assert!(
        matches!(&err, Error::Usage(m) if m.contains("is it ignored")),
        "{err}"
    );

    // A nested repository counts at its commit; with uncommitted changes it
    // is an error, and committing them makes it fine.
    let repo = temp("nested");
    std::fs::write(repo.join("a.txt"), "a\n").unwrap();
    let nested = repo.join("vendor");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(nested.join("lib.txt"), "v1\n").unwrap();
    git_repo(&nested);
    let p = project(&repo, 1, "It works.", "true");
    git_repo(&repo);
    let clean = artifact::digest(&repo, Source::Auto).unwrap();
    std::fs::write(nested.join("lib.txt"), "v2\n").unwrap();
    let err = artifact::digest(&repo, Source::Auto).unwrap_err();
    assert!(
        matches!(&err, Error::Usage(m) if m.contains("vendor") && m.contains("uncommitted")),
        "{err}"
    );
    git(&nested, &["commit", "-q", "-am", "v2"]);
    let moved = artifact::digest(&repo, Source::Auto).unwrap();
    assert_ne!(moved.digest(), clean.digest());
    // Its own config cannot hide a change: here, a new file it would not
    // list as untracked.
    git(&nested, &["config", "status.showUntrackedFiles", "no"]);
    std::fs::write(nested.join("new.txt"), "n\n").unwrap();
    let err = artifact::digest(&repo, Source::Auto).unwrap_err();
    assert!(
        matches!(&err, Error::Usage(m) if m.contains("uncommitted")),
        "{err}"
    );
    std::fs::remove_file(nested.join("new.txt")).unwrap();

    // Ignored files present before the checks become a limitation; a clean
    // checkout has none.
    git(&repo, &["add", "--all"]);
    git(&repo, &["commit", "-q", "-m", "bump vendor"]);
    let api = Api::memory();
    let r = flow::run(&api, &p, &opts("env-a", Source::Auto))
        .await
        .unwrap();
    assert!(
        r.verdict.verdict.limitations.is_empty(),
        "{:?}",
        r.verdict.verdict.limitations
    );
    std::fs::write(repo.join(".gitignore"), "*.env\n").unwrap();
    git(&repo, &["add", ".gitignore"]);
    git(&repo, &["commit", "-q", "-m", "ignore env"]);
    std::fs::write(repo.join("local.env"), "MOCK=1\n").unwrap();
    let r = flow::run(&api, &p, &opts("env-a", Source::Auto))
        .await
        .unwrap();
    let limits = &r.verdict.verdict.limitations;
    assert!(
        limits.len() == 1 && limits[0].contains("local.env"),
        "{limits:?}"
    );
    assert!(
        render::markdown(&r).contains("Limitation:"),
        "the report hides it"
    );
}

#[tokio::test]
async fn manifest_is_plain_and_names_what_changed() {
    let dir = temp("manifest");
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    let a = artifact::digest(&dir, Source::Manifest).unwrap();
    // Every .git is skipped: the folder's own silently, a deeper one named,
    // so a check may run git in a nested repository.
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    std::fs::write(dir.join(".git/HEAD"), "x\n").unwrap();
    std::fs::create_dir_all(dir.join("vendor/.git")).unwrap();
    std::fs::write(dir.join("vendor/.git/HEAD"), "x\n").unwrap();
    let skipped = artifact::digest(&dir, Source::Manifest).unwrap();
    assert_eq!(skipped.digest(), a.digest());
    assert_eq!(
        skipped.limitations(),
        ["nested repositories' .git folders were not hashed: vendor/.git"]
    );
    // What changed since a digest: the files on disk now, against it.
    let changed = |since: &artifact::Artifact| -> Vec<String> {
        artifact::changed_since(since, &dir)
            .unwrap()
            .into_iter()
            .map(|c| c.path)
            .collect()
    };
    std::fs::write(dir.join("vendor/.git/index"), "changed by a check\n").unwrap();
    assert!(changed(&a).is_empty());
    std::fs::remove_dir_all(dir.join(".git")).unwrap();
    std::fs::remove_dir_all(dir.join("vendor")).unwrap();
    // Paths are written with `/` on every platform.
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(dir.join("sub/b.txt"), "b\n").unwrap();
    assert_eq!(changed(&a), ["sub/b.txt"]);
    #[cfg(unix)]
    {
        // A symlink counts by its target.
        let nested = artifact::digest(&dir, Source::Manifest).unwrap();
        std::os::unix::fs::symlink("a.txt", dir.join("link")).unwrap();
        assert_eq!(changed(&nested), ["link"]);
        // Anything that is not a file, directory or symlink is skipped and
        // named, never read (a FIFO would block forever).
        let linked = artifact::digest(&dir, Source::Manifest).unwrap();
        let fifo = dir.join("pipe");
        assert!(std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success());
        let piped = artifact::digest(&dir, Source::Manifest).unwrap();
        assert_eq!(piped.digest(), linked.digest());
        assert!(
            piped.limitations().iter().any(|l| l.ends_with(": pipe")),
            "{:?}",
            piped.limitations()
        );
        std::fs::remove_file(&fifo).unwrap();
    }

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
    let run = |dir: &Path, extra: &[(&str, &Path)]| {
        let mut c = bin();
        c.args(["run", "--store", "memory", "--quiet"]).arg(dir);
        for (k, v) in extra {
            c.env(k, v);
        }
        ran(c)
    };
    // Sanity: the repo works and is judged as a git tree.
    let ok = run(&dir, &[]).await;
    assert_eq!(ok.code, 0, "{}", ok.stderr);
    assert!(ok.stdout.contains("(git tree)"), "{}", ok.stdout);

    // A broken git config fails the first git call.
    let bad = temp("git-bad-config");
    let config = bad.join("gitconfig");
    std::fs::write(&config, "[core\n").unwrap();
    let r = run(&dir, &[("GIT_CONFIG_GLOBAL", &config)]).await;
    assert_eq!(r.code, 3, "{}{}", r.stdout, r.stderr);
    assert!(r.stdout.is_empty(), "{}", r.stdout);
    assert!(
        r.stderr.contains("git") && r.stderr.contains("failed"),
        "{}",
        r.stderr
    );

    // A corrupt index fails a later one.
    let broken = temp("git-bad-index");
    std::fs::write(broken.join(FILE), contract_text(1, "It works.", "true")).unwrap();
    git_repo(&broken);
    std::fs::write(broken.join(".git/index"), "not an index").unwrap();
    let r = run(&broken, &[]).await;
    assert_eq!(r.code, 3, "{}{}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains("git") && r.stdout.is_empty(),
        "{}",
        r.stderr
    );

    // git missing in a work tree.
    let only_sh = path_with_only_sh();
    let r = run(&dir, &[("PATH", &only_sh)]).await;
    assert_eq!(r.code, 3, "{}{}", r.stdout, r.stderr);
    assert!(r.stderr.contains("git is not installed"), "{}", r.stderr);

    // Outside a work tree, no git is needed: the files are a manifest.
    let plain = temp("git-none");
    std::fs::write(plain.join(FILE), contract_text(1, "It works.", "true")).unwrap();
    let r = run(&plain, &[("PATH", &only_sh)]).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stdout.contains("(manifest)"), "{}", r.stdout);
}

/// Unix only: a shared temp directory and symlinks planted in it. On Windows
/// each user's temp folder is their own.
#[cfg(unix)]
#[tokio::test]
async fn temp_files_cannot_be_planted() {
    use std::os::unix::fs::PermissionsExt;
    // Private, random and exclusive: nothing planted can be reused.
    let a = oss_verdict_cli::private_temp_dir("oss-verdict-index-").unwrap();
    let b = oss_verdict_cli::private_temp_dir("oss-verdict-index-").unwrap();
    assert_ne!(a.path(), b.path());
    for d in [&a, &b] {
        let mode = std::fs::metadata(d.path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "{}", d.path().display());
    }

    // With TMPDIR full of symlinks at the old predictable names, a git run
    // and the demo write nothing through them and leave nothing behind.
    let tmp = temp("tmpdir");
    std::fs::remove_dir(tmp.join(".oss-verdict")).unwrap();
    let victims = temp("victim");
    let victim = victims.join("victim.txt");
    std::fs::write(&victim, "untouched").unwrap();
    for n in 0..64 {
        for name in [
            format!("oss-verdict-index-{n}-0"),
            format!("oss-verdict-demo-{n}-0"),
        ] {
            std::os::unix::fs::symlink(&victim, tmp.join(name)).unwrap();
        }
    }
    let planted = std::fs::read_dir(&*tmp).unwrap().count();
    let repo = temp("planted-repo");
    std::fs::write(repo.join(FILE), contract_text(1, "It works.", "true")).unwrap();
    git_repo(&repo);
    let mut run = bin();
    run.args(["run", "--store", "memory", "--quiet"])
        .arg(&*repo)
        .env("TMPDIR", &*tmp);
    let r = ran(run).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    let mut demo = bin();
    demo.arg("demo").env("TMPDIR", &*tmp);
    let r = ran(demo).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "untouched");
    assert_eq!(
        std::fs::read_dir(&*tmp).unwrap().count(),
        planted,
        "left files behind"
    );
}

#[tokio::test]
async fn decision_ref_is_part_of_the_frozen_contract() {
    let dir = temp("decision-ref");
    let api = Api::memory();
    let cite = |d: &str| {
        contract_text(1, "It works.", "true").replace(
            "id = \"o1\"",
            &format!("id = \"o1\"\ndecision_ref = \"{d}\""),
        )
    };
    let load = |dir: &Path| Project::load(dir, "local");

    // It is frozen with the obligation and stored with it.
    std::fs::write(dir.join(FILE), cite("D-7")).unwrap();
    let stored = flow::freeze(&api, &load(&dir).unwrap()).await.unwrap();
    let obligations = serde_json::to_value(&stored.obligations).unwrap();
    assert_eq!(obligations[0]["id"], "o1");
    assert_eq!(obligations[0]["decision_ref"], "D-7");
    assert!(
        obligations[1].get("decision_ref").is_none(),
        "an obligation without one stores no key: {obligations}"
    );

    // Changing it, or dropping it, without a version bump is refused.
    for edit in [cite("D-8"), contract_text(1, "It works.", "true")] {
        std::fs::write(dir.join(FILE), edit).unwrap();
        let err = flow::freeze(&api, &load(&dir).unwrap()).await.unwrap_err();
        assert!(
            matches!(&err, Error::Usage(m) if m.contains("bump `version`")),
            "{err}"
        );
    }

    // An empty one is a usage error naming the obligation.
    for empty in ["", " "] {
        std::fs::write(dir.join(FILE), cite(empty)).unwrap();
        let err = load(&dir).unwrap_err();
        assert!(
            matches!(&err, Error::Usage(m) if m.contains("`o1`") && m.contains("decision_ref")),
            "{err}"
        );
        assert_eq!(err.exit_code(), 3);
    }
}

#[tokio::test]
async fn own_kinds_and_origins_are_frozen() {
    let dir = temp("own-kinds");
    let api = Api::memory();
    let named = |kind: &str, origin: &str| {
        contract_text(1, "It works.", "true").replace(
            "id = \"o1\"",
            &format!("id = \"o1\"\nkind = \"{kind}\"\norigin = \"{origin}\""),
        )
    };
    let load = |dir: &Path| Project::load(dir, "local").unwrap();

    std::fs::write(dir.join(FILE), named("security", "review_finding")).unwrap();
    let stored = flow::freeze(&api, &load(&dir)).await.unwrap();
    let o1 = &stored.obligations[0];
    assert_eq!(
        (&o1["kind"], &o1["origin"]),
        (&"security".into(), &"review_finding".into())
    );

    // They are part of the frozen contract: changing either needs a bump.
    for edit in [
        named("safety", "review_finding"),
        named("security", "signal"),
    ] {
        std::fs::write(dir.join(FILE), edit).unwrap();
        let err = flow::freeze(&api, &load(&dir)).await.unwrap_err();
        assert!(
            matches!(&err, Error::Usage(m) if m.contains("bump `version`")),
            "{err}"
        );
    }

    // And they never change the verdict: the run judges as usual.
    std::fs::write(dir.join(FILE), named("security", "review_finding")).unwrap();
    let r = flow::run(&api, &load(&dir), &opts("env-a", Source::Manifest))
        .await
        .unwrap();
    assert_eq!(r.decision, Decision::Accept);
}

#[tokio::test]
async fn bad_kind_or_origin_is_a_usage_error() {
    let dir = temp("bad-kinds");
    for (field, bad) in [
        ("kind", "Security"),
        ("kind", "data loss"),
        ("origin", "1st"),
    ] {
        let text = contract_text(1, "It works.", "true")
            .replace("id = \"o1\"", &format!("id = \"o1\"\n{field} = \"{bad}\""));
        std::fs::write(dir.join(FILE), text).unwrap();
        let err = Project::load(&dir, "local").unwrap_err();
        assert_eq!(err.exit_code(), 3, "{field}={bad:?}: {err}");
        let msg = err.to_string();
        assert!(
            msg.contains(&format!("{field} `{bad}` is not a valid name"))
                && msg.contains("lowercase ASCII letters"),
            "{field}={bad:?}: {msg}"
        );
    }
}
