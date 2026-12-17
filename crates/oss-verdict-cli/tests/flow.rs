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
async fn delivery_run_records_change_evidence() {
    let dir = temp("change-evidence");
    let p = project(&dir, 1, "It works.", "printf 'failure details\\n'; exit 1");
    let api = Api::memory();
    let mut options = opts("env-a", Source::Manifest);
    options.change = Some(oss_verdict_server::runs::RunChange {
        project: "studio-project".into(),
        thread: "thread".into(),
        repository: "repo".into(),
        head: "head".into(),
    });
    let run = flow::run(&api, &p, &options).await.unwrap();
    assert_eq!(run.decision, Decision::Reject);
    let reports = get(
        &api,
        "/v1/change-verdicts/local/studio-project/thread/repo/head",
    )
    .await
    .unwrap();
    assert_eq!(
        reports[0]["contract"]["digest"],
        run.contract.contract.digest
    );
    assert_eq!(reports[0]["verdict"]["decision"], "reject");
    assert_eq!(reports[0]["evidence"][0]["observation"]["exit_code"], 1);
    assert!(reports[0]["evidence"][0]["observation"]["output_tail"]
        .as_str()
        .unwrap()
        .contains("failure details"));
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

#[tokio::test]
async fn a_check_that_could_not_run_stops_the_others() {
    // `sleeper`, named first, beats into a file outside the files from a
    // background loop; `broken` exits 127 once it beats. The run stops at
    // once, records nothing, and the loop dies with its check.
    let beats = temp("cnr-beats");
    let beat = |name: &str| sh_path(&beats.join(name));
    let sleeper = |file: &str| format!("(while :; do echo >> {file}; sleep 0.2; done) & sleep 30");
    let size = |name: &str| std::fs::metadata(beats.join(name)).map_or(0, |m| m.len());
    let dir = temp("cnr-stops");
    std::fs::write(
        dir.join(FILE),
        parallel_text(&[
            ("sleeper", &sleeper(&beat("together"))),
            (
                "broken",
                &format!(
                    "until [ -s {} ]; do sleep 0.1; done; exit 127",
                    beat("together")
                ),
            ),
        ]),
    )
    .unwrap();
    let p = Project::load(&dir, "local").unwrap();
    let api = Api::memory();
    flow::freeze(&api, &p).await.unwrap();
    let two = flow::Options {
        jobs: 2.try_into().unwrap(),
        ..kept("env-a", Source::Manifest)
    };
    let started = std::time::Instant::now();
    let err = flow::run(&api, &p, &two).await.unwrap_err();
    assert!(started.elapsed().as_secs() < 20, "{err}");
    let msg = err.to_string();
    assert!(
        msg.contains("could not run `broken`")
            && msg.contains("the other checks were stopped")
            && !msg.contains("`sleeper`"),
        "{msg}"
    );
    assert_eq!(evidence_count(&api, 1).await, 0, "evidence was recorded");
    // A write already under way may still land; then the beats stop.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let before = size("together");
    assert!(before > 0);
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert_eq!(size("together"), before, "the other check lived on");

    // One at a time, with the broken check first, the other never starts.
    std::fs::write(
        dir.join(FILE),
        checks_text(&[
            ("broken", "exit 127"),
            ("sleeper", &sleeper(&beat("alone"))),
        ])
        .replace("version = 1", "version = 2"),
    )
    .unwrap();
    let p = Project::load(&dir, "local").unwrap();
    flow::freeze(&api, &p).await.unwrap();
    let one = flow::Options {
        jobs: 1.try_into().unwrap(),
        ..two
    };
    let err = flow::run(&api, &p, &one).await.unwrap_err();
    assert!(err.to_string().contains("could not run `broken`"), "{err}");
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(size("alone"), 0, "a check started after one could not run");
}

/// Each obligation the verdict judged: its id, state and how much evidence
/// it weighed.
fn states(r: &flow::Report) -> Vec<(String, ObligationState, usize)> {
    r.judged
        .iter()
        .map(|j| (j.obligation.id.clone(), j.state, j.evidence_ids.len()))
        .collect()
}

/// The limitations of `r` that say its run stopped early.
fn stopped_early(r: &flow::Report) -> Vec<&str> {
    r.verdict
        .verdict
        .limitations
        .iter()
        .map(String::as_str)
        .filter(|l| l.contains("stopped early"))
        .collect()
}

#[tokio::test]
async fn fail_fast_stops_at_a_mandatory_fail_and_rejects() {
    use ObligationState::{Contradicted, Supported, Unknown};
    let row = |id: &str, state: ObligationState, n: usize| (id.to_owned(), state, n);
    // `slow`, named first, beats into a file outside the files from a
    // background loop. `opt` fails behind an optional obligation, which does
    // not stop the run; `bad` fails behind a mandatory one after both. With
    // fail-fast the run rejects at once: `slow` dies with its loop, and its
    // obligation is unknown, with no evidence and a limitation naming it.
    let scratch = temp("ff-scratch");
    let size = || std::fs::metadata(scratch.join("beat")).map_or(0, |m| m.len());
    let (beat, opt_ran) = (
        sh_path(&scratch.join("beat")),
        sh_path(&scratch.join("opt")),
    );
    let dir = temp("ff-stops");
    std::fs::write(
        dir.join(FILE),
        parallel_text(&[
            (
                "slow",
                &format!("(while :; do echo >> {beat}; sleep 0.2; done) & sleep 30"),
            ),
            ("opt", &format!("touch {opt_ran}; exit 1")),
            (
                "bad",
                &format!(
                    "until [ -s {beat} ] && [ -e {opt_ran} ]; do sleep 0.1; done; sleep 0.3; \
                     exit 1"
                ),
            ),
        ])
        .replace("check = \"opt\"\n", "check = \"opt\"\nmandatory = false\n"),
    )
    .unwrap();
    let p = Project::load(&dir, "local").unwrap();
    let fail_fast = flow::Options {
        jobs: 3.try_into().unwrap(),
        fail_fast: true,
        ..opts("env-a", Source::Manifest)
    };
    let started = std::time::Instant::now();
    let r = flow::run(&Api::memory(), &p, &fail_fast).await.unwrap();
    assert!(started.elapsed().as_secs() < 20, "it waited for `slow`");
    assert_eq!(
        (r.decision, r.settled, r.exit_code()),
        (Decision::Reject, true, 1)
    );
    assert_eq!(
        states(&r),
        [
            row("slow", Unknown, 0),
            row("opt", Contradicted, 1),
            row("bad", Contradicted, 1)
        ]
    );
    let checks: Vec<_> = r
        .evidence
        .iter()
        .map(|e| e.evidence.procedure_id.as_deref())
        .collect();
    assert_eq!(checks, [Some("opt"), Some("bad")]);
    let said = stopped_early(&r);
    assert!(
        said.len() == 1 && said[0].contains("`slow`") && !said[0].contains("`opt`"),
        "{said:?}"
    );
    assert!(render::markdown(&r).contains(&format!("Limitation: {}", said[0])));
    // A write already under way may still land; then the beats stop.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let before = size();
    assert!(before > 0);
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert_eq!(size(), before, "`slow` lived on");

    // One at a time, the checks after `bad` never start. Without fail-fast
    // they do, and nothing says the run stopped early.
    let later = scratch.join("later");
    std::fs::write(
        dir.join(FILE),
        checks_text(&[
            ("first", "true"),
            ("bad", "exit 1"),
            ("later", &format!("touch {}", sh_path(&later))),
        ]),
    )
    .unwrap();
    let p = Project::load(&dir, "local").unwrap();
    let one = flow::Options {
        jobs: 1.try_into().unwrap(),
        ..fail_fast
    };
    let r = flow::run(&Api::memory(), &p, &one).await.unwrap();
    assert_eq!(r.decision, Decision::Reject);
    assert!(!later.exists(), "a check started after `bad` failed");
    assert_eq!(
        states(&r),
        [
            row("first", Supported, 1),
            row("bad", Contradicted, 1),
            row("later", Unknown, 0)
        ]
    );
    let said = stopped_early(&r);
    assert!(
        said.len() == 1 && said[0].contains("`later`") && !said[0].contains("`first`"),
        "{said:?}"
    );
    let all = flow::Options {
        fail_fast: false,
        ..one.clone()
    };
    let r = flow::run(&Api::memory(), &p, &all).await.unwrap();
    assert!(later.exists());
    assert_eq!(states(&r)[2], row("later", Supported, 1));
    assert!(stopped_early(&r).is_empty());

    // With `bad` last nothing is left to stop, so fail-fast changes nothing.
    std::fs::write(
        dir.join(FILE),
        checks_text(&[("first", "true"), ("bad", "exit 1")]),
    )
    .unwrap();
    let p = Project::load(&dir, "local").unwrap();
    let mut seen = Vec::new();
    for o in [&all, &one] {
        let r = flow::run(&Api::memory(), &p, o).await.unwrap();
        seen.push((r.decision, states(&r), r.verdict.verdict.limitations));
    }
    assert_eq!(seen[0], seen[1]);
    assert!(seen[1].2.is_empty(), "{:?}", seen[1].2);
}

#[tokio::test]
async fn how_many_checks_ran_at_once_is_recorded() {
    // The jobs, but no more than the checks: on the evidence and, above one,
    // as one limitation of the verdict. A contract without `parallel = true`
    // ran one at a time, whatever the jobs.
    let checks = [("a", "true"), ("b", "true"), ("c", "true")];
    let three = temp("jobs-recorded");
    std::fs::write(three.join(FILE), parallel_text(&checks)).unwrap();
    let three = Project::load(&three, "local").unwrap();
    let serial = temp("jobs-recorded-serial");
    std::fs::write(serial.join(FILE), checks_text(&checks)).unwrap();
    let serial = Project::load(&serial, "local").unwrap();
    let one = temp("jobs-recorded-one");
    let one = project(&one, 1, "It works.", "true");
    for (p, jobs, want) in [
        (&three, 1, 1),
        (&three, 2, 2),
        (&three, 8, 3),
        (&serial, 8, 1),
        (&one, 8, 1),
    ] {
        let o = flow::Options {
            jobs: jobs.try_into().unwrap(),
            ..opts("env-a", Source::Manifest)
        };
        let r = flow::run(&Api::memory(), p, &o).await.unwrap();
        assert_eq!(r.decision, Decision::Accept, "--jobs {jobs}");
        assert!(!r.evidence.is_empty());
        for e in &r.evidence {
            assert_eq!(e.evidence.observation["jobs"], want, "--jobs {jobs}");
        }
        let limits = &r.verdict.verdict.limitations;
        if want == 1 {
            assert!(limits.is_empty(), "--jobs {jobs}: {limits:?}");
        } else {
            assert_eq!(
                limits,
                &[format!(
                    "the checks ran up to {want} at a time, so one that shares files or other \
                     state with another could decide differently when run alone"
                )],
                "--jobs {jobs}"
            );
        }
    }
}

#[tokio::test]
async fn checks_run_together_up_to_jobs_and_are_recorded_in_order() {
    // Each check counts the checks running as it starts, in a folder outside
    // the files. `a`, named first, ends last.
    let scratch = temp("jobs-seen");
    let (running, seen) = (scratch.join("running"), scratch.join("seen"));
    std::fs::create_dir(&running).unwrap();
    let check = |id: &str, secs: &str| {
        let (r, s) = (sh_path(&running), sh_path(&seen));
        format!("touch {r}/{id}; ls {r} | wc -l >> {s}; sleep {secs}; rm {r}/{id}")
    };
    let checks = [
        ("a", &*check("a", "1.5")),
        ("b", &*check("b", "1")),
        ("c", &*check("c", "1")),
    ];
    let dir = temp("jobs");
    std::fs::write(dir.join(FILE), parallel_text(&checks)).unwrap();
    let p = Project::load(&dir, "local").unwrap();
    // The same checks without `parallel = true` run one at a time, whatever
    // the jobs.
    let dir = temp("jobs-serial");
    std::fs::write(dir.join(FILE), checks_text(&checks)).unwrap();
    let serial = Project::load(&dir, "local").unwrap();
    let mut records = Vec::new();
    for (p, jobs, want) in [(&p, 1, 1), (&p, 2, 2), (&p, 3, 3), (&serial, 3, 1)] {
        std::fs::write(&seen, "").unwrap();
        let o = flow::Options {
            jobs: jobs.try_into().unwrap(),
            jobs_given: true,
            ..opts("env-a", Source::Manifest)
        };
        let r = flow::run(&Api::memory(), p, &o).await.unwrap();
        assert_eq!(r.decision, Decision::Accept, "--jobs {jobs}");
        let counts = std::fs::read_to_string(&seen).unwrap();
        let most = counts.split_whitespace().map(|n| n.parse().unwrap()).max();
        assert_eq!(
            most,
            Some(want),
            "--jobs {jobs}: most at once, of {counts:?}"
        );
        // The evidence follows the contract, not the order the checks ended.
        let order: Vec<String> = r
            .evidence
            .iter()
            .map(|e| e.evidence.obligation_id.clone())
            .collect();
        assert_eq!(order, ["a", "b", "c"], "--jobs {jobs}");
        let states: Vec<_> = r.judged.iter().map(|j| j.state).collect();
        records.push((order, states));
    }
    assert!(records.windows(2).all(|w| w[0] == w[1]), "{records:?}");
}

#[tokio::test]
async fn checks_that_may_run_at_once_start_longest_first_by_their_last_record() {
    // Each check appends its id to a file outside the files as it starts.
    let scratch = temp("longest-seen");
    let seen = scratch.join("seen");
    let run = |id: &str| format!("echo {id} >> {}", sh_path(&seen));
    let checks = [("a", &*run("a")), ("b", &*run("b")), ("c", &*run("c"))];
    let dir = temp("longest");
    std::fs::write(dir.join(FILE), parallel_text(&checks)).unwrap();
    let parallel = Project::load(&dir, "local").unwrap();
    let dir = temp("longest-serial");
    std::fs::write(dir.join(FILE), checks_text(&checks)).unwrap();
    let serial = Project::load(&dir, "local").unwrap();
    for (p, want) in [(&parallel, "c b a"), (&serial, "a b c")] {
        let api = Api::memory();
        let started = |env: &'static str| {
            let api = &api;
            let seen = &seen;
            async move {
                std::fs::write(seen, "").unwrap();
                // One at a time, so the file holds the order they started in.
                let o = flow::Options {
                    jobs: 1.try_into().unwrap(),
                    jobs_given: true,
                    ..opts(env, Source::Manifest)
                };
                let r = flow::run(api, p, &o).await.unwrap();
                assert_eq!(r.decision, Decision::Accept, "{env}");
                // The evidence follows the contract, whatever started first.
                let order: Vec<&str> = r
                    .evidence
                    .iter()
                    .map(|e| e.evidence.obligation_id.as_str())
                    .collect();
                assert_eq!(order, ["a", "b", "c"], "{env}");
                let seen = std::fs::read_to_string(seen).unwrap();
                (r, seen.split_whitespace().collect::<Vec<_>>().join(" "))
            }
        };
        // Nothing recorded yet: the contract's order.
        let (first, order) = started("env-a").await;
        assert_eq!(order, "a b c");
        // Later records, from another environment, say `c` took longest and
        // `b` longer than `a` did in env-a.
        let attempt = serde_json::json!({
            "id": "att-slow", "thread_id": "t", "contract_id": first.contract.id,
            "tenant_id": "local", "project_id": "p", "principal_issuer": "x",
            "principal_subject": "x", "environment_id": "env-b",
        });
        let _ = api.post("/v1/attempts", &attempt, "test").await.unwrap();
        for (id, ms) in [("c", 900_000), ("b", 600_000)] {
            let evidence = serde_json::json!({
                "contract_id": first.contract.id, "obligation_id": id,
                "attempt_id": "att-slow", "artifact_digest": first.artifact.digest(),
                "environment_id": "env-b", "procedure_id": id, "tenant_id": "local",
                "principal_issuer": "x", "principal_subject": "x",
                "observation": {"result": "pass", "duration_ms": ms},
                "collection_status": "complete", "artifact_match": true,
            });
            let _ = api.post("/v1/evidence", &evidence, "test").await.unwrap();
        }
        // Only a contract whose checks may run at once reorders them.
        let (_, order) = started("env-c").await;
        assert_eq!(order, want);
    }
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
async fn a_run_weighs_only_its_own_evidence() {
    let dir = temp("own-evidence");
    let p = project(&dir, 1, "It works.", "true");
    let api = Api::memory();
    let before = flow::run(&api, &p, &opts("env-a", Source::Manifest))
        .await
        .unwrap();
    // What a run that stopped part way would have left: a fail for the same
    // files in env-b, with no verdict.
    foreign_evidence(&api, before.contract.id, before.artifact.digest()).await;
    let count = evidence_count(&api, before.contract.id).await;
    let r = flow::run(&api, &p, &kept("env-b", Source::Manifest))
        .await
        .unwrap();
    assert_eq!(
        (r.decision, r.settled, r.exit_code()),
        (Decision::Accept, true, 0),
        "{:?}",
        r.notes
    );
    // One piece per obligation, all from this run's attempt; the fail stays
    // stored, uncited.
    let attempts: std::collections::BTreeSet<&str> = r
        .evidence
        .iter()
        .map(|e| e.evidence.attempt_id.as_str())
        .collect();
    assert_eq!(attempts.len(), 1, "{attempts:?}");
    assert!(!attempts.contains("att-foreign"));
    assert!(r.judged.iter().all(|j| j.evidence_ids.len() == 1));
    assert_eq!(
        evidence_count(&api, before.contract.id).await,
        count + r.judged.len()
    );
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
        let shown = flow::show(&api, &p, Source::Manifest, None, None, env)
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
    assert!(flow::show(&api, &p, Source::Manifest, None, None, "env-c")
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
    let shown = flow::show(&api, &p, Source::Manifest, None, None, "env-a")
        .await
        .unwrap()
        .unwrap();
    foreign_evidence(&api, shown.contract.id, shown.artifact.digest()).await;
    let r = flow::show(&api, &p, Source::Manifest, None, None, "env-a")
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
    let shown = flow::show(&api, &local, Source::Manifest, None, None, "env-a")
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
    a.digest().to_owned()
}

/// The digest of commit `rev` of the repository at `dir`, as `show --commit`
/// takes it: the commit as a fresh checkout on this machine writes it.
fn exported(dir: &Path, rev: &str) -> String {
    let tree = artifact::commit_tree(dir, rev).unwrap();
    artifact::at_commit(dir, &tree, rev)
        .unwrap()
        .digest()
        .to_owned()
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
    set_time(
        &dir.join("answer.txt"),
        std::time::SystemTime::now() - std::time::Duration::from_secs(3600),
    );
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
async fn a_clean_checkout_is_its_commit_as_this_machine_writes_it() {
    // The digest of a clean checkout is the one `show --commit` takes of its
    // commit, in the work tree and in a bare clone: an executable, a link
    // (where there are links), and a tracked file that matches .gitignore.
    let dir = temp("clean");
    // An empty folder is an entry; git keeps none.
    std::fs::remove_dir(dir.join(".oss-verdict")).unwrap();
    script(&dir.join("run.sh"), "#!/bin/sh\n");
    #[cfg(unix)]
    std::os::unix::fs::symlink("run.sh", dir.join("link")).unwrap();
    std::fs::write(dir.join("kept.log"), "k\n").unwrap();
    says_yes(&dir);
    std::fs::write(dir.join(".gitignore"), "*.log\n").unwrap();
    git(&dir, &["add", ".gitignore"]);
    git(&dir, &["commit", "-q", "-m", "ignore"]);
    let clean = digest(&dir);
    assert_eq!(exported(&dir, "HEAD"), clean);
    let parent = temp("clean-bare");
    let bare = parent.join("bare.git");
    git(
        &dir,
        &["clone", "-q", "--bare", ".", bare.to_str().unwrap()],
    );
    assert_eq!(exported(&bare, "HEAD"), clean);
}

/// The digest of a fresh clone of `dir` checked out at `commit`.
fn cloned_at(dir: &Path, commit: &str) -> String {
    let parent = temp("cloned");
    let clone = parent.join("co");
    git(
        dir,
        &["clone", "-q", "--no-local", ".", clone.to_str().unwrap()],
    );
    git(
        &clone,
        &["-c", "core.ignoreCase=false", "checkout", "-q", commit],
    );
    artifact::digest(&clone, Source::Auto)
        .unwrap()
        .digest()
        .to_owned()
}

#[tokio::test]
async fn show_commit_takes_the_commit_as_a_fresh_clone_does() {
    // The repository's own config (a smudge filter, core.autocrlf) plays no
    // part, and runs nothing: a fresh clone does not have it.
    let dir = temp("export-config");
    std::fs::write(dir.join(".gitattributes"), "*.txt filter=own\n").unwrap();
    says_yes(&dir);
    let marks = temp("export-config-marks");
    let program = marks.join("smudge.sh");
    let mark = sh_path(&marks.join("ran"));
    script(&program, &format!("#!/bin/sh\necho ran > '{mark}'\ncat\n"));
    git(&dir, &["config", "filter.own.smudge", &sh_path(&program)]);
    git(&dir, &["config", "core.autocrlf", "true"]);
    let head = git(&dir, &["rev-parse", "HEAD"]);
    assert_eq!(exported(&dir, "HEAD"), cloned_at(&dir, &head));
    assert!(!marks.join("ran").exists(), "the repository's filter ran");

    // A commit with `X/` and `x/`, each with its own rules, as any machine
    // can make one: where the file system takes them for one folder, no
    // checkout holds the commit, so it is refused; elsewhere it is what a
    // fresh clone writes.
    let blobs = temp("export-blobs");
    let blob = |name: &str, text: &str| {
        std::fs::write(blobs.join(name), text).unwrap();
        git(
            &dir,
            &["hash-object", "-w", blobs.join(name).to_str().unwrap()],
        )
    };
    let (crlf, plain, ok) = (
        blob("crlf", "f.txt text eol=crlf\n"),
        blob("plain", "# none\n"),
        blob("ok", "ok\n"),
    );
    for (id, path) in [
        (&crlf, "X/.gitattributes"),
        (&plain, "x/.gitattributes"),
        (&ok, "x/f.txt"),
    ] {
        let info = format!("100644,{id},{path}");
        git(
            &dir,
            &[
                "-c",
                "core.ignoreCase=false",
                "update-index",
                "--add",
                "--cacheinfo",
                &info,
            ],
        );
    }
    let tree = git(&dir, &["-c", "core.ignoreCase=false", "write-tree"]);
    let aliased = git(&dir, &["commit-tree", &tree, "-p", "HEAD", "-m", "aliased"]);
    // A clone fetches only what a ref reaches.
    git(&dir, &["update-ref", "refs/heads/aliased", &aliased]);
    let got = artifact::at_commit(&dir, &tree, &aliased);
    if dir.join("ANSWER.TXT").exists() {
        let err = got.unwrap_err();
        assert!(
            err.to_string().contains("same file on this file system"),
            "{err}"
        );
    } else {
        assert_eq!(got.unwrap().digest(), cloned_at(&dir, &aliased));
    }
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
        ("id.txt", "v=$Id$\n"),
    ] {
        std::fs::write(dir.join(f), body).unwrap();
    }
    std::fs::create_dir_all(dir.join("build")).unwrap();
    std::fs::write(dir.join("build/kept.txt"), "kept\n").unwrap();
    git_repo(&dir);
    std::fs::write(dir.join(".gitignore"), "*.log\nbuild/\n").unwrap();
    std::fs::write(
        dir.join(".gitattributes"),
        "a.txt text eol=lf\nid.txt ident\nsub/b.txt filter=same\n",
    )
    .unwrap();
    git(&dir, &["add", ".gitignore", ".gitattributes"]);
    git(&dir, &["commit", "-q", "-m", "ignore logs and build"]);
    // A filter that hashes every file as the same content, in the
    // repository's own config.
    git(
        &dir,
        &["config", "filter.same.clean", "cat >/dev/null; echo same"],
    );

    let clean = digest(&dir);
    assert_eq!(digest(&dir), clean, "not deterministic");

    // Each edit changes the digest, whatever git would make of it; undoing
    // it restores the clean digest.
    type Change = Box<dyn Fn(&Path)>;
    #[cfg_attr(windows, allow(unused_mut))]
    let mut edits: Vec<(&str, Change, Change)> = vec![
        (
            "content",
            Box::new(|d| std::fs::write(d.join("a.txt"), "changed\n").unwrap()),
            Box::new(|d| std::fs::write(d.join("a.txt"), "a\n").unwrap()),
        ),
        (
            "line endings git would convert",
            Box::new(|d| std::fs::write(d.join("a.txt"), "a\r\n").unwrap()),
            Box::new(|d| std::fs::write(d.join("a.txt"), "a\n").unwrap()),
        ),
        (
            "an expanded $Id$",
            Box::new(|d| std::fs::write(d.join("id.txt"), "v=$Id: 0123 $\n").unwrap()),
            Box::new(|d| std::fs::write(d.join("id.txt"), "v=$Id$\n").unwrap()),
        ),
        (
            "content a filter would hide",
            Box::new(|d| std::fs::write(d.join("sub/b.txt"), "hidden\n").unwrap()),
            Box::new(|d| std::fs::write(d.join("sub/b.txt"), "b\n").unwrap()),
        ),
        (
            "deletion in a subdirectory",
            Box::new(|d| std::fs::remove_file(d.join("sub/b.txt")).unwrap()),
            Box::new(|d| std::fs::write(d.join("sub/b.txt"), "b\n").unwrap()),
        ),
        (
            "an empty folder",
            Box::new(|d| std::fs::create_dir(d.join("empty")).unwrap()),
            Box::new(|d| std::fs::remove_dir(d.join("empty")).unwrap()),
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
            "tracked file in an ignored folder",
            Box::new(|d| std::fs::write(d.join("build/kept.txt"), "edited\n").unwrap()),
            Box::new(|d| std::fs::write(d.join("build/kept.txt"), "kept\n").unwrap()),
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
            "a file outside a sparse checkout",
            Box::new(|d| {
                git(d, &["sparse-checkout", "set", "sub"]);
                std::fs::write(d.join("a.txt"), "outside\n").unwrap();
            }),
            Box::new(|d| {
                git(d, &["sparse-checkout", "disable"]);
                std::fs::write(d.join("a.txt"), "a\n").unwrap();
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
    // Only the owner's execute bit counts, as in git.
    #[cfg(unix)]
    {
        chmod(&dir.join("a.txt"), 0o654);
        assert_eq!(
            digest(&dir),
            clean,
            "a group execute bit changed the digest"
        );
        chmod(&dir.join("a.txt"), 0o644);
    }

    // An ignored untracked file, even in a folder with a tracked one, is not
    // part of the digest, but is reported.
    std::fs::write(dir.join("build.log"), "noise\n").unwrap();
    std::fs::write(dir.join("build/out.o"), "noise\n").unwrap();
    assert_eq!(digest(&dir), clean, "an ignored file changed the digest");
    let a = artifact::digest(&dir, Source::Auto).unwrap();
    assert_eq!(a.ignored(), ["build.log", "build/out.o"]);
}

#[tokio::test]
async fn what_git_is_told_cannot_change_the_digest() {
    // An index that caches a same-size edit as the committed content, and a
    // replace ref that makes a nested repository's commit look edited: git
    // is fooled, the digest is not, since it hashes the bytes.
    let dir = temp("fooled");
    says_yes(&dir);
    let clean = digest(&dir);
    plant_index(&dir);
    assert_ne!(digest(&dir), clean);
    std::fs::write(dir.join("answer.txt"), "yes\n").unwrap();
    assert_eq!(digest(&dir), clean);

    let dir = temp("replace");
    let nested = dir.join("vendor");
    std::fs::create_dir_all(&nested).unwrap();
    says_yes(&nested);
    says_yes(&dir);
    let clean = digest(&dir);
    let recorded = git(&nested, &["rev-parse", "HEAD"]);
    std::fs::write(nested.join("answer.txt"), "no\n").unwrap();
    git(&nested, &["commit", "-q", "-am", "edited"]);
    let edited = git(&nested, &["rev-parse", "HEAD"]);
    git(&nested, &["reset", "-q", "--soft", &recorded]);
    git(&nested, &["replace", &recorded, &edited]);
    assert_ne!(digest(&dir), clean);
}

#[tokio::test]
async fn nothing_the_repository_configures_runs() {
    // Hooks, a file-system monitor, filter drivers and Git LFS extensions in
    // the repository's own config (or a nested one's): none of them runs
    // while the files are read.
    let dir = temp("runs-nothing");
    let nested = dir.join("vendor");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(dir.join(".gitattributes"), "* filter=own\n").unwrap();
    says_yes(&nested);
    says_yes(&dir);
    let marks = temp("runs-nothing-marks");
    for (repo, name) in [(&*dir, "outer"), (nested.as_path(), "nested")] {
        let mark = sh_path(&marks.join(name));
        let program = marks.join(format!("{name}.sh"));
        script(&program, &format!("#!/bin/sh\necho ran >> '{mark}'\ncat\n"));
        let program = sh_path(&program);
        script(
            &repo.join(".git/hooks/post-index-change"),
            &format!("#!/bin/sh\necho ran >> '{mark}'\n"),
        );
        for key in [
            "core.fsmonitor",
            "filter.own.clean",
            "filter.own.smudge",
            "filter.own.process",
            "lfs.extension.own.clean",
        ] {
            git(repo, &["config", key, &program]);
        }
        std::fs::write(repo.join("answer.txt"), "edited\n").unwrap();
    }
    artifact::digest(&dir, Source::Auto).unwrap();
    for name in ["outer", "nested"] {
        assert!(!marks.join(name).exists(), "a program from {name} ran");
    }
}

#[tokio::test]
async fn ordinary_checkouts_are_judged_as_they_are() {
    // What git would convert or refuse on the way in is simply the bytes:
    // CRLF saved in a repository that pins LF, a stale expanded $Id$, a file
    // a filter in the config changes, a nested repository with changes, a
    // folder of a submodule that is not checked out.
    let dir = temp("ordinary");
    std::fs::write(
        dir.join(".gitattributes"),
        "*.txt text eol=lf\nid.c ident\nnb.json filter=strip\n",
    )
    .unwrap();
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    std::fs::write(dir.join("id.c"), "/* $Id$ */\n").unwrap();
    std::fs::write(dir.join("nb.json"), "{}\n").unwrap();
    let nested = dir.join("vendor");
    std::fs::create_dir_all(&nested).unwrap();
    says_yes(&nested);
    says_yes(&dir);
    git(
        &dir,
        &["config", "filter.strip.clean", "cat >/dev/null; echo '{}'"],
    );
    std::fs::write(dir.join("a.txt"), "a\r\n").unwrap();
    std::fs::write(dir.join("id.c"), "/* $Id: 0123 $ */\n").unwrap();
    std::fs::write(dir.join("nb.json"), "{\"outputs\": [1]}\n").unwrap();
    std::fs::write(nested.join("answer.txt"), "no\n").unwrap();
    // A gitlink whose folder lost its .git, but kept its files.
    std::fs::remove_dir_all(nested.join(".git")).unwrap();
    let a = artifact::digest(&dir, Source::Auto).unwrap();
    let paths: Vec<&str> = a.entries().iter().map(|e| e.path.as_str()).collect();
    assert!(paths.contains(&"vendor/answer.txt"), "{paths:?}");
}

#[tokio::test]
async fn submodules_not_checked_out_and_lfs_pointers_are_named() {
    let src = temp("submodule-src");
    says_yes(&src);
    let dir = temp("submodule");
    says_yes(&dir);
    git(
        &dir,
        &["submodule", "add", "-q", src.to_str().unwrap(), "sub"],
    );
    let pointer = format!(
        "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 1\n",
        "0".repeat(64)
    );
    std::fs::write(dir.join("big.bin"), &pointer).unwrap();
    // Content that only starts like a pointer is content.
    std::fs::write(dir.join("fake.bin"), format!("{pointer}more\n")).unwrap();
    git(&dir, &["add", "--all"]);
    git(&dir, &["commit", "-q", "-m", "sub"]);
    let parent = temp("submodule-clone");
    let clone = parent.join("co");
    git(
        &dir,
        &["clone", "-q", "--no-local", ".", clone.to_str().unwrap()],
    );
    // Not checked out, it is an empty folder there and in the export.
    let a = artifact::digest(&clone, Source::Auto).unwrap();
    assert_eq!(a.digest(), exported(&clone, "HEAD"));
    let limits = a.limitations();
    assert!(
        limits
            .iter()
            .any(|l| l.starts_with("submodules were not checked out") && l.ends_with(": sub")),
        "{limits:?}"
    );
    assert!(
        limits
            .iter()
            .any(|l| l.contains("Git LFS pointer files") && l.ends_with(": big.bin")),
        "{limits:?}"
    );
}

#[tokio::test]
async fn untracked_empty_folders_are_named_and_a_stale_submodule_entry_is_not() {
    // An empty folder is hashed and named, since no checkout has it. A
    // .gitmodules entry over a folder of tracked files names no submodule,
    // and one outside the work tree is no submodule of it.
    let dir = temp("empty-named");
    std::fs::create_dir_all(dir.join("lib")).unwrap();
    std::fs::write(dir.join("lib/a.txt"), "a\n").unwrap();
    std::fs::write(
        dir.join(".gitmodules"),
        "[submodule \"lib\"]\n\tpath = lib\n\turl = ../lib\n\
         [submodule \"up\"]\n\tpath = ..\n\turl = ../up\n",
    )
    .unwrap();
    says_yes(&dir);
    std::fs::create_dir(dir.join("notes")).unwrap();
    let limits = artifact::digest(&dir, Source::Auto)
        .unwrap()
        .limitations()
        .join("\n");
    assert!(
        limits.contains("empty folders git doesn't track") && limits.contains("notes"),
        "{limits}"
    );
    assert!(
        !limits.contains("submodules were not checked out"),
        "{limits}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_name_that_is_not_utf8_is_refused_unless_ignored() {
    // No manifest entry can name it, and leaving it out would let files that
    // differ in it share a digest. Ignored, it is left out like any other.
    use std::os::unix::ffi::OsStrExt;
    let dir = temp("not-utf8");
    std::fs::write(dir.join(".gitignore"), "*.log\n").unwrap();
    says_yes(&dir);
    let named = |b: &[u8]| dir.join(std::ffi::OsStr::from_bytes(b));
    if std::fs::write(named(b"a\xff.log"), "x").is_err() {
        eprintln!("skipped: this file system refuses names that are not UTF-8");
        return;
    }
    let a = artifact::digest(&dir, Source::Auto).unwrap();
    assert_eq!(a.ignored(), ["a\u{fffd}.log"]);
    // After the checks: an ignored one they made is output; another stops.
    std::fs::write(named(b"b\xff.log"), "y").unwrap();
    let changes = artifact::changed_since(&a).unwrap();
    assert!(changes.is_empty(), "{changes:?}");
    std::fs::write(named(b"c\xff"), "z").unwrap();
    let refused = |e: Error| {
        let e = e.to_string();
        assert!(e.contains("c\u{fffd}") && e.contains("not UTF-8"), "{e}");
    };
    refused(artifact::changed_since(&a).unwrap_err());
    // Before them, and in a commit that tracks it.
    refused(artifact::digest(&dir, Source::Auto).unwrap_err());
    git(&dir, &["add", "--all"]);
    git(&dir, &["commit", "-q", "-m", "tracked"]);
    let tree = artifact::commit_tree(&dir, "HEAD").unwrap();
    refused(artifact::at_commit(&dir, &tree, "HEAD").unwrap_err());
}

#[tokio::test]
async fn the_export_takes_the_repository_s_object_format() {
    let dir = temp("sha256");
    std::fs::remove_dir(dir.join(".oss-verdict")).unwrap();
    std::fs::write(dir.join("answer.txt"), "yes\n").unwrap();
    git(&dir, &["init", "-q", "--object-format=sha256"]);
    git(&dir, &["add", "--all"]);
    git(&dir, &["commit", "-q", "-m", "init"]);
    assert_eq!(exported(&dir, "HEAD"), digest(&dir));
}

#[tokio::test]
async fn an_ignored_folder_is_named_once() {
    // As in a Python venv, whose own .gitignore ignores all of it.
    let dir = temp("venv");
    says_yes(&dir);
    std::fs::create_dir_all(dir.join(".venv/bin")).unwrap();
    std::fs::write(dir.join(".venv/.gitignore"), "*\n").unwrap();
    std::fs::write(dir.join(".venv/bin/python"), "x").unwrap();
    std::fs::write(dir.join(".venv/pyvenv.cfg"), "x").unwrap();
    let a = artifact::digest(&dir, Source::Auto).unwrap();
    assert_eq!(a.ignored(), [".venv/"]);
    let limits = a.limitations();
    let ignored = limits
        .iter()
        .find(|l| l.starts_with("judged in a work tree with ignored files"))
        .unwrap_or_else(|| panic!("{limits:?}"));
    assert!(ignored.ends_with(": .venv/"), "{ignored}");
}

#[tokio::test]
async fn an_export_that_fails_says_so() {
    // A repository missing an object of the commit.
    let dir = temp("export-fails");
    says_yes(&dir);
    let blob = git(&dir, &["rev-parse", "HEAD:answer.txt"]);
    let object = dir.join(".git/objects").join(&blob[..2]).join(&blob[2..]);
    // Git writes objects read-only, which Windows will not remove.
    let mut writable = std::fs::metadata(&object).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    writable.set_readonly(false);
    std::fs::set_permissions(&object, writable).unwrap();
    std::fs::remove_file(&object).unwrap();
    let tree = artifact::commit_tree(&dir, "HEAD").unwrap();
    let err = artifact::at_commit(&dir, &tree, "HEAD").unwrap_err();
    assert!(err.to_string().contains("exporting HEAD failed"), "{err}");
}

#[cfg(unix)]
#[tokio::test]
async fn exports_a_killed_run_left_are_cleared() {
    let dir = temp("stale-export");
    says_yes(&dir);
    let (stale, recent) = (
        dir.join(".git/oss-verdict-export-stale"),
        dir.join(".git/oss-verdict-export-recent"),
    );
    std::fs::create_dir(&stale).unwrap();
    std::fs::create_dir(&recent).unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
    std::fs::File::open(&stale)
        .unwrap()
        .set_modified(old)
        .unwrap();
    exported(&dir, "HEAD");
    assert!(!stale.exists(), "the stale export was kept");
    assert!(
        recent.exists(),
        "a recent export (maybe in use) was removed"
    );
}

#[tokio::test]
async fn names_are_matched_as_git_writes_them() {
    // A name written decomposed (NFD), tracked and ignored, and, where the
    // file system ignores case, a case-only rename git sees as clean.
    let dir = temp("names");
    let nfd = "cafe\u{301}";
    std::fs::write(dir.join(format!("{nfd}.txt")), "c\n").unwrap();
    std::fs::write(dir.join("README.md"), "r\n").unwrap();
    std::fs::write(dir.join(".gitignore"), "*.log\n").unwrap();
    says_yes(&dir);
    std::fs::write(dir.join(format!("{nfd}.log")), "noise\n").unwrap();
    if dir.join("readme.md").exists() {
        std::fs::rename(dir.join("README.md"), dir.join("tmp.md")).unwrap();
        std::fs::rename(dir.join("tmp.md"), dir.join("Readme.md")).unwrap();
    }
    let a = artifact::digest(&dir, Source::Auto).unwrap();
    let paths: Vec<&str> = a.entries().iter().map(|e| e.path.as_str()).collect();
    assert!(!paths.iter().any(|p| p.ends_with(".log")), "{paths:?}");
    assert_eq!(a.ignored().len(), 1, "{:?}", a.ignored());
}

#[cfg(unix)]
#[tokio::test]
async fn what_cannot_be_read_is_named_not_refused() {
    // A folder this user cannot read, ignored or not, and a pipe: left out
    // and named; a `\` stays part of a name.
    let dir = temp("unreadable");
    std::fs::write(dir.join(".gitignore"), "cache/\n").unwrap();
    std::fs::write(dir.join("a\\b.txt"), "x\n").unwrap();
    says_yes(&dir);
    for folder in ["locked", "cache"] {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
        std::fs::write(dir.join(folder).join("f"), "f\n").unwrap();
        chmod(&dir.join(folder), 0o000);
    }
    assert!(std::process::Command::new("mkfifo")
        .arg(dir.join("pipe"))
        .status()
        .unwrap()
        .success());
    let got = artifact::digest(&dir, Source::Auto);
    for folder in ["locked", "cache"] {
        chmod(&dir.join(folder), 0o755);
    }
    let a = got.unwrap();
    let limits = a.limitations().join("\n");
    assert!(
        limits.contains("could not be read") && limits.contains(": locked"),
        "{limits}"
    );
    assert!(
        limits.contains("pipes") && limits.contains("pipe"),
        "{limits}"
    );
    let paths: Vec<&str> = a.entries().iter().map(|e| e.path.as_str()).collect();
    assert!(paths.contains(&"a\\b.txt"), "{paths:?}");
}

#[tokio::test]
async fn git_takes_part_only_in_what_is_ignored() {
    // A work tree that git takes to be elsewhere is refused; a project
    // folder its repository ignores is never digested.
    let dir = temp("elsewhere");
    says_yes(&dir);
    let elsewhere = dir.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    git(
        &dir,
        &["config", "core.worktree", elsewhere.to_str().unwrap()],
    );
    let err = artifact::digest(&dir, Source::Auto).unwrap_err();
    assert!(
        matches!(&err, Error::Usage(m) if m.contains("core.worktree")),
        "{err}"
    );
}

#[cfg(unix)]
fn chmod(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[tokio::test]
async fn artifact_refuses_or_discloses_what_it_cannot_see() {
    // A project directory its repository ignores, or one in an ignored
    // folder, is never digested.
    for (ignore, at) in [("proj/", "proj"), ("a/", "a/proj")] {
        let outer = temp("outer");
        std::fs::write(outer.join(".gitignore"), ignore).unwrap();
        git_repo(&outer);
        std::fs::create_dir_all(outer.join(at).join(".oss-verdict")).unwrap();
        let p = project(&outer.join(at), 1, "It works.", "true");
        let err = flow::run(&Api::memory(), &p, &opts("env-a", Source::Auto))
            .await
            .unwrap_err();
        assert!(
            matches!(&err, Error::Usage(m) if m.contains("is ignored")),
            "{at}: {err}"
        );
    }

    // A nested repository's files are files: an uncommitted change in it is
    // judged, and its ignored files are named like the outer ones.
    let repo = temp("nested");
    std::fs::write(repo.join("a.txt"), "a\n").unwrap();
    let nested = repo.join("vendor");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(nested.join("lib.txt"), "v1\n").unwrap();
    std::fs::write(nested.join(".gitignore"), "*.tmp\n").unwrap();
    git_repo(&nested);
    let p = project(&repo, 1, "It works.", "true");
    git_repo(&repo);
    let clean = artifact::digest(&repo, Source::Auto).unwrap();
    std::fs::write(nested.join("lib.txt"), "v2\n").unwrap();
    let moved = artifact::digest(&repo, Source::Auto).unwrap();
    assert_ne!(moved.digest(), clean.digest());
    std::fs::write(nested.join("lib.txt"), "v1\n").unwrap();
    std::fs::write(nested.join("x.tmp"), "noise\n").unwrap();
    let a = artifact::digest(&repo, Source::Auto).unwrap();
    assert_eq!(a.digest(), clean.digest());
    assert_eq!(a.ignored(), ["vendor/x.tmp"]);
    std::fs::remove_file(nested.join("x.tmp")).unwrap();

    // Ignored files present before the checks become a limitation; a clean
    // checkout has none.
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
    // A nested repository's .git is skipped, and named.
    std::fs::create_dir_all(dir.join("vendor")).unwrap();
    git(&dir.join("vendor"), &["init", "-q"]);
    let skipped = artifact::digest(&dir, Source::Manifest).unwrap();
    assert!(
        skipped
            .limitations()
            .iter()
            .any(|l| l.ends_with(".git folders were not hashed: vendor/.git")),
        "{:?}",
        skipped.limitations()
    );
    std::fs::remove_dir_all(dir.join("vendor")).unwrap();
    assert_eq!(
        artifact::digest(&dir, Source::Manifest).unwrap().digest(),
        a.digest()
    );
    // What changed since a digest: the files on disk now, against it.
    let changed = |since: &artifact::Artifact| -> Vec<String> {
        artifact::changed_since(since)
            .unwrap()
            .into_iter()
            .map(|c| c.path)
            .collect()
    };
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
    // Sanity: the repo works.
    let ok = run(&dir, &[]).await;
    assert_eq!(ok.code, 0, "{}", ok.stderr);
    assert!(ok.stdout.contains("(manifest)"), "{}", ok.stdout);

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

#[tokio::test]
async fn unavailable_evidence_keeps_other_checks_and_does_not_hide_failure() {
    for (other, expected) in [
        ("true", Decision::GatherEvidence),
        ("exit 1", Decision::Reject),
    ] {
        let dir = temp("unavailable-evidence");
        let text = checks_text(&[("missing", "exit 42"), ("other", other)]).replace(
            "run = \"exit 42\"",
            "run = \"exit 42\"\nunavailable_exit = 42",
        );
        std::fs::write(dir.join(FILE), text).unwrap();
        let p = Project::load(&dir, "local").unwrap();
        let api = Api::memory();
        let report = flow::run(&api, &p, &opts("env-a", Source::Manifest))
            .await
            .unwrap();
        assert_eq!(report.decision, expected);
        assert_eq!(report.exit_code(), if other == "true" { 2 } else { 1 });
        let evidence = get(
            &api,
            &format!("/v1/evidence?tenant=local&contract={}", report.contract.id),
        )
        .await
        .unwrap();
        assert_eq!(evidence.as_array().unwrap().len(), 2);
        assert!(evidence
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["observation"]["result"] == "skip"));
    }
}

#[tokio::test]
async fn measurements_are_fresh_bounded_and_exported() {
    let dir = temp("measurements");
    let external = tempfile::tempdir().unwrap();
    let data = external.path().join("data");
    std::fs::write(&data, r#"{"baseline_ms":100,"candidate_ms":80,"threshold_ratio":0.9,"samples":20,"provenance":"synthetic"}"#).unwrap();
    let script = dir.join("measure.sh");
    std::fs::write(
        &script,
        format!(
            "cat '{}' > \"$VERDICT_MEASUREMENT_PATH\"\nexit 0\n",
            data.display()
        ),
    )
    .unwrap();
    let text = checks_text(&[("latency", "sh measure.sh")]).replace(
        "run = \"sh measure.sh\"",
        "run = \"sh measure.sh\"\nmeasurement = true\ninputs = [\"measure.sh\"]",
    );
    std::fs::write(dir.join(FILE), text).unwrap();
    let p = Project::load(&dir, "local").unwrap();
    let api = Api::memory();
    let options = opts("env-a", Source::Manifest);
    let first = flow::run(&api, &p, &options).await.unwrap();
    assert_eq!(first.decision, Decision::Accept);
    let statement = intoto::statement(&first);
    let evidence = statement["predicate"]["evidence"].as_array().unwrap();
    assert_eq!(
        evidence[0]["observation"]["measurement"]["candidate_ms"],
        80.0
    );
    // The output is outside the project digest. A second run must not reuse it.
    std::fs::write(&data, "not measurement data").unwrap();
    let second = flow::run(&api, &p, &options).await.unwrap();
    assert_eq!(second.decision, Decision::GatherEvidence);
}

#[tokio::test]
async fn failing_measurement_is_retained_and_invalid_data_cannot_hide_failure() {
    for (data, present) in [
        (
            r#"{"baseline_ms":100,"candidate_ms":110,"threshold_ratio":0.9,"samples":20,"provenance":"synthetic"}"#,
            true,
        ),
        (
            r#"{"baseline_ms":100,"candidate_ms":110,"threshold_ratio":0.9,"samples":20,"provenance":"synthetic","secret":"secret"}"#,
            false,
        ),
    ] {
        let dir = temp("failed-measurement");
        let script = format!(
            "echo secret; echo secret >&2; printf '%s' '{}' > \"$VERDICT_MEASUREMENT_PATH\"\nexit 1\n",
            data
        );
        std::fs::write(dir.join("measure.sh"), script).unwrap();
        let text = checks_text(&[("latency", "sh measure.sh")]).replace(
            "run = \"sh measure.sh\"",
            "run = \"sh measure.sh\"\nmeasurement = true",
        );
        std::fs::write(dir.join(FILE), text).unwrap();
        let p = Project::load(&dir, "local").unwrap();
        let api = Api::memory();
        let r = flow::run(&api, &p, &opts("env-a", Source::Manifest))
            .await
            .unwrap();
        assert_eq!(r.decision, Decision::Reject);
        let evidence = intoto::statement(&r)["predicate"]["evidence"]
            .as_array()
            .unwrap()
            .clone();
        assert_eq!(
            evidence[0]["observation"].get("measurement").is_some(),
            present
        );
        assert!(!evidence[0]["observation"].to_string().contains("secret"));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn unstable_controls_withhold_judgment_without_stopping_unrelated_checks() {
    let dir = temp("controls");
    std::fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/measurements/check.sh"
        ),
        dir.join("check.sh"),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    let controls = tempfile::tempdir().unwrap();
    let baseline = controls.path().join("baseline");
    let candidate = controls.path().join("candidate");
    let make_control = |name: &std::path::Path| {
        let data = name.with_extension("data");
        let count = name.with_extension("count");
        let body = format!("#!/bin/sh\nn=$(cat '{}')\nn=$((n+1))\nprintf '%s' \"$n\" > '{}'\nline=$(( (n-1)%3+1 ))\nsed -n \"${{line}}p\" '{}'\n", count.display(), count.display(), data.display());
        std::fs::write(name, body).unwrap();
        std::fs::set_permissions(name, std::fs::Permissions::from_mode(0o700)).unwrap();
    };
    make_control(&baseline);
    make_control(&candidate);
    let write = |b: &str, c: &str| {
        std::fs::write(baseline.with_extension("data"), b).unwrap();
        std::fs::write(candidate.with_extension("data"), c).unwrap();
        std::fs::write(baseline.with_extension("count"), "0").unwrap();
        std::fs::write(candidate.with_extension("count"), "0").unwrap();
    };
    // Paths are explicit in each command so checks do not rely on process-global environment.
    let cmd = format!(
        "BASELINE_CONTROL={} CANDIDATE_CONTROL={} sh check.sh",
        sh_path(&baseline),
        sh_path(&candidate)
    );
    let base = format!("{cmd} baseline");
    let text = checks_text(&[("baseline", &base), ("comparison", &cmd), ("other", "true")])
        .replace(
            &format!("run = \"{base}\""),
            &format!("run = \"{base}\"\nunavailable_exit = 42"),
        )
        .replace(
            &format!("run = \"{cmd}\""),
            &format!("run = \"{cmd}\"\nunavailable_exit = 42"),
        );
    std::fs::write(dir.join(FILE), text).unwrap();
    let p = Project::load(&dir, "local").unwrap();
    for (b, c, expected) in [
        ("a\nb\nc\n", "a\na\na\n", Decision::GatherEvidence),
        ("a\na\na\n", "a\nb\nc\n", Decision::GatherEvidence),
        ("a\na\na\n", "b\nb\nb\n", Decision::Reject),
        ("a\na\na\n", "a\na\na\n", Decision::Accept),
    ] {
        write(b, c);
        let api = Api::memory();
        let r = flow::run(&api, &p, &opts("env-a", Source::Manifest))
            .await
            .unwrap();
        assert_eq!(r.decision, expected);
        assert_eq!(
            std::fs::read_to_string(baseline.with_extension("count")).unwrap(),
            "6"
        );
        assert_eq!(
            std::fs::read_to_string(candidate.with_extension("count")).unwrap(),
            "6"
        );
        assert!(r
            .judged
            .iter()
            .any(|j| j.state == ObligationState::Supported));
        if expected == Decision::GatherEvidence {
            assert_eq!(
                r.judged
                    .iter()
                    .filter(|j| j.state == ObligationState::Unknown)
                    .count(),
                2
            );
        }
    }
}

#[test]
fn unavailable_exit_rejects_reserved_or_invalid_mappings() {
    use oss_verdict_cli::contract::ContractFile;
    for code in [0, 126, 127, 128, 137, 255] {
        let input = checks_text(&[("x", "true")]).replace(
            "run = \"true\"",
            &format!("run = \"true\"\nunavailable_exit = {code}"),
        );
        assert!(ContractFile::parse(&input).is_err(), "accepted {code}");
    }
}

#[tokio::test]
async fn example_checker_enforces_its_latency_threshold() {
    for (candidate, expected) in [(80, Decision::Accept), (110, Decision::Reject)] {
        let dir = temp("latency-example");
        std::fs::copy(
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../fixtures/measurements/latency.sh"
            ),
            dir.join("latency.sh"),
        )
        .unwrap();
        let command = format!("CANDIDATE_MS={candidate} sh latency.sh");
        let input = checks_text(&[("latency", &command)]).replace(
            &format!("run = \"{command}\""),
            &format!("run = \"{command}\"\nmeasurement = true"),
        );
        std::fs::write(dir.join(FILE), input).unwrap();
        let p = Project::load(&dir, "local").unwrap();
        let r = flow::run(&Api::memory(), &p, &opts("env-a", Source::Manifest))
            .await
            .unwrap();
        assert_eq!(r.decision, expected);
        assert_eq!(
            intoto::statement(&r)["predicate"]["evidence"][0]["observation"]["measurement"]
                ["samples"],
            20
        );
    }
}

#[tokio::test]
async fn unavailable_evidence_is_retried_on_unchanged_files() {
    let dir = temp("unavailable-retry");
    let external = tempfile::tempdir().unwrap();
    let marker = external.path().join("ready");
    let command = format!("test -f '{}' || exit 42", sh_path(&marker));
    let input = checks_text(&[("control", &command)]).replace(
        &format!("run = \"{command}\""),
        &format!("run = \"{command}\"\nunavailable_exit = 42\ninputs = [\"control\"]"),
    );
    std::fs::write(dir.join(FILE), input).unwrap();
    let p = Project::load(&dir, "local").unwrap();
    let api = Api::memory();
    let options = opts("env-a", Source::Manifest);
    let first = flow::run(&api, &p, &options).await.unwrap();
    assert_eq!(first.decision, Decision::GatherEvidence);
    std::fs::write(marker, "ready").unwrap();
    let second = flow::run(&api, &p, &options).await.unwrap();
    assert_eq!(first.artifact.digest(), second.artifact.digest());
    assert_eq!(second.decision, Decision::Accept);
}
