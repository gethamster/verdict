//! Test the installed command surface with saved data and local adapters.
mod common;

use common::*;
use oss_verdict_cli::contract::FILE;
use serde_json::{json, Value};
use std::fs;
use std::path::Path;

async fn invoke(d: &Path, args: &[&str], expected: i32) -> String {
    let mut cmd = bin();
    cmd.current_dir(d).args(args);
    let r = ran(cmd).await;
    assert_eq!(r.code, expected, "{args:?}\n{}\n{}", r.stdout, r.stderr);
    r.stdout
}

fn save(dir: &Path, name: &str, value: Value) {
    fs::write(dir.join(name), value.to_string()).unwrap()
}
fn capture(cases: Value) -> Value {
    json!({"artifact":"revision A","adapter":"example/1","environment":"test","cases":cases})
}
fn example(input: Value, output: Value) -> Value {
    json!({"input":input,"observations":[output,output]})
}

#[tokio::test]
async fn compare_is_order_independent_and_reports_a_short_example() {
    let d = temp("before-after");
    let x = json!({"count":1,"title":"a"});
    let y = json!({"count":2,"title":"a"});
    let z = json!({"count":2,"title":"a","new":null});
    let left = capture(json!([
        example(json!([2, 2]), x.clone()),
        example(json!([]), y.clone()),
        example(json!([4]), x.clone()),
        example(json!(1), y.clone())
    ]));
    let right = capture(json!([
        example(json!([]), y.clone()),
        example(json!([4]), y.clone()),
        example(json!(1), z),
        example(json!([2, 2]), y.clone())
    ]));
    save(&d, "a", left);
    save(&d, "b", right);
    let output = invoke(&d, &["compare", "a", "b", "--json"], 0).await;
    let report: Value = serde_json::from_str(&output).unwrap();
    assert!(report.get("decision").is_none());
    assert_eq!(report["changed"], 3);
    assert_eq!(report["unchanged"], 1);
    let group = &report["groups"][0];
    assert_eq!(group["count"], 2);
    let i = group["example_index"].as_u64().unwrap() as usize;
    assert_eq!(report["differences"][i]["input"], json!([4]));
    assert_eq!(report["differences"][i]["before"], json!({"count":1}));
    assert!(invoke(&d, &["compare", "a", "b"], 0)
        .await
        .contains("3 changed"));
}

#[tokio::test]
async fn unresolved_cases_do_not_become_changes_or_matches() {
    let d = temp("unstable");
    let a = example(json!(1), json!({"x":0}));
    let b = example(json!(2), json!({"x":0}));
    let c = example(json!(3), json!({"x":0}));
    let e = example(json!(4), json!({"x":0}));
    let mut unstable = b.clone();
    unstable["observations"][0]["x"] = json!(1);
    let mut partial = c.clone();
    partial["observations"].as_array_mut().unwrap().pop();
    save(&d, "a", capture(json!([a, b, c])));
    save(&d, "b", capture(json!([unstable, partial, e])));
    let v: Value =
        serde_json::from_str(&invoke(&d, &["compare", "a", "b", "--json"], 2).await).unwrap();
    assert_eq!(v["compared"], 0);
    assert_eq!(v["unresolved"].as_array().unwrap().len(), 4);
    assert_eq!(v["unresolved"][0]["reason"], "only_before");
    assert_eq!(v["unresolved"][3]["reason"], "only_after");
}

