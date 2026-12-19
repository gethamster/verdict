//! A check that declares `inputs` is not run again while they are unchanged,
//! against the in-process API.

mod common;

use common::*;
use oss_verdict_cli::api::Api;
use oss_verdict_cli::artifact::Source;
use oss_verdict_cli::contract::{Project, FILE};
use oss_verdict_cli::flow::{self, Would};
use oss_verdict_schema::verdict::Decision;
use oss_verdict_store::StoredEvidence;
use std::path::{Path, PathBuf};

/// A project with files `a/x`, `a/sub/z`, `ab/x`, `b/y` and `other`, whose
/// contract has check `alpha` with inputs `["a"]`, `beta` with inputs
/// `["b/y"]`, which passes only while the flag file exists, and `rest` with
/// none. Each check appends its id to a log. The flag and the log are
/// outside the judged files.
struct Three {
    dir: Dir,
    _outside: Dir,
    log: PathBuf,
    flag: PathBuf,
}

impl Three {
    fn new(tag: &str) -> Self {
        let (dir, outside) = (temp(tag), temp(&format!("{tag}-outside")));
        let (log, flag) = (outside.join("log"), outside.join("flag"));
        std::fs::write(&flag, "").unwrap();
        for path in ["a/x", "a/sub/z", "ab/x", "b/y", "other"] {
            write(&dir, path, "0");
        }
        let three = Self {
            dir,
            _outside: outside,
            log,
            flag,
        };
        three.contract(1);
        three
    }

    /// Write the contract as `version`.
    fn contract(&self, version: u32) -> Project {
        let (log, flag) = (sh_path(&self.log), sh_path(&self.flag));
        let beta = format!("echo beta >> {log}; test -e {flag}");
        let text = checks_text(&[
            ("alpha", &format!("echo alpha >> {log}")),
            ("beta", &beta),
            ("rest", &format!("echo rest >> {log}")),
        ])
        .replace("version = 1\n", &format!("version = {version}\n"))
        .replace(
            "id = \"alpha\"\nrun",
            "id = \"alpha\"\ninputs = [\"a\"]\nrun",
        )
        .replace(
            "id = \"beta\"\nrun",
            "id = \"beta\"\ninputs = [\"b/y\"]\nrun",
        );
        std::fs::write(self.dir.join(FILE), text).unwrap();
        Project::load(&self.dir, "local").unwrap()
    }

    /// Run with `opts`, and return the report with the checks that ran.
    async fn run(&self, api: &Api, opts: &flow::Options) -> (flow::Report, String) {
        std::fs::write(&self.log, "").unwrap();
        let p = Project::load(&self.dir, "local").unwrap();
        let report = flow::run(api, &p, opts).await.unwrap();
        (report, self.ran())
    }

    /// The checks the log names, sorted.
    fn ran(&self) -> String {
        let log = std::fs::read_to_string(&self.log).unwrap_or_default();
        let mut ran: Vec<&str> = log.split_whitespace().collect();
        ran.sort_unstable();
        ran.join(" ")
    }
}

fn write(dir: &Path, path: &str, text: &str) {
    let path = dir.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// The evidence the verdict weighed for `obligation`.
fn piece<'r>(r: &'r flow::Report, obligation: &str) -> &'r StoredEvidence {
    r.evidence
        .iter()
        .find(|e| e.evidence.obligation_id == obligation)
        .unwrap_or_else(|| panic!("no evidence for {obligation}"))
}

/// The verdict's limitation about checks that were not run, if it has one.
fn not_run(r: &flow::Report) -> Option<&str> {
    r.verdict
        .verdict
        .limitations
        .iter()
        .map(String::as_str)
        .find(|l| l.starts_with("these checks were not run"))
}

fn here() -> flow::Options {
    opts("env-a", Source::Manifest)
}

const ALL: &str = "alpha beta rest";

