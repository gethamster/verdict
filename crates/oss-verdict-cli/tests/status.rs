//! Exercise both readers through the binary. Only the local reader touches the API.

mod common;

use common::*;
use oss_verdict_cli::contract::FILE;
use serde_json::{json, Value};
use std::path::Path;

async fn cli(dir: &Path, args: &[&str], code: i32) -> String {
    let mut cmd = bin();
    cmd.current_dir(dir).args(args);
    let r = ran(cmd).await;
    assert_eq!(r.code, code, "{args:?}: {}{}", r.stdout, r.stderr);
    r.stdout
}

fn parsed(s: &str) -> Value {
    serde_json::from_str(s).unwrap()
}

#[tokio::test]
async fn only_the_current_files_in_the_right_environment_are_judged() {
    let d = temp("status");
    let url = serve(mem_app()).await;
    let status = ["status", "--server", &url, "--format", "json"];
    let get = |code| cli(&d, &status, code);
    assert_eq!(parsed(&get(2).await)["verdict"], "no_contract");
    let text = checks_text(&[
        ("ok", "true"),
        ("pending", "exit 42"),
        ("bad", "echo private-tail && exit 1"),
    ])
    .replace(
        "run = \"exit 42\"",
        "run = \"exit 42\"\nunavailable_exit = 42",
    )
    .replace(
        "check = \"bad\"",
        "check = \"bad\"\ndecision_ref = \"ADR-3\"",
    );
    std::fs::write(d.join(FILE), &text).unwrap();
    assert_eq!(parsed(&get(2).await)["verdict"], "no_contract");
    cli(&d, &["freeze", "--server", &url], 0).await;
    let idle = parsed(&get(2).await);
    assert_eq!(idle["verdict"], "not_run");
    assert_eq!(idle["counts"]["not_run"], 3);
    assert!(idle["run"].is_null());
    let run = parsed(&cli(&d, &["run", "--server", &url, "--format", "json"], 1).await);
    let s = get(1).await;
    assert!(!s.contains("private-tail"));
    let s = parsed(&s);
    assert_eq!(s["verdict"], "failed");
    assert_eq!(s["run"]["artifact_digest"], run["artifact_digest"]);
    assert_eq!(s["next"], "repair_or_reject");
    assert_eq!(
        s["counts"],
        json!({"passed":1,"failed":1,"needs_evidence":1,"not_run":0,"running":0,"fixing":0})
    );
    let rows = &s["obligations"];
    assert_eq!(rows[0]["id"], "bad");
    assert_eq!(rows[0]["source"]["id"], "ADR-3");
    assert!(rows[0]["value"]
        .as_str()
        .unwrap()
        .contains("bad fail (exit 1)"));
    assert_eq!(rows[1]["result"], "gather_evidence");
    assert_eq!(rows[2]["result"], "accept");
    assert!(s["mode"].is_null() && s["merge"].is_null() && s["actions"] == json!([]));
    let full = cli(&d, &["status", "--server", &url, "--format", "full"], 1).await;
    assert!(full.contains("Comes from a decision: ADR-3"));
    assert!(full.contains("oss-verdict show"));
    assert!(!full.contains("private-tail"));
    assert!(!full.contains("Chief"));
    assert_eq!(
        run,
        parsed(&cli(&d, &["show", "--server", &url, "--format", "json"], 1).await)
    );
    assert!(cli(&d, &["status", "--server", &url, "--env", "other"], 2)
        .await
        .contains("Not run"));
    std::fs::write(d.join("changed"), "new files").unwrap();
    assert_eq!(parsed(&get(2).await)["verdict"], "not_run");
    std::fs::write(d.join(FILE), text.replace("ADR-3", "ADR-4")).unwrap();
    assert_eq!(parsed(&get(2).await)["verdict"], "out_of_date");
    std::fs::write(d.join(FILE), "invalid contract").unwrap();
    assert_eq!(parsed(&get(3).await)["verdict"], "error");
}

