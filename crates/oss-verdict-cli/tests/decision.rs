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