#[tokio::test]
async fn a_check_with_unchanged_inputs_is_not_run_and_the_records_say_so() {
    let t = Three::new("reuse");
    let api = Api::memory();
    let (first, ran) = t.run(&api, &here()).await;
    assert_eq!(ran, ALL);
    assert_eq!(not_run(&first), None);
    let (alpha, beta, rest) = (
        piece(&first, "alpha"),
        piece(&first, "beta"),
        piece(&first, "rest"),
    );
    let digest = |e: &StoredEvidence| e.evidence.observation["inputs_digest"].clone();
    assert!(digest(alpha).as_str().unwrap().starts_with("sha256:"));
    assert_ne!(digest(alpha), digest(beta));
    // A check without inputs has no inputs digest.
    assert!(rest.evidence.observation.get("inputs_digest").is_none());

    // A change outside the inputs: only the check without any runs. The
    // run still records evidence for every obligation, for the new files,
    // and its verdict weighs that evidence alone.
    write(&t.dir, "other", "1");
    let (second, ran) = t.run(&api, &here()).await;
    assert_eq!(ran, "rest");
    assert_eq!(
        (second.decision, second.settled),
        (Decision::Accept, true),
        "{:?}",
        second.notes
    );
    assert_ne!(second.artifact.digest(), first.artifact.digest());
    assert_eq!(second.evidence.len(), 3);
    for (id, was) in [("alpha", alpha), ("beta", beta)] {
        let now = piece(&second, id);
        assert!(now.id > rest.id, "{id}: new evidence");
        assert_eq!(now.evidence.artifact_digest, second.artifact.digest());
        assert_eq!(
            now.evidence.attempt_id,
            piece(&second, "rest").evidence.attempt_id
        );
        let o = &now.evidence.observation;
        assert_eq!(o["reused_from"], was.id, "{id}");
        assert_eq!(o["result"], "pass", "{id}");
        assert_eq!(o["inputs_digest"], digest(was), "{id}");
        // The time the check took when it ran, for the next run's order.
        assert_eq!(o["duration_ms"], was.evidence.observation["duration_ms"]);
        assert!(
            now.evidence.limitations[0].contains(&format!("evidence #{}", was.id)),
            "{:?}",
            now.evidence.limitations
        );
    }
    let o = &piece(&second, "rest").evidence.observation;
    assert!(o.get("reused_from").is_none(), "{o}");
    let limitation = not_run(&second).expect("a limitation names the checks not run");
    assert!(
        limitation.contains(&format!("`alpha` (evidence #{})", alpha.id))
            && limitation.contains(&format!("`beta` (evidence #{})", beta.id))
            && !limitation.contains("rest")
            && limitation.contains("declared by the contract, not observed"),
        "{limitation}"
    );
    let shown = oss_verdict_cli::render::markdown(&second);
    assert!(
        shown.contains(&format!("not run: reuses #{}", alpha.id)),
        "{shown}"
    );

    // A folder is not a prefix of names.
    write(&t.dir, "ab/x", "1");
    let (third, ran) = t.run(&api, &here()).await;
    assert_eq!(ran, "rest");
    // Evidence reused again still names the evidence of the run that ran
    // the check.
    assert_eq!(
        piece(&third, "alpha").evidence.observation["reused_from"],
        alpha.id
    );

    // A file under an input changed, added or deleted: its check runs.
    write(&t.dir, "a/sub/z", "1");
    assert_eq!(t.run(&api, &here()).await.1, "alpha rest");
    write(&t.dir, "a/new", "n");
    assert_eq!(t.run(&api, &here()).await.1, "alpha rest");
    std::fs::remove_file(t.dir.join("a/sub/z")).unwrap();
    let (r, ran) = t.run(&api, &here()).await;
    assert_eq!(ran, "alpha rest");
    let o = &piece(&r, "alpha").evidence.observation;
    assert!(o.get("reused_from").is_none(), "{o}");
    assert!(not_run(&r).unwrap().contains("`beta`"));
}

#[tokio::test]
async fn a_fail_is_never_reused_nor_a_pass_before_it() {
    let t = Three::new("reuse-fail");
    let api = Api::memory();
    assert_eq!(t.run(&api, &here()).await.1, ALL);

    // `beta` fails for the same inputs it passed for.
    std::fs::remove_file(&t.flag).unwrap();
    write(&t.dir, "other", "1");
    let no_reuse = flow::Options {
        reuse: false,
        ..here()
    };
    let (r, ran) = t.run(&api, &no_reuse).await;
    assert_eq!((r.decision, ran.as_str()), (Decision::Reject, ALL));
    assert_eq!(not_run(&r), None);
    // Its newest evidence is the fail: it runs, and fails, again.
    write(&t.dir, "other", "2");
    let (r, ran) = t.run(&api, &here()).await;
    assert_eq!((r.decision, ran.as_str()), (Decision::Reject, "beta rest"));
    // Once it passes again, that pass is reused.
    std::fs::write(&t.flag, "").unwrap();
    write(&t.dir, "other", "3");
    let (r, ran) = t.run(&api, &here()).await;
    assert_eq!((r.decision, ran.as_str()), (Decision::Accept, "beta rest"));
    write(&t.dir, "other", "4");
    assert_eq!(t.run(&api, &here()).await.1, "rest");
}