#[tokio::test]
async fn local_authorship_is_a_declaration_even_after_export() {
    let d = temp("author");
    let url = serve(mem_app()).await;
    let mut text = checks_text(&[("ok", "true")]);
    text.insert_str(0, "author = \"Chief\"\n");
    std::fs::write(d.join(FILE), text).unwrap();
    cli(&d, &["freeze", "--server", &url], 0).await;
    let s = cli(&d, &["status", "--server", &url, "--format", "json"], 2).await;
    let c = &parsed(&s)["contract"];
    assert_eq!(c["declared_author"], "Chief");
    assert!(c["written_by"].is_null());
    assert_eq!(c["locked"], true);
    std::fs::write(d.join("saved.json"), s).unwrap();
    let full = cli(
        &d,
        &["status", "--input", "saved.json", "--format", "full"],
        2,
    )
    .await;
    assert!(full.contains("Declared author: Chief"));
    assert!(!full.contains("written by Chief"));
    assert!(!full.contains("can't edit"));
    assert!(!full.contains("oss-verdict show"));
}

#[tokio::test]
async fn a_saved_pass_must_match_the_enclosing_change() {
    let d = temp("head");
    let read = |v: Value, code| {
        std::fs::write(d.join("input.json"), v.to_string()).unwrap();
        cli(&d, &["status", "--input", "input.json"], code)
    };
    let mut v = exported();
    v["verdict"] = json!("passed");
    v["obligations"][0]["mandatory"] = json!(false);
    v["next"] = Value::Null;
    let head = v["run"]["commit"].clone();
    let newer = json!("b".repeat(40));
    for (outer, expected) in [
        (head.clone(), 0),
        (newer.clone(), 3),
        (Value::Null, 3),
        (json!(17), 3),
    ] {
        let change = json!({"headSha":outer,"verdict":v});
        for content in [
            change.clone(),
            json!({"sourceChange":change}),
            json!({"sourceChanges":[change]}),
        ] {
            read(json!({"result":{"structuredContent":content}}), expected).await;
        }
    }
    for key in ["commit", "current_commit"] {
        let mut incomplete = v.clone();
        incomplete["run"][key] = Value::Null;
        read(json!({"headSha":head,"verdict":incomplete}), 3).await;
    }
    v["verdict"] = json!("out_of_date");
    v["run"]["out_of_date"] = json!(true);
    v["run"]["current_commit"] = newer.clone();
    read(json!({"headSha":newer,"verdict":v}), 2).await;
}

#[tokio::test]
async fn missing_evidence_and_an_unavailable_service_are_different_results() {
    let d = temp("missing");
    let server = serve(mem_app()).await;
    let check = checks_text(&[("external", "exit 42")]).replace(
        "run = \"exit 42\"",
        "run = \"exit 42\"\nunavailable_exit = 42",
    );
    std::fs::write(d.join(FILE), check).unwrap();
    cli(&d, &["freeze", "--server", &server], 0).await;
    cli(&d, &["run", "--server", &server], 2).await;
    let get = async |url: &str, code| {
        parsed(&cli(&d, &["status", "--server", url, "--format", "json"], code).await)
    };
    let s = get(&server, 2).await;
    assert_eq!(s["verdict"], "needs_evidence");
    assert_eq!(s["summary"], "1 of 1 obligation needs evidence.");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let closed = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let s = get(&closed, 4).await;
    assert_eq!(s["verdict"], "unavailable");
    assert!(s["run"].is_null());
}

#[tokio::test]
async fn a_failed_optional_check_does_not_overrule_the_verdict() {
    let d = temp("optional");
    let store = temp("store");
    let db = format!("sqlite://{}", store.join("db").display());
    let text = checks_text(&[("required", "true"), ("extra", "false")]) + "mandatory = false\n";
    std::fs::write(d.join(FILE), text).unwrap();
    cli(&d, &["freeze", "--store", &db], 0).await;
    cli(&d, &["run", "--store", &db], 0).await;
    let text = cli(&d, &["status", "--store", &db], 0).await;
    assert!(text.contains("Passed\nAll mandatory obligations passed."));
    assert!(text.contains("1 optional obligation failed."));
    assert!(text.contains("FAILED (1)") && text.contains("(optional)"));
    let s = cli(&d, &["status", "--store", &db, "--format", "json"], 0).await;
    std::fs::write(d.join("saved.json"), s).unwrap();
    assert_eq!(text, cli(&d, &["status", "--input", "saved.json"], 0).await);
}

