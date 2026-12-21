//! Derive a proposal, freeze it separately, and recheck the same rule.
mod common;
use common::*;
use serde_json::{json, Value};
use std::{fs, path::Path};

async fn invoke(dir: &Path, args: &[&str], code: i32) -> String {
    let mut c = bin();
    c.current_dir(dir).args(args).env(
        "OSS_VERDICT_STORE",
        format!(
            "sqlite://{}",
            dir.parent().unwrap().join("test.db").display()
        ),
    );
    let result = ran(c).await;
    assert_eq!(
        result.code, code,
        "{args:?} {} {}",
        result.stderr, result.stdout
    );
    result.stdout
}

#[tokio::test]
async fn frozen_rule_rejects_a_counterexample_and_survives_a_model_repair() {
    let root = temp("derive");
    let dir = root.join("app");
    let d = dir.as_path();
    fs::create_dir_all(d.join(".verdict")).unwrap();
    let file = d.join(".verdict/contract.toml");
    fs::write(
        &file,
        r#"
project="test"
thread="choice"
author="First reviewer"
version=1
[[check]]
id="smoke"
run="echo PASS"
expect="PASS"
[[obligation]]
id="smoke"
claim="Run the smoke test."
falsifier="The smoke test fails."
check="smoke"
"#,
    )
    .unwrap();
    let decision = json!({"id":"account","revision":"r1","standing":"accepted","rules":[
        {"id":"access","claim":"Only select the team account with permission.","if_output":{"account":"team"},"requires":{"allow":true}}
    ]});
    let mut table = json!({"rules":[{"when":{"connection":""},"then":{"account":"team"}}],"otherwise":{"account":"none"}});
    fs::write(d.join("decision.json"), decision.to_string()).unwrap();
    let save = |t: &Value| fs::write(d.join("model.json"), t.to_string()).unwrap();
    save(&table);
    let args = [
        "derive",
        "decision.json",
        "--contract",
        ".verdict/contract.toml",
        "--model",
        "model.json",
        "--format",
        "toml",
    ];
    let proposal = invoke(d, &args, 0).await;
    assert!(!proposal.contains("First reviewer"));
    assert!(fs::read_to_string(&file)
        .unwrap()
        .contains("First reviewer"));
    fs::write(&file, proposal).unwrap();
    fs::write(d.join(".gitattributes"), "model.json text eol=crlf\n").unwrap();
    fs::write(d.join("model.json"), format!("{table}\r\n")).unwrap();
    git_repo(d);
    let opt = ["--contract", ".verdict/contract.toml"];
    invoke(d, &["freeze", opt[0], opt[1]], 0).await;
    let run = ["run", opt[0], opt[1], "--no-reuse"];
    let status = ["status", opt[0], opt[1], "--json"];
    invoke(d, &run, 1).await;
    let result: Value = serde_json::from_str(&invoke(d, &status, 1).await).unwrap();
    let proof = &result["obligations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "access")
        .unwrap()["model_proof"];
    assert_eq!(proof["result"], "counterexample");
    assert_eq!(proof["counterexample"]["input"], json!({"connection":""}));
    assert_eq!(proof["counterexample"]["actual"], json!({"account":"team"}));
    table["rules"][0]["when"]["allow"] = json!(true);
    save(&table);
    // The checkout can change after a rejection. Rebuild the historical
    // proof from the commit, never from the current decision table.
    invoke(d, &["show", opt[0], opt[1], "--commit", "HEAD"], 1).await;
    save(&table);
    invoke(d, &run, 0).await;
    let result: Value = serde_json::from_str(&invoke(d, &status, 0).await).unwrap();
    let row = result["obligations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "access")
        .unwrap();
    assert_eq!(row["model_proof"]["result"], "verified");
    assert_ne!(row["model_proof"]["model_digest"], proof["model_digest"]);
    assert_eq!(
        row["model_proof"]["decision_digest"],
        proof["decision_digest"]
    );
    table["rules"] = json!([]);
    save(&table);
    invoke(d, &run, 2).await;
    fs::write(d.join("model.json"), "Model verified").unwrap();
    invoke(d, &run, 3).await;
    fs::write(d.join("decision.json"), decision.to_string() + "\n").unwrap();
    save(&table);
    invoke(d, &run, 3).await;
}

#[tokio::test]
async fn conditions_and_rows_must_be_named_and_jointly_satisfiable() {
    let root = temp("decision-schema");
    let dir = root.join("checkout");
    fs::create_dir(&dir).unwrap();
    let rule = json!({"id":"a","claim":"Choose only when allowed.","if_output":{"choice":"a"},"requires":{"allowed":true}});
    let mut decision = json!({"id":"select","revision":"v1","standing":"accepted","rules":[rule]});
    let write = |value: &Value| fs::write(dir.join("decision.json"), value.to_string()).unwrap();
    write(&decision);
    for model in [
        json!([[],{"choice":"a"}]),
        json!({"rules":[[{"allowed":true},{"choice":"a"}]],"otherwise":{}}),
    ] {
        fs::write(dir.join("table.json"), model.to_string()).unwrap();
        invoke(&dir, &["prove", "decision.json", "table.json"], 3).await;
    }
    decision["rules"].as_array_mut().unwrap().push(Value::Null);
    for output in [json!({"choice":"a"}), json!({"choice":"a","extra":true})] {
        decision["rules"][1] = json!({"id":"b","claim":"Select a when denied.","if_output":output, "requires":{"allowed":false}});
        write(&decision);
        invoke(&dir, &["derive", "decision.json"], 3).await;
    }
}

#[tokio::test]
async fn a_large_counterexample_is_not_duplicated_in_the_output_tail() {
    let root = temp("large-proof");
    let dir = root.join("app");
    fs::create_dir(&dir).unwrap();
    let rules:Vec<_>=(0..18).map(|i|json!({"id":format!("case-{i}"),"claim":"Allow the request.","when":{"case":i},"expect":{"ok":true}})).collect();
    let out: serde_json::Map<String, Value> = (0..32)
        .map(|i| (format!("key{i}"), json!("x".repeat(1024))))
        .collect();
    fs::write(
        dir.join("decision.json"),
        json!({"id":"requests","revision":"v1","standing":"accepted","rules":rules}).to_string(),
    )
    .unwrap();
    fs::write(
        dir.join("table.json"),
        json!({"rules":[],"otherwise":out}).to_string(),
    )
    .unwrap();
    fs::write(dir.join("base.toml"), checks_text(&[("smoke", "true")])).unwrap();
    let proposal = invoke(
        &dir,
        &[
            "derive",
            "decision.json",
            "--model",
            "table.json",
            "--contract",
            "base.toml",
            "--format",
            "toml",
        ],
        0,
    )
    .await;
    fs::write(dir.join("next.toml"), proposal).unwrap();
    git_repo(&dir);
    invoke(&dir, &["freeze", "--contract", "next.toml"], 0).await;
    invoke(&dir, &["run", "--contract", "next.toml", "--json"], 1).await;
    let results: Value = serde_json::from_str(
        &invoke(&dir, &["status", "--contract", "next.toml", "--json"], 1).await,
    )
    .unwrap();
    assert_eq!(results["counts"]["failed"], 18);
}