#[tokio::test]
async fn nothing_is_reused_across_environments_versions_or_when_told_not_to() {
    let t = Three::new("reuse-not");
    let api = Api::memory();
    assert_eq!(t.run(&api, &here()).await.1, ALL);

    // The same files in another environment.
    let elsewhere = opts("env-b", Source::Manifest);
    assert_eq!(t.run(&api, &elsewhere).await.1, ALL);
    // A redo runs every check.
    let redo = flow::Options {
        redo: Some("again".into()),
        ..here()
    };
    let (r, ran) = t.run(&api, &redo).await;
    assert_eq!(ran, ALL);
    assert_eq!(not_run(&r), None);
    // So does a run told not to reuse.
    write(&t.dir, "other", "1");
    let no_reuse = flow::Options {
        reuse: false,
        ..here()
    };
    let (r, ran) = t.run(&api, &no_reuse).await;
    assert_eq!(ran, ALL);
    // It still records what its checks depend on, for later runs.
    assert!(piece(&r, "alpha").evidence.observation["inputs_digest"].is_string());
    // Another version of the contract has no evidence yet.
    t.contract(2);
    write(&t.dir, "other", "2");
    assert_eq!(t.run(&api, &here()).await.1, ALL);
    write(&t.dir, "other", "3");
    assert_eq!(t.run(&api, &here()).await.1, "rest");
}

#[tokio::test]
async fn a_pass_another_caller_recorded_is_not_reused() {
    let t = Three::new("reuse-foreign");
    let api = Api::memory();
    let (first, _) = t.run(&api, &here()).await;
    let alpha = piece(&first, "alpha");
    // The same pass for the same inputs, recorded later by someone else:
    // the newest evidence for `alpha` is no longer this runner's.
    let attempt = serde_json::json!({
        "id": "att-foreign", "thread_id": "t", "contract_id": first.contract.id,
        "tenant_id": "local", "project_id": "p", "principal_issuer": "x",
        "principal_subject": "x", "environment_id": "env-a",
    });
    let _ = api.post("/v1/attempts", &attempt, "test").await.unwrap();
    let evidence = serde_json::json!({
        "contract_id": first.contract.id, "obligation_id": "alpha",
        "attempt_id": "att-foreign", "artifact_digest": first.artifact.digest(),
        "environment_id": "env-a", "procedure_id": "alpha",
        "procedure_version": alpha.evidence.procedure_version, "tenant_id": "local",
        "principal_issuer": "x", "principal_subject": "x",
        "observation": alpha.evidence.observation,
        "collection_status": "complete", "artifact_match": true,
    });
    let _ = api.post("/v1/evidence", &evidence, "test").await.unwrap();
    write(&t.dir, "other", "1");
    assert_eq!(t.run(&api, &here()).await.1, "alpha rest");
}

#[tokio::test]
async fn when_every_check_is_reused_none_runs_and_a_verdict_is_recorded() {
    let dir = temp("reuse-all");
    let outside = temp("reuse-all-outside");
    let log = outside.join("log");
    write(&dir, "src/s", "0");
    write(&dir, "docs/d", "0");
    write(&dir, "notes", "0");
    let run = |id: &str| format!("echo {id} >> {}", sh_path(&log));
    let text = checks_text(&[("one", &run("one")), ("two", &run("two"))])
        .replace("id = \"one\"\nrun", "id = \"one\"\ninputs = [\"src\"]\nrun")
        .replace(
            "id = \"two\"\nrun",
            "id = \"two\"\ninputs = [\"docs/\"]\nrun",
        );
    std::fs::write(dir.join(FILE), text).unwrap();
    let p = Project::load(&dir, "local").unwrap();
    let api = Api::memory();
    let first = flow::run(&api, &p, &here()).await.unwrap();
    assert_eq!(first.decision, Decision::Accept);
    std::fs::write(&log, "").unwrap();
    write(&dir, "notes", "1");
    let second = flow::run(&api, &p, &here()).await.unwrap();
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "", "a check ran");
    assert_eq!(
        (second.decision, second.settled, second.exit_code()),
        (Decision::Accept, true, 0)
    );
    assert_ne!(second.verdict.id, first.verdict.id);
    assert!(second
        .evidence
        .iter()
        .all(|e| e.evidence.observation["reused_from"].is_i64()));
    // Nothing ran at once, so the verdict does not say checks did.
    assert!(
        !second
            .verdict
            .verdict
            .limitations
            .iter()
            .any(|l| l.contains("at a time")),
        "{:?}",
        second.verdict.verdict.limitations
    );
}