fn exported() -> Value {
    json!({
        "scope":"release", "verdict":"failed", "summary":"1 of 2 obligations failed.",
        "next":"chief_sent_back",
        "counts":{"passed":1,"fixing":1,"failed":0,"needs_evidence":0,"running":0,"not_run":0},
        "running":null, "contract":{"written_by":"chief","locked":true},
        "obligations":[
            {"id":"budget","name":"Cache","status":"fixing","result":"reject","value":"16 GB",
            "claim":"Cache stays below 15 GB","source":{"kind":"decision","id":"policy","title":"Cache cap","revision":"abc123","url":"/policy"},"evidence_url":"/checks/cache"},
            {"id":"test","name":"Tests","status":"passed","result":"accept","value":"1 passed",
            "claim":null,"source":null,"evidence_url":null}
        ],
        "screenshots":[{"id":"s","caption":"Cache","side":"after","status":"passed","url":"/screens/s"}],
        "run":{"commit":"1234567890abcdef1234567890abcdef12345678","current_commit":"1234567890abcdef1234567890abcdef12345678","ran_at":"2025-02-01T12:00:00+01:00","out_of_date":false},
        "mode":{"setting":"report_only","settings_url":"/settings"},
        "merge":{"allowed":true,"fixes_running":1,"on_merge":null},
        "actions":["request_evidence:test","revise_contract"]
    })
}

#[tokio::test]
async fn saved_status_and_mcp_results_render_the_same_fields_in_the_same_order() {
    let d = temp("export");
    let data = exported();
    let save = |v: Value| std::fs::write(d.join("status.json"), v.to_string()).unwrap();
    let read = async |format: &str, code| {
        cli(
            &d,
            &["status", "--input", "status.json", "--format", format],
            code,
        )
        .await
    };
    save(json!({"result":{"structuredContent":{"title":"Review cache","verdict":data}}}));
    assert_eq!(read("text", 1).await, "Review cache\nIn progress\nChief sent 1 failed obligation back to the thread.\n\nFIXING (1)\n  Cache    16 GB\nPASSED (1)\n\nVerdict is set to report-only.\n");
    let full = read("full", 1).await;
    assert!(full.starts_with("Release evidence\nVerdict Failed\n"));
    assert!(full.contains("Comes from a decision: Cache cap"));
    assert!(full.contains("SCREENSHOTS (1)\n  After: Cache [Unknown revision]"));
    assert!(full.contains("Checked 1234567 at 12:00 PM +01:00"));
    assert!(full.contains("verdict request test  (proposed)"));
    assert!(!full.contains("If you merge now"));
    for input in [
        data.clone(),
        json!({"structuredContent":{"sourceChange":{"verdict":data}}}),
        json!({"sourceChanges":[{"verdict":data}]}),
    ] {
        save(input);
        let output = read("json", 1).await;
        assert_eq!(parsed(&output), data);
        assert!(output.starts_with("{\n  \"scope\": \"release\",\n  \"verdict\": \"failed\","));
    }
}

#[tokio::test]
async fn ambiguous_inconsistent_and_stale_input_cannot_pass() {
    let d = temp("input");
    let read = |v: Value, code| {
        std::fs::write(d.join("input.json"), v.to_string()).unwrap();
        cli(&d, &["status", "--input", "input.json"], code)
    };
    let mut v = exported();
    read(json!({"sourceChanges":[{"verdict":v},{"verdict":v}]}), 3).await;
    read(json!({"isError":true,"structuredContent":{"verdict":v}}), 3).await;
    v["verdict"] = json!("passed");
    v["next"] = Value::Null;
    read(v.clone(), 3).await;
    v["obligations"][0]["mandatory"] = json!(false);
    v["run"] = Value::Null;
    read(v.clone(), 3).await;
    v["run"] = exported()["run"].clone();
    v["run"]["current_commit"] = json!("def");
    read(v.clone(), 3).await;
    v["run"]["current_commit"] = v["run"]["commit"].clone();
    v["run"]["out_of_date"] = json!(true);
    read(v.clone(), 3).await;
    v["verdict"] = json!("out_of_date");
    v["summary"] = json!("Older check\u{001b}[2J\nother line");
    let s = read(v.clone(), 2).await;
    assert!(!s.contains('\u{001b}') && !s.contains("\nother line"));
    v["counts"]["passed"] = json!(99);
    read(v, 3).await;
}

