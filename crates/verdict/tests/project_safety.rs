use serde_json::Value;
use std::{fs, path::Path, process::Command};

const MAIN: &str = ".verdict/contract.toml";
const CHANGE: &str = ".verdict/changes/extra/contract.toml";

fn command(dir: &Path, args: &[&str], code: i32) -> (String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_verdict"))
        .current_dir(dir)
        .env_remove("OSS_VERDICT_SERVER")
        .env_remove("OSS_VERDICT_TRACKED_LIST")
        .env_remove("OSS_VERDICT_FAIL_FAST")
        .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap())
        .env(
            "OSS_VERDICT_STORE",
            format!(
                "sqlite://{}",
                dir.parent().unwrap().join("proof.db").display()
            ),
        )
        .args(args)
        .output()
        .unwrap();
    let out = String::from_utf8(output.stdout).unwrap();
    let err = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(code), "{args:?}\n{out}\n{err}");
    if !args.contains(&"--json") {
        assert!(!out.contains("oss-verdict"), "{args:?}: {out}");
        assert!(!err.contains("oss-verdict"), "{args:?}: {err}");
    }
    (out, err)
}

fn fixture(root: &Path) -> std::path::PathBuf {
    let d = root.join("app");
    fs::create_dir_all(d.join(CHANGE).parent().unwrap()).unwrap();
    for (path, id, script) in [
        (MAIN, "main", "echo main >> ../ran"),
        (CHANGE, "extra", "echo extra >> ../ran && test -f ../ready"),
    ] {
        fs::write(
            d.join(path),
            format!(
                r#"project="demo"
thread="{id}"
version=1
[[check]]
id="check"
run="{script}"
[[obligation]]
id="works"
claim="The check passes."
falsifier="The check fails."
check="check"
"#
            ),
        )
        .unwrap();
    }
    d
}

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(dir)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgSign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?} {output:?}");
}

fn incomplete(dir: &Path) {
    for op in ["freeze", "run", "show", "status"] {
        for args in [&[op][..], &[op, "--all"]] {
            let (out, err) = command(dir, args, 3);
            assert!(
                out.is_empty() && err.contains("extra"),
                "{args:?}: {out} {err}"
            );
        }
    }
    assert!(!dir.parent().unwrap().join("ran").exists());
}

#[test]
fn a_full_local_freeze_survives_removal_without_git() {
    let root = tempfile::tempdir().unwrap();
    let d = fixture(root.path());
    command(&d, &["freeze"], 0);
    // The freeze alone protects the set, even before a verdict exists.
    let folder = d.join(CHANGE).parent().unwrap().to_owned();
    let backup = root.path().join("backup");
    fs::rename(&folder, &backup).unwrap();
    incomplete(&d);
    command(&d, &["freeze", "--contract", MAIN], 0);
    command(&d, &["run", "--contract", MAIN], 0);
    command(&d, &["show", "--contract", MAIN], 0);
    command(&d, &["status", "--contract", MAIN], 0);
    fs::remove_file(root.path().join("ran")).unwrap();
    incomplete(&d);
    fs::rename(&backup, &folder).unwrap();
    command(&d, &["run"], 1);
    fs::remove_file(root.path().join("ran")).unwrap();
    fs::remove_dir_all(&folder).unwrap();
    incomplete(&d);
}

#[test]
fn git_protects_a_fresh_checkout_even_before_a_local_freeze() {
    let root = tempfile::tempdir().unwrap();
    let d = fixture(root.path());
    git(&d, &["init", "-q", "-b", "main"]);
    git(&d, &["add", "."]);
    git(&d, &["commit", "-qm", "base"]);
    git(&d, &["switch", "-qc", "topic"]);
    git(&d, &["rm", "-qr", ".verdict/changes/extra"]);
    incomplete(&d);
    git(&d, &["commit", "-qm", "drop"]);
    incomplete(&d);
    let (_, err) = command(&d, &["run", "--all", "--base", "main"], 3);
    assert!(err.contains(CHANGE), "{err}");
    git(
        &d,
        &[
            "restore",
            "--source=main",
            "--staged",
            "--worktree",
            "--",
            ".verdict",
        ],
    );
    command(&d, &["freeze"], 0);
    command(&d, &["run", "--all", "--base", "main"], 1);
}

fn read(dir: &Path, args: &[&str], code: i32) -> Value {
    serde_json::from_str(&command(dir, args, code).0).unwrap()
}

fn revision(previous: &Value, next: &Value) {
    assert!(previous["id"].is_number() && next["id"].is_number());
    assert_ne!(previous["id"], next["id"]);
    assert_eq!(next["revises"], previous["id"]);
    assert_eq!(next["revision"], previous["revision"].as_u64().unwrap() + 1);
    for key in ["contract_id", "artifact_digest", "environment_id"] {
        assert_eq!(next[key], previous[key]);
    }
    assert_ne!(
        next["obligations"][0]["evidence_ids"],
        previous["obligations"][0]["evidence_ids"]
    );
}

#[test]
fn no_reuse_refreshes_each_exact_match_and_keeps_the_previous_verdict() {
    let root = tempfile::tempdir().unwrap();
    let d = fixture(root.path());
    let ready = root.path().join("ready");
    let ran = || fs::read_to_string(root.path().join("ran")).unwrap();
    fs::write(&ready, "yes").unwrap();
    command(&d, &["freeze"], 0);
    let first = read(&d, &["run", "--json"], 0);
    assert_eq!(first["decision"], "accept");
    fs::remove_file(&ready).unwrap();
    assert_eq!(read(&d, &["run", "--json"], 0), first);
    assert_eq!(ran(), "main\nextra\n");
    let fresh = read(&d, &["run", "--json", "--no-reuse"], 1);
    assert_eq!(fresh["decision"], "reject");
    assert_eq!(ran(), "main\nextra\nmain\nextra\n");
    for index in [0, 1] {
        revision(
            &first["contracts"][index]["report"],
            &fresh["contracts"][index]["report"],
        );
    }
    assert_eq!(read(&d, &["show", "--json"], 1), fresh);
    assert_eq!(read(&d, &["status", "--json"], 1)["decision"], "reject");
    fs::write(ready, "yes").unwrap();
    let repaired = read(
        &d,
        &["run", "--contract", CHANGE, "--json", "--no-reuse"],
        0,
    );
    revision(&fresh["contracts"][1]["report"], &repaired);
    assert_eq!(repaired["decision"], "accept");
    assert_eq!(read(&d, &["show", "--json"], 0)["decision"], "accept");
    assert_eq!(ran(), "main\nextra\nmain\nextra\nextra\n");
}

#[test]
fn no_reuse_also_works_without_a_previous_verdict() {
    let root = tempfile::tempdir().unwrap();
    let d = fixture(root.path());
    fs::remove_dir_all(d.join(".verdict/changes")).unwrap();
    command(&d, &["freeze"], 0);
    let run = || read(&d, &["run", "--json", "--no-reuse"], 0);
    let first = run();
    assert_eq!(first["revision"], 1);
    revision(&first, &run());
    assert_eq!(
        fs::read_to_string(root.path().join("ran")).unwrap(),
        "main\nmain\n"
    );
}

#[test]
fn public_recovery_uses_the_public_name() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("app");
    fs::create_dir(&dir).unwrap();
    command(&dir, &["init"], 0);
    let text = fs::read_to_string(dir.join(MAIN)).unwrap();
    assert!(!text.contains("oss-verdict"), "{text}");
    let (_, err) = command(&dir, &["run"], 3);
    assert!(err.contains("verdict freeze"), "{err}");
    command(&dir, &["init"], 3);
}