/// What a run in env-a would do with each check of the project in `dir`, as
/// `id word, …`, or why it would refuse.
async fn would(api: &Api, dir: &Path) -> Result<String, String> {
    let p = Project::load(dir, "local").unwrap();
    let artifact = flow::digest(&p, Source::Manifest, None, None)
        .await
        .unwrap();
    let checks = flow::would_run(api, &p, &artifact, "env-a")
        .await
        .unwrap()?;
    let words: Vec<String> = checks
        .iter()
        .map(|(id, would)| format!("{id} {}", would.as_str()))
        .collect();
    Ok(words.join(", "))
}

#[tokio::test]
async fn would_run_says_what_a_run_would_do_and_records_nothing() {
    let t = Three::new("reuse-would");
    let api = Api::memory();
    let p = Project::load(&t.dir, "local").unwrap();
    let would = |api| would(api, &t.dir);
    // Not frozen: a run would refuse, so no check is listed.
    let why = would(&api).await.unwrap_err();
    assert!(why.contains("is not frozen"), "{why}");
    flow::freeze(&api, &p).await.unwrap();
    assert_eq!(would(&api).await.unwrap(), "alpha run, beta run, rest run");
    assert_eq!(t.ran(), "", "a check ran");

    let kept = kept("env-a", Source::Manifest);
    assert_eq!(t.run(&api, &kept).await.1, ALL);
    assert_eq!(
        would(&api).await.unwrap(),
        "alpha judged, beta judged, rest judged"
    );
    write(&t.dir, "other", "1");
    assert_eq!(
        would(&api).await.unwrap(),
        "alpha reuse, beta reuse, rest run"
    );
    write(&t.dir, "a/x", "1");
    assert_eq!(
        would(&api).await.unwrap(),
        "alpha run, beta reuse, rest run"
    );
    // In another environment nothing is recorded to reuse.
    let artifact = flow::digest(&p, Source::Manifest, None, None)
        .await
        .unwrap();
    let elsewhere = flow::would_run(&api, &p, &artifact, "env-b").await.unwrap();
    assert!(elsewhere.unwrap().iter().all(|(_, w)| *w == Would::Run));
    // Asking recorded nothing.
    let evidence = get(&api, &format!("/v1/evidence?tenant=local&contract={}", 1))
        .await
        .unwrap();
    assert_eq!(evidence.as_array().unwrap().len(), 3);

    // A contract edited after the freeze: a run would refuse.
    t.contract(1);
    let text = std::fs::read_to_string(t.dir.join(FILE)).unwrap();
    std::fs::write(t.dir.join(FILE), text.replace("[\"a\"]", "[\"a\", \"b\"]")).unwrap();
    let why = would(&api).await.unwrap_err();
    assert!(why.contains("differs from the frozen"), "{why}");
}