#[tokio::test]
async fn comparison_is_information_for_an_exact_revision_pair() {
    let dir = temp("behavior-pair");
    let base = "a".repeat(40);
    let head = "b".repeat(40);
    let mut saved = exported();
    saved["run"]["commit"] = json!(head);
    saved["run"]["current_commit"] = json!(head);
    let report = json!({"subjects":[base,head],"compared":3,"changed":1,"unchanged":2,
      "limit_reached":true, "proposals":[{"example_index":0,"question":"Which result should this input produce?"}],
      "differences":[{"variation":"Remove the revision","input":{"image":"unbound"},"before":{"label":"Passed"},"after":{"label":"Unbound"}}],
      "unresolved":[{"input": "older image", "reason":"only_before"}]});
    saved["behavior"] = json!([report]);
    let mut change = json!({"headSha":head,"baseSha":base,"verdict":saved});
    let write = |change: &Value| {
        std::fs::write(
            dir.join("review.json"),
            json!({"structuredContent":change}).to_string(),
        )
        .unwrap()
    };
    write(&change);
    let args = ["status", "--input", "review.json", "--json"];
    let original = cli(&dir, &args, 1).await;
    assert_eq!(
        serde_json::from_str::<Value>(&original).unwrap()["behavior"],
        json!([report])
    );
    let full = cli(
        &dir,
        &["status", "--input", "review.json", "--format", "full"],
        1,
    )
    .await;
    assert!(
        full.contains("1 changed") && full.contains("Unbound") && full.contains("No new result"),
        "{full}"
    );
    assert!(
        full.contains("Review the expected result for 1 input.")
            && full.contains("Input limit reached.")
    );
    for field in ["baseSha", "headSha"] {
        let mut missing = change.clone();
        missing.as_object_mut().unwrap().remove(field);
        write(&missing);
        assert!(parsed(&cli(&dir, &args, 1).await).get("behavior").is_none());
    }
    let mut duplicate = report.clone();
    duplicate["unresolved"][0]["input"] = duplicate["differences"][0]["input"].clone();
    change["verdict"]["behavior"] = json!([{"subjects":[]},duplicate,report]);
    write(&change);
    assert_eq!(
        parsed(&cli(&dir, &args, 1).await)["behavior"],
        json!([report])
    );
    change["baseSha"] = json!("d".repeat(40));
    write(&change);
    let stale = cli(&dir, &args, 1).await;
    assert!(serde_json::from_str::<Value>(&stale)
        .unwrap()
        .get("behavior")
        .is_none());
}

#[tokio::test]
async fn a_model_badge_needs_current_cited_evidence() {
    let d = temp("model-status");
    let mut status = exported();
    let row = &mut status["obligations"][0];
    row["mandatory"] = json!(true);
    row["value"] = json!("Counterexample");
    let proof = json!({"scope":"model","method":"decision-table-v1","decision":{"id":"policy","revision":"abc123"},
        "rule":"size","model_digest":format!("sha256:{}","a".repeat(64)),"result":"counterexample","cases":1,
        "assumptions":"First match.","limits":"Table only.",
        "counterexample":{"input":{"large":true},"expected":{"size":15},"actual":{"size":16}}});
    let data = json!({"headSha":status["run"]["commit"],"verdict":status,
        "checks":[{"name":"size","requirementId":"budget","reportOnly":true,"mandatory":true,
        "contractHash":"hash","verdictId":4,"checkedAt":"today","decision":"reject","state":"failed",
        "obligationState":"contradicted","explanation":"Cache stays below 15 GB","modelProofEvidenceId":2,
        "evidenceIds":[2],"evidence":[{"id":2,"artifact_match":true,"collection_status":"complete",
        "observation":{"result":"fail","exit_code":1,"model_proof":proof}}]}]});
    let input = |value: &Value| std::fs::write(d.join("saved.json"), value.to_string()).unwrap();
    let args = ["status", "--input", "saved.json", "--json"];
    input(&data);
    assert_eq!(
        parsed(&cli(&d, &args, 1).await)["obligations"][0]["model_proof"],
        proof
    );
    for (key, value) in [
        ("/headSha", json!("different")),
        ("/checks/0/modelProofEvidenceId", json!(1)),
        (
            "/checks/0/evidence/0/observation/model_proof/decision/revision",
            json!("stale"),
        ),
        ("/checks/0/obligationState", json!("supported")),
        (
            "/checks/0/evidence/0/observation/model_proof/rule",
            json!("other"),
        ),
        ("/checks/0/evidence/0/artifact_match", json!(false)),
    ] {
        let mut changed = data.clone();
        *changed.pointer_mut(key).unwrap() = value;
        input(&changed);
        let row = &parsed(&cli(&d, &args, 1).await)["obligations"][0];
        assert!(
            row["model_proof"].is_null() && row["value"].is_null(),
            "{key}"
        );
    }
}
