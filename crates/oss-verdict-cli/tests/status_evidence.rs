//! Saved evidence must keep its relation to the checked revision.
mod common;

use common::*;
use serde_json::{json, Value};

#[tokio::test]
async fn saved_evidence() {
    let dir = temp("saved-evidence");
    let read = async |data: &Value, format: &str, code| {
        let input = json!({"structuredContent":{"sourceChange":{"verdict":data}}});
        std::fs::write(dir.join("status.json"), input.to_string()).unwrap();
        let mut cmd = bin();
        cmd.current_dir(&*dir)
            .args(["status", "--input", "status.json", "--format", format]);
        let r = ran(cmd).await;
        assert_eq!(r.code, code, "{}{}", r.stdout, r.stderr);
        r.stdout
    };
    let mut data = json!({
        "scope":"release","verdict":"passed","summary":"The check passed.",
        "next":null,"running":null,"contract":{"locked":true,"written_by":null,"historical":false},
        "counts":{"passed":1,"fixing":0,"failed":0,"needs_evidence":0,"running":0,"not_run":0},
        "obligations":[{"id":"requirement:one","name":"Cart","status":"passed","result":"accept",
            "claim":null,"value":null,"source":null,"evidence_url":null}],
        "run":{"commit":"abc","current_commit":"abc","out_of_date":false,"ran_at":null},
        "screenshots":[{"id":"a","side":"after","caption":"Cart","binding":"unbound","status":"passed","url":null}],
        "actions":[],"mode":null,"merge":null
    });
    let full = read(&data, "full", 0).await;
    assert!(
        full.contains("Cart [Unbound]") && !full.contains("SCREENSHOTS (1) Passed"),
        "{full}"
    );
    let json = |s: &str| serde_json::from_str::<Value>(s).unwrap();
    assert_eq!(json(&read(&data, "json", 0).await), data);
    data["screenshots"].as_array_mut().unwrap().extend([
        json!({"id":"b","side":"before","caption":"Subtotal","binding":"previous","status":"out_of_date","url":null}),
        json!({"id":"c","side":"after","caption":"Total","binding":"current","status":"passed","url":null})
    ]);
    data["contract"]["historical"] = json!(true);
    read(&data, "text", 3).await;
    assert!(read(&data, "json", 3).await.is_empty());
    data["verdict"] = json!("out_of_date");
    data["previous_result"] = json!("passed");
    data["summary"] = json!("The revision changed.");
    data["run"]["current_commit"] = json!("def");
    data["run"]["out_of_date"] = json!(true);
    assert_eq!(json(&read(&data, "json", 2).await), data);
    for format in ["text", "full"] {
        let view = read(&data, format, 2).await;
        assert!(
            view.contains("Previous result") && view.contains("Passed"),
            "{view}"
        );
        if format == "full" {
            for label in ["Cart [Unbound]", "Subtotal [Previous]", "Total [Current]"] {
                assert!(view.contains(label), "{view}");
            }
        }
    }
    data["previous_result"] = json!("unrecognized");
    let history = read(&data, "text", 2).await;
    assert!(history.contains("These checks apply to a previous revision."));
    data["screenshots"][0]["status"] = json!("out_of_date");
    let full = read(&data, "full", 2).await;
    for caption in ["Cart [Unbound]", "Subtotal [Previous]"] {
        assert!(
            full.lines()
                .any(|line| line.contains(caption) && line.contains("Out of date")),
            "{full}"
        );
    }
    data["screenshots"][0]["binding"] = json!("current");
    let full = read(&data, "full", 2).await;
    assert!(full.contains("Cart [Out of date]") && !full.contains("Cart [Current]"));
}