#[tokio::test]
async fn a_check_whose_inputs_name_no_file_always_runs_and_the_verdict_names_them() {
    let dir = temp("reuse-empty");
    let outside = temp("reuse-empty-outside");
    let log = outside.join("log");
    write(&dir, "src/s", "0");
    write(&dir, "notes", "0");
    let run = |id: &str| format!("echo {id} >> {}", sh_path(&log));
    // `yet` names nothing at all; `part` names one folder that exists and
    // one misspelled.
    let text = checks_text(&[("yet", &run("yet")), ("part", &run("part"))])
        .replace(
            "id = \"yet\"\nrun",
            "id = \"yet\"\ninputs = [\"not/here/yet\"]\nrun",
        )
        .replace(
            "id = \"part\"\nrun",
            "id = \"part\"\ninputs = [\"src\", \"scr\"]\nrun",
        );
    std::fs::write(dir.join(FILE), text).unwrap();
    let p = Project::load(&dir, "local").unwrap();
    let api = Api::memory();
    let ran = || {
        let ran = std::fs::read_to_string(&log).unwrap_or_default();
        std::fs::write(&log, "").unwrap();
        ran.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let empty = |r: &flow::Report| {
        r.verdict
            .verdict
            .limitations
            .iter()
            .find(|l| l.starts_with("these inputs, declared by the contract, name no file"))
            .cloned()
            .expect("a limitation names the inputs that cover nothing")
    };
    let first = flow::run(&api, &p, &here()).await.unwrap();
    assert_eq!(
        (first.decision, ran().as_str()),
        (Decision::Accept, "yet part")
    );
    let named = empty(&first);
    assert!(
        named.contains("`not/here/yet` (check `yet`)")
            && named.contains("`scr` (check `part`)")
            && !named.contains("`src`"),
        "{named}"
    );

    // A change outside every input: `part` is reused, and `yet`, whose pass
    // would otherwise be reused whatever changed, runs. `show --checks`
    // says the same beforehand.
    write(&dir, "notes", "1");
    assert_eq!(would(&api, &dir).await.unwrap(), "yet run, part reuse");
    let second = flow::run(&api, &p, &here()).await.unwrap();
    assert_eq!((second.decision, ran().as_str()), (Decision::Accept, "yet"));
    // The inputs are named again, though one of their checks was reused.
    assert_eq!(empty(&second), named);
    assert!(not_run(&second).unwrap().contains("`part`"));
    assert!(!not_run(&second).unwrap().contains("`yet`"));

    // Once something is there, the input counts like any other.
    write(&dir, "not/here/yet/f", "0");
    let third = flow::run(&api, &p, &here()).await.unwrap();
    assert_eq!(ran(), "yet");
    assert!(!empty(&third).contains("not/here/yet"), "{}", empty(&third));
    write(&dir, "notes", "2");
    flow::run(&api, &p, &here()).await.unwrap();
    assert_eq!(ran(), "");
}

#[tokio::test]
async fn no_reuse_requires_redo_only_when_revising_and_before_any_check() {
    use sha2::{Digest, Sha256};
    let mock = |caller: &str| format!("ovt_{}", hex::encode(Sha256::digest(caller.as_bytes())));
    let test_id = |caller: &str, redo: bool| {
        let mut ops = flow::RUN_NEEDS.to_vec();
        ops.push("contract:freeze");
        if redo {
            ops.push("verdict:redo");
        }
        serde_json::json!({
            "caller_id": caller, "tenant_id": "local",
            "token_sha256": hex::encode(Sha256::digest(mock(caller))),
            "allowed_operations": ops
        })
    };
    let grants = serde_json::json!([test_id("writer", false), test_id("reviewer", true)]);
    let server = serve(oss_verdict_server::app_with_credentials(
        std::sync::Arc::new(oss_verdict_store::MemStore::new()),
        None,
        None,
        oss_verdict_server::auth::Credentials::parse(&grants.to_string()).unwrap(),
    ))
    .await;
    let t = Three::new("new-evidence");
    let other = ".verdict/changes/other/contract.toml";
    let text = std::fs::read_to_string(t.dir.join(FILE)).unwrap();
    let mut check = text
        .lines()
        .filter(|line| !line.starts_with("thread"))
        .collect::<Vec<_>>()
        .join("\n");
    check.insert_str(0, "thread = \"another\"\n");
    write(&t.dir, other, &check);
    let call = |who: &str, args: &[&str]| {
        let mut cmd = bin();
        cmd.args(args)
            .arg("--server")
            .arg(&server)
            .current_dir(&*t.dir)
            .env("OSS_VERDICT_TOKEN", mock(who));
        ran(cmd)
    };
    let r = call("writer", &["freeze", "--all"]).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = call("writer", &["run", "--no-reuse", "--contract", other]).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(t.ran(), "alpha beta rest");
    let args = ["run", "--no-reuse", "--all"];
    let refused = call("writer", &args).await;
    assert_eq!(refused.code, 3, "{}", refused.stderr);
    assert!(
        refused.stderr.contains("verdict:redo"),
        "{}",
        refused.stderr
    );
    assert_eq!(t.ran(), "alpha beta rest");
    let r = call("reviewer", &args).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(t.ran(), "alpha alpha alpha beta beta beta rest rest rest");
}
