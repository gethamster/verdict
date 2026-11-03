//! Verdicts exported as in-toto Statements v1.

use oss_verdict_cli::api::{segment, Api};
use oss_verdict_cli::artifact::Source;
use oss_verdict_cli::contract::{Project, FILE};
use oss_verdict_cli::flow;
use oss_verdict_cli::intoto::{MANIFEST_DIGEST_KEY, PREDICATE_TYPE, STATEMENT_TYPE};
use oss_verdict_cli::render::{output, Format};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "ov-intoto-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(d.join(".oss-verdict")).unwrap();
    std::fs::write(
        d.join(FILE),
        "project = \"p\"\nthread = \"t\"\nversion = 1\n\n[[check]]\nid = \"c\"\nrun = \"true\"\n\n\
         [[obligation]]\nid = \"o1\"\nclaim = \"It works.\"\nfalsifier = \"it fails\"\ncheck = \"c\"\n\n\
         [[obligation]]\nid = \"o2\"\nclaim = \"Optional.\"\nfalsifier = \"it fails\"\ncheck = \"c\"\nmandatory = false\n",
    )
    .unwrap();
    d
}

/// Judge `dir`, then print the stored verdict the way `verdict show --in-toto` does.
async fn shown(api: &Api, dir: &Path, source: Source) -> (Project, Value) {
    let p = Project::load(dir).unwrap();
    flow::run(api, &p, "env-a", source).await.unwrap();
    let r = flow::show(api, &p, "env-a", source).await.unwrap().unwrap();
    let printed = output(&p.contract, &r, Format::InToto);
    (p, serde_json::from_str(&printed).unwrap())
}

#[tokio::test]
async fn in_toto_statement_has_the_v1_shape() {
    let dir = temp("shape");
    let (_, s) = shown(&Api::memory(), &dir, Source::Manifest).await;
    let keys: Vec<&str> = s.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["_type", "predicate", "predicateType", "subject"]);
    assert_eq!(s["_type"], STATEMENT_TYPE);
    assert_eq!(s["_type"], "https://in-toto.io/Statement/v1");
    assert_eq!(s["predicateType"], PREDICATE_TYPE);
    assert!(
        PREDICATE_TYPE.contains("v1"),
        "the type names its major version"
    );
    assert!(s["predicate"].is_object());
    let subject = s["subject"].as_array().unwrap();
    assert!(!subject.is_empty());
    for entry in subject {
        assert!(
            !entry["digest"].as_object().unwrap().is_empty(),
            "every subject has a digest"
        );
    }

    // The binary prints the same shape.
    let out = Command::new(env!("CARGO_BIN_EXE_oss-verdict"))
        .args(["run", "--ephemeral", "--in-toto", "--dir"])
        .arg(&dir)
        .output()
        .unwrap();
    assert!(out.status.success());
    let printed: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(printed["_type"], STATEMENT_TYPE);
    assert_eq!(printed["predicateType"], PREDICATE_TYPE);
    std::fs::remove_dir_all(&dir).unwrap();
}