#[tokio::test]
async fn refuse_duplicate_ambiguous_and_incompatible_data() {
    let d = temp("invalid");
    let x = example(json!("x"), json!({"x":0}));
    let a = capture(json!([x]));
    save(&d, "a", a.clone());
    for key in ["adapter", "environment"] {
        let mut other = a.clone();
        other[key] = json!("different");
        save(&d, "b", other);
        invoke(&d, &["compare", "a", "b"], 3).await;
    }
    for case in [
        json!([x, x]),
        json!([example(json!(9007199254740993u64), json!({"x":0}))]),
    ] {
        save(&d, "b", capture(case));
        invoke(&d, &["compare", "a", "b"], 3).await;
    }
    fs::write(
        d.join("b"),
        a.to_string()
            .replace(r#""input":"x""#, r#""input":"x","input":"x""#),
    )
    .unwrap();
    invoke(&d, &["compare", "a", "b"], 3).await;
    save(&d, "b", capture(json!([])));
    invoke(&d, &["compare", "b", "b"], 3).await;
}

#[cfg(unix)]
#[tokio::test]
async fn explicit_probe_uses_one_argument_and_replays_each_subject() {
    use std::os::unix::fs::PermissionsExt;
    let d = temp("probe");
    let path = d.join("test probe");
    fs::write(
        &path,
        r#"#!/bin/sh
set -eu
test $# = 1
test -z "${OSS_VERDICT_STORE-}"
echo "$1" >> seen
printf '[{"input":"open","output":{"revision":"%s"}}]\n' "$1"
"#,
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    let mut cmd = bin();
    cmd.current_dir(&*d)
        .args([
            "compare",
            "one raw",
            "two",
            "--probe",
            "test probe",
            "--json",
        ])
        .env("OSS_VERDICT_STORE", "memory");
    let r = ran(cmd).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        fs::read_to_string(d.join("seen")).unwrap(),
        "one raw\none raw\ntwo\ntwo\n"
    );
    assert_eq!(
        serde_json::from_str::<Value>(&r.stdout).unwrap()["changed"],
        1
    );
    fs::write(&path, "#!/bin/sh\necho '[[1,{\"v\":1}]]'\n").unwrap();
    invoke(&d, &["compare", "a", "b", "--probe", "test probe"], 3).await;
    fs::write(&path, "#!/bin/sh\nexit 1\n").unwrap();
    invoke(&d, &["compare", "a", "b", "--probe", "test probe"], 3).await;
}

#[tokio::test]
async fn release_labels_explain_the_failure_but_never_skip_it() {
    let d = temp("release");
    let server = serve(mem_app()).await;
    let contract = checks_text(&[("behavior", "true"), ("pin", "false")]).replace(
        "check = \"pin\"",
        "check = \"pin\"\napplicability = \"release\"\nscope = \"January\"",
    );
    fs::write(d.join(FILE), &contract).unwrap();
    assert!(invoke(&d, &["validate"], 0).await.contains("January"));
    invoke(&d, &["freeze", "--server", &server], 0).await;
    let text = invoke(&d, &["run", "--server", &server], 1).await;
    assert!(
        text.contains("for `January` is contradicted.") && text.contains("1 of 1 mandatory"),
        "{text}"
    );
    let s = invoke(&d, &["status", "--format", "full", "--server", &server], 1).await;
    assert!(s.contains("January") && s.contains("release"));
    fs::write(d.join(FILE), contract.replace("January", "February")).unwrap();
    invoke(&d, &["run", "--server", &server], 3).await;
}

#[tokio::test]
async fn linking_requires_a_distinct_accepted_repair_and_is_safe_to_retry() {
    let d = temp("repair");
    let server = serve(mem_app()).await;
    fs::write(d.join(FILE), checks_text(&[("works", "test -f ok")])).unwrap();
    invoke(&d, &["freeze", "--server", &server], 0).await;
    fs::write(d.join("ok"), "1").unwrap();
    invoke(&d, &["run", "--server", &server], 0).await;
    let repair = ["run", "--server", &server, "--fixes", "1"];
    invoke(&d, &repair, 3).await;
    fs::remove_file(d.join("ok")).unwrap();
    invoke(&d, &repair, 1).await;
    let rate = ["rate", "--server", &server, "--window-days", "0", "--json"];
    let result: Value = serde_json::from_str(&invoke(&d, &rate, 0).await).unwrap();
    assert_eq!(result["follow_up"]["unknown"], 1);
    assert_eq!(result["boomerangs"], 0);
    fs::write(d.join("ok"), "2").unwrap();
    invoke(&d, &repair, 0).await;
    invoke(&d, &repair, 0).await;
    let result: Value = serde_json::from_str(&invoke(&d, &rate, 0).await).unwrap();
    assert_eq!(result["follow_up"]["unknown"], 1);
    assert_eq!(result["follow_up"]["corrected"], 1);
    assert_eq!(result["follow_up"]["coverage"], 0.5);
    let result: Value =
        serde_json::from_str(&invoke(&d, &["rate", "--server", &server, "--json"], 0).await)
            .unwrap();
    assert_eq!(result["pending"], 2);
    assert_eq!(result["came_back"], 1);
    assert!(result["follow_up"]["lower"].is_null());
    invoke(&d, &["run", "--fixes", "1", "--store", "memory"], 3).await;
}

#[tokio::test]
async fn positional_records_are_invalid_but_inputs_keep_their_shape() {
    let d = temp("named-only");
    let out = json!({"ok":true});
    let nested = json!([[1], 2]);
    let full = capture(json!([
        example(nested.clone(), out.clone()),
        example(json!([1, 2]), out.clone())
    ]));
    save(&d, "a", full.clone());
    for bad in [
        json!(["revision A", "example/1", "test", full["cases"]]),
        capture(json!([[nested, [out, out]]])),
    ] {
        save(&d, "b", bad);
        invoke(&d, &["compare", "a", "b"], 3).await;
    }
    let mut other = full;
    other["cases"][0]["observations"] = json!([{"ok":false},{"ok":false}]);
    save(&d, "b", other);
    let report: Value =
        serde_json::from_str(&invoke(&d, &["compare", "a", "b", "--json"], 0).await).unwrap();
    assert_eq!(report["differences"][0]["input"], nested);
    assert_eq!(report["unchanged"], 1);
}

#[tokio::test]
async fn expectations_expose_stale_results_and_noise_stays_unresolved() {
    let d = temp("catalog");
    let stable = |matches: bool| {
        example(
            json!("release"),
            json!({"answer":"old","matches_catalog":matches}),
        )
    };
    let noisy = json!({"input":"clock","observations":[{"answer":"old","elapsed":1},{"answer":"old","elapsed":2}]});
    save(&d, "before", capture(json!([stable(true), noisy])));
    save(&d, "after", capture(json!([stable(false), noisy])));
    let r: Value =
        serde_json::from_str(&invoke(&d, &["compare", "before", "after", "--json"], 2).await)
            .unwrap();
    assert_eq!(
        r["differences"],
        json!([{"input":"release","before":{"matches_catalog":true},"after":{"matches_catalog":false}}])
    );
    assert_eq!(r["unresolved"][0]["input"], "clock");
    assert_eq!(
        r["unresolved"][0]["reason"],
        "missing_or_inconsistent_output"
    );
}

#[tokio::test]
async fn rate_shows_new_work_immediately_without_promoting_silence() {
    let dir = temp("recent");
    let server = serve(mem_app()).await;
    let run = |cmd: &'static str| [cmd, "--server", server.as_str()];
    fs::write(dir.join(FILE), checks_text(&[("ready", "true")])).unwrap();
    let report = invoke(&dir, &run("rate"), 0).await;
    assert!(report.contains("No accepted files") && !report.contains("0.0%"));
    invoke(&dir, &run("freeze"), 0).await;
    fs::write(dir.join("version"), "a").unwrap();
    invoke(&dir, &run("run"), 0).await;
    let r = invoke(&dir, &run("rate"), 0).await;
    assert!(
        r.contains("Time since acceptance")
            && r.contains("Correction report       None")
            && r.contains("Unknown"),
        "{r}"
    );
    assert!(!r.contains("Trace linking") && r.lines().count() == 3);
    invoke(&dir, &["outcome", "1", "clean", "--server", &server], 0).await;
    let r = invoke(&dir, &run("rate"), 0).await;
    assert!(
        r.contains("Last clean check") && r.contains("under a minute after acceptance"),
        "{r}"
    );
    fs::write(dir.join("version"), "b").unwrap();
    invoke(&dir, &["run", "--fixes", "1", "--server", &server], 0).await;
    let r = invoke(&dir, &run("rate"), 0).await;
    assert!(
        r.contains("1 of 2")
            && r.contains("First correction report")
            && r.contains("50%")
            && r.contains("#1")
            && !r.contains("Last clean check"),
        "{r}"
    );
    let latest = invoke(&dir, &["rate", "--last", "1", "--server", &server], 0).await;
    assert!(
        latest.contains("Correction report       None") && latest.contains("All files, all time")
    );
    let a = invoke(
        &dir,
        &["rate", "--window-days", "7", "--server", &server],
        0,
    )
    .await;
    assert!(a.contains("Below the minimum age") && a.contains("--window-days 0"));
    let r = invoke(&dir, &["rate", "--json", "--server", &server], 0).await;
    let mut json: Value = serde_json::from_str(&r).unwrap();
    assert_eq!(json["so_far"]["rate"], 0.5);
    assert_eq!(json["window_days"], 7);
    assert_eq!(json["pending"], 2);
    assert!(json["rate"].is_null());
    json.as_object_mut().unwrap().remove("so_far");
    let old = serde_json::from_value(json).unwrap();
    assert!(oss_verdict_cli::render::boomerang_rate(&old).contains("Below the minimum age"));
}

#[tokio::test]
async fn json_shortcut_writes_one_object_and_keeps_drafts_distinct() {
    let dir = temp("json-shortcut");
    let server = serve(mem_app()).await;
    let report = |cmd| [cmd, "--server", server.as_str(), "--json"];
    fs::write(dir.join(FILE), checks_text(&[("ready", "true")])).unwrap();
    let draft = invoke(&dir, &["status", "--server", &server], 2).await;
    assert!(draft.contains("Contract not frozen") && draft.contains("oss-verdict freeze"));
    let draft: Value = serde_json::from_str(&invoke(&dir, &report("status"), 2).await).unwrap();
    assert_eq!(draft["verdict"], "no_contract");
    assert_eq!(draft["contract"]["locked"], false);
    invoke(&dir, &["freeze", "--server", &server], 0).await;
    for cmd in ["run", "show", "status", "rate"] {
        let got: Value = serde_json::from_str(&invoke(&dir, &report(cmd), 0).await).unwrap();
        assert!(got.is_object());
        if cmd != "rate" {
            let old: Value = serde_json::from_str(
                &invoke(&dir, &[cmd, "--server", &server, "--format", "json"], 0).await,
            )
            .unwrap();
            assert_eq!(got, old, "{cmd}");
        }
    }
    for args in [
        &["show", "--checks", "--json"][..],
        &["run", "--all", "--json"],
        &["status", "--format", "full", "--json"],
    ] {
        assert!(invoke(&dir, args, 3).await.is_empty());
    }
}

#[cfg(unix)]
#[tokio::test]
async fn discovery_shares_only_observations_and_never_overwrites_a_report() {
    use std::os::unix::fs::PermissionsExt;
    let d = temp("discovery-review");
    for name in ["before", "after"] {
        let path = d.join(name);
        fs::write(
            &path,
            r#"#!/bin/sh
read -r input
echo ran >> calls
if env | grep -q '^VERDICT_REVIEW_OUTPUT='; then echo leaked; exit 7; fi
echo 'private diagnostic' >&2
if [ "$input" = '{}' ] && [ "$(basename "$0")" = after ]; then echo refused; exit 3; fi
echo ok
"#,
        )
        .unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let slot = d.join("review.json");
    let start = || {
        let mut c = bin();
        c.current_dir(&*d)
            .env("VERDICT_REVIEW_OUTPUT", &slot)
            .args([
                "discover",
                "before",
                "after",
                "--capture-exit",
                "--attach",
                "--json",
                "--revisions",
                &"1".repeat(40),
                &"2".repeat(40),
            ]);
        c
    };
    assert_eq!(ran(start()).await.code, 3);
    assert!(!d.join("calls").exists());
    fs::write(&slot, "").unwrap();
    let res = ran(start()).await;
    assert_eq!(res.code, 0, "{}", res.stderr);
    let report: Value = serde_json::from_str(&res.stdout).unwrap();
    assert_eq!(
        report["proposals"][0]["after"],
        json!({"stdout":"refused\n","exit_code":3})
    );
    assert!(!res.stdout.contains("private diagnostic"));
    let bytes = fs::read(&slot).unwrap();
    let attached: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(attached["differences"], report["differences"]);
    assert_eq!(attached["changed"], 1);
    assert!(attached.get("proposals").is_none());
    assert_eq!(ran(start()).await.code, 3);
    assert_eq!(fs::read(&slot).unwrap(), bytes);
    assert_eq!(
        fs::read_to_string(d.join("calls")).unwrap().lines().count(),
        48
    );
}
