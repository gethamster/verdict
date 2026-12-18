//! Exercise the first run, the next change and the comparison through the CLI.
mod common;
use common::*;
use oss_verdict_cli::contract::FILE;
use serde_json::{json, Value};
use std::{fs, path::Path};

async fn command(dir: &Path, args: &[&str], code: i32) -> Ran {
    let mut cmd = bin();
    cmd.current_dir(dir).args(args);
    let r = ran(cmd).await;
    assert_eq!(r.code, code, "{args:?}\n{}\n{}", r.stdout, r.stderr);
    r
}

#[tokio::test]
async fn empty_test() {
    for script in ["", "  \t "] {
        let d = temp("no-tests");
        let package = json!({"scripts":{"test":script,"typecheck":"true"}});
        fs::write(d.join("package.json"), package.to_string()).unwrap();
        let r = command(&d, &["init"], 0).await;
        assert!(r.stderr.contains("test command"), "{}", r.stderr);
        let validation = command(&d, &["validate"], 0).await;
        assert!(validation.stderr.contains("test command"));
        let r = command(&d, &["run", "--store", "memory", "--json"], 1).await;
        assert_eq!(
            serde_json::from_str::<Value>(&r.stdout).unwrap()["decision"],
            "reject"
        );
    }
}

#[tokio::test]
async fn existing_paths() {
    let d = temp("existing-contract");
    fs::write(d.join(FILE), "preserve this file").unwrap();
    command(&d, &["init"], 3).await;
    assert_eq!(
        fs::read_to_string(d.join(FILE)).unwrap(),
        "preserve this file"
    );
    #[cfg(unix)]
    for name in [FILE, ".oss-verdict/.gitignore"] {
        let d = temp("existing-link");
        let missing = d.join("missing");
        std::os::unix::fs::symlink(&missing, d.join(name)).unwrap();
        let mut cmd = bin();
        cmd.current_dir(&*d).arg("init");
        let result = ran(cmd).await;
        assert!(!missing.exists(), "init wrote through {name}");
        assert!(d.join(name).is_symlink());
        if name == FILE {
            assert_eq!(result.code, 3);
        }
    }
}

#[tokio::test]
async fn selection() {
    let d = temp("selection");
    let records = temp("store");
    let store = format!("sqlite://{}", records.join("db").display());
    let contract = |thread: &str, run: &str| {
        format!(
            r#"project = "api"
thread = "{thread}"
version = 1
[[check]]
id = "check"
run = "{run}"
[[obligation]]
id = "response"
claim = "The request succeeds."
falsifier = "The request fails."
check = "check"
"#
        )
    };
    let file = ".oss-verdict/changes/retry/contract.toml";
    fs::write(d.join(FILE), contract("main", "exit 0")).unwrap();
    let one = command(&d, &["validate"], 0).await;
    assert!(!one.stderr.contains("--all"));
    fs::create_dir_all(d.join(file).parent().unwrap()).unwrap();
    fs::write(d.join(file), contract("retry", "exit 1")).unwrap();
    for action in ["validate", "freeze", "run", "show", "status"] {
        let mut args = vec![action];
        if action != "validate" {
            args.extend(["--store", &store]);
        }
        let json = matches!(action, "run" | "show" | "status");
        if json {
            args.push("--json");
        }
        let r = command(&d, &args, 0).await;
        assert!(r.stderr.contains("--all"), "{action} {}", r.stderr);
        if json {
            serde_json::from_str::<Value>(&r.stdout).unwrap();
        }
    }
    command(&d, &["freeze", "--all", "--store", &store], 0).await;
    let all = command(&d, &["run", "--all", "--store", &store], 1).await;
    assert!(all.stdout.contains("main v1 accept"));
    assert!(all.stdout.contains("retry v1 reject"));
    let named = command(
        &d,
        &["status", "--contract", file, "--store", &store, "--json"],
        1,
    )
    .await;
    assert!(!named.stderr.contains("--all"));
    assert_eq!(
        serde_json::from_str::<Value>(&named.stdout).unwrap()["verdict"],
        "failed"
    );
}

#[tokio::test]
async fn transitions() {
    let d = temp("changes");
    for (name, outcomes) in [
        ("before", ["New"; 3]),
        ("after", ["Replay", "Mismatch", "Replay"]),
    ] {
        let cases: Vec<_> = outcomes
            .iter()
            .enumerate()
            .map(|(i, result)| {
                let out = json!({"result":result});
                json!({"input":i,"observations":[out,out]})
            })
            .collect();
        let data = json!({"artifact":name,"environment":"local","adapter":"store","cases":cases});
        fs::write(d.join(name), data.to_string()).unwrap();
    }
    let text = command(&d, &["compare", "before", "after"], 0).await.stdout;
    assert!(
        text.contains("Replay") && text.contains("Mismatch"),
        "{text}"
    );
    let r = command(&d, &["compare", "before", "after", "--json"], 0).await;
    let report: Value = serde_json::from_str(&r.stdout).unwrap();
    assert_eq!(report["differences"].as_array().unwrap().len(), 3);
    assert_eq!(report["groups"].as_array().unwrap().len(), 1);
    assert_eq!(report["groups"][0]["count"], 3);
}
