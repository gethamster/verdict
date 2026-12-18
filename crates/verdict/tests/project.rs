use serde_json::Value;
use std::{fs, process::Command};

fn invoke(d: &std::path::Path, args: &[&str], code: i32) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_verdict"))
        .current_dir(d)
        .args(args)
        .env_remove("OSS_VERDICT_SERVER")
        .env(
            "OSS_VERDICT_STORE",
            format!(
                "sqlite://{}",
                d.parent().unwrap().join("records.db").display()
            ),
        )
        .output()
        .unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(
        out.status.code(),
        Some(code),
        "{args:?}\n{stdout}\n{stderr}"
    );
    if !args.contains(&"--json") {
        assert!(!stdout.contains("oss-verdict"), "{args:?}: {stdout}");
        assert!(!stderr.contains("oss-verdict"), "{args:?}: {stderr}");
    }
    stdout
}

#[test]
fn project_decision() {
    let t = tempfile::tempdir().unwrap();
    let d = t.path().join("api");
    fs::create_dir_all(&d).unwrap();
    let cmd = |args: &[&str], code| invoke(&d, args, code);
    for args in [&["--help"][..], &["skill"], &["demo"], &["run", "--help"]] {
        cmd(args, 0);
    }
    cmd(&["init"], 0);
    let file = ".verdict/contract.toml";
    let named = ".verdict/changes/retry/contract.toml";
    let text = |thread: &str, run: &str| {
        format!(
            r#"project="api"
thread="{thread}"
version=1
[[check]]
id="check"
run="{run}"
[[obligation]]
id="response"
claim="The response is correct."
falsifier="The response is incorrect."
check="check"
"#
        )
    };
    fs::write(d.join(file), text("main", "true")).unwrap();
    cmd(&["freeze"], 0);
    cmd(&["run"], 0);
    fs::create_dir_all(d.join(named).parent().unwrap()).unwrap();
    fs::write(d.join(named), text("retry", "test -f fixed")).unwrap();
    cmd(&["run"], 3);
    cmd(&["validate"], 0);
    cmd(&["freeze"], 0);
    for (code, decision) in [(1, "reject"), (0, "accept")] {
        if code == 0 {
            fs::write(d.join("fixed"), "done").unwrap();
        }
        for action in ["run", "show", "status"] {
            let plain = cmd(&[action], code);
            assert!(
                plain.contains(&decision.to_uppercase())
                    && plain.contains("retry")
                    && plain.contains("main"),
                "{plain}"
            );
            let body: Value = serde_json::from_str(&cmd(&[action, "--json"], code)).unwrap();
            assert_eq!(body["decision"], decision);
            assert_eq!(body["contracts"].as_array().unwrap().len(), 2);
            cmd(&[action, "--contract", file], 0);
        }
    }
}