fn git(dir: &Path, args: &[&str], index: Option<&Path>) -> String {
    let mut c = Command::new("git");
    c.current_dir(dir)
        .args([
            "-c",
            "user.email=t@example.com",
            "-c",
            "user.name=t",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args);
    if let Some(i) = index {
        c.env("GIT_INDEX_FILE", i);
    }
    let out = c.output().unwrap();
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

#[tokio::test]
async fn in_toto_subject_is_recomputable() {
    // In git: the subject is {gitTree}, the tree git itself writes.
    let dir = temp("subject");
    git(&dir, &["init", "-q"], None);
    std::fs::write(dir.join(".gitignore"), "*.log\n").unwrap();
    std::fs::write(dir.join("a.txt"), "one\n").unwrap();
    git(&dir, &["add", "."], None);
    git(&dir, &["commit", "-qm", "init"], None);
    std::fs::write(dir.join("untracked.txt"), "u\n").unwrap();
    std::fs::write(dir.join("ignored.log"), "x\n").unwrap();

    let (_, s) = shown(&Api::memory(), &dir, Source::Auto).await;
    let digest = s["subject"][0]["digest"].as_object().unwrap();
    let scratch = dir.join("..").join(format!(
        "{}.idx",
        dir.file_name().unwrap().to_string_lossy()
    ));
    git(&dir, &["add", "-A"], Some(&scratch));
    let tree = git(&dir, &["write-tree"], Some(&scratch));
    std::fs::remove_file(&scratch).unwrap();
    assert_eq!(digest.len(), 1);
    assert_eq!(
        digest["gitTree"],
        tree.as_str(),
        "anyone can recompute it with git"
    );
    assert!(tree
        .chars()
        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));

    // Outside git: the documented custom key, never the standard sha256 key.
    let plain = temp("subject-plain");
    let (_, s) = shown(&Api::memory(), &plain, Source::Manifest).await;
    let digest = s["subject"][0]["digest"].as_object().unwrap();
    assert!(!digest.contains_key("sha256"));
    let wrapped = s["predicate"]["artifact"]["digest"].as_str().unwrap();
    assert_eq!(
        digest[MANIFEST_DIGEST_KEY],
        wrapped.trim_start_matches("sha256:")
    );
    for d in [dir, plain] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

#[tokio::test]
async fn in_toto_predicate_matches_the_record() {
    let dir = temp("predicate");
    let api = Api::memory();
    let (p, s) = shown(&api, &dir, Source::Manifest).await;
    let pr = &s["predicate"];
    let artifact = pr["artifact"]["digest"].as_str().unwrap();

    let verdict = api
        .get(&format!("/v1/verdicts/local/p/t/1/{}", segment(artifact)))
        .await
        .unwrap()
        .body;
    assert_eq!(pr["verdict"], verdict, "the verdict record, unchanged");
    let contract = api.get("/v1/contracts/local/p/t/1").await.unwrap().body;
    assert_eq!(pr["contract"]["digest"], contract["digest"]);
    assert_eq!(
        (
            &pr["contract"]["tenant"],
            &pr["contract"]["project"],
            &pr["contract"]["thread"],
            &pr["contract"]["version"]
        ),
        (
            &Value::from("local"),
            &Value::from("p"),
            &Value::from("t"),
            &Value::from(1)
        )
    );
    assert_eq!(pr["artifact"]["kind"], "manifest");
    assert_eq!(pr["environment"], "env-a");

    // Every weighed evidence id is present with its stored observation.
    let rows = api
        .get(&format!(
            "/v1/evidence?tenant=local&contract={}&artifact={}",
            contract["id"],
            segment(artifact)
        ))
        .await
        .unwrap()
        .body;
    let weighed: Vec<i64> = verdict["obligations"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|o| {
            o["evidence_ids"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| i.as_i64().unwrap())
        })
        .collect();
    let exported = pr["evidence"].as_array().unwrap();
    assert_eq!(exported.len(), weighed.len());
    assert!(!weighed.is_empty());
    for id in weighed {
        let stored = rows
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == id)
            .unwrap();
        let e = exported.iter().find(|e| e["id"] == id).unwrap();
        for f in [
            "obligation_id",
            "procedure_id",
            "observation",
            "artifact_digest",
            "environment_id",
            "collected_at",
        ] {
            assert_eq!(e[f], stored[f], "evidence {id} field {f}");
        }
    }
    assert_eq!(p.contract.project, "p");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn in_toto_predicate_is_documented() {
    let doc = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/verdict-predicate-v1.md"),
    )
    .unwrap();
    assert!(PREDICATE_TYPE.ends_with("/docs/verdict-predicate-v1.md"));
    assert!(doc.contains(PREDICATE_TYPE));
    let dir = temp("doc");
    let (_, s) = shown(&Api::memory(), &dir, Source::Manifest).await;
    let pr = s["predicate"].as_object().unwrap();
    let mut names: Vec<String> = pr.keys().cloned().collect();
    for section in ["verdict", "contract", "artifact"] {
        names.extend(pr[section].as_object().unwrap().keys().cloned());
    }
    names.extend(pr["evidence"][0].as_object().unwrap().keys().cloned());
    names.extend(
        pr["verdict"]["obligations"][0]
            .as_object()
            .unwrap()
            .keys()
            .cloned(),
    );
    for name in names {
        assert!(
            doc.contains(&format!("`{name}`")),
            "docs/verdict-predicate-v1.md lacks `{name}`"
        );
    }
    for key in ["gitTree", MANIFEST_DIGEST_KEY] {
        assert!(
            doc.contains(&format!("`{key}`")),
            "digest key {key} undocumented"
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
