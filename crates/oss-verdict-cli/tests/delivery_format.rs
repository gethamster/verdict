//! Protect callers that read individual verdict records from a multi-contract run.
mod common;

use common::{bin, ran, sh_path, temp};
use serde_json::Value;
use std::fs;

#[tokio::test]
async fn records_match_selected_contracts() {
    for folder in [".verdict", ".oss-verdict"] {
        let dir = temp("delivery");
        let records = temp("records");
        let store = format!("sqlite://{}", sh_path(&records.join("records.db")));
        let contracts = [
            (format!("{folder}/contract.toml"), "main", "true", "accept"),
            (
                format!("{folder}/changes/retry/contract.toml"),
                "retry",
                "false",
                "reject",
            ),
        ];
        let call = |args: &[&str]| {
            let mut command = bin();
            command
                .current_dir(&*dir)
                .env("OSS_VERDICT_STORE", &store)
                .args(args);
            ran(command)
        };
        for (file, thread, check, _) in &contracts {
            let path = dir.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(
                path,
                format!(
                    r#"project = "api"
thread = "{thread}"
version = 1
[[check]]
id = "response"
run = "{check}"
[[obligation]]
id = "response"
claim = "The response matches the request."
falsifier = "The response differs."
check = "response"
"#
                ),
            )
            .unwrap();
        }
        let freeze = call(&["freeze", "--all"]).await;
        assert_eq!(freeze.code, 0, "{}", freeze.stderr);
        for action in ["run", "show"] {
            let report = call(&[action, "--all", "--format", "json"]).await;
            assert_eq!(report.code, 1, "{}", report.stderr);
            assert_eq!(
                report.stdout.lines().collect::<Vec<_>>(),
                ["local/api/main v1 accept", "local/api/retry v1 reject"]
            );
            let mut messages = Vec::new();
            let mut rest = report.stderr.as_str();
            while let Some(start) = rest.find('{') {
                let mut stream =
                    serde_json::Deserializer::from_str(&rest[start..]).into_iter::<Value>();
                if let Some(Ok(value)) = stream.next() {
                    rest = &rest[start + stream.byte_offset()..];
                    if value.get("decision").is_some() && value.get("obligations").is_some() {
                        messages.push(value);
                    }
                } else {
                    rest = &rest[start + 1..];
                }
            }
            assert_eq!(messages.len(), contracts.len(), "{}", report.stderr);
            for (msg, (file, _, _, decision)) in messages.iter().zip(&contracts) {
                let saved = call(&["show", "--contract", file, "--json"]).await;
                assert_eq!(saved.code, i32::from(*decision == "reject"));
                assert_eq!(msg["decision"], *decision);
                assert_eq!(msg, &serde_json::from_str::<Value>(&saved.stdout).unwrap());
                assert_eq!(msg["artifact_digest"], messages[0]["artifact_digest"]);
            }
        }
    }
}
