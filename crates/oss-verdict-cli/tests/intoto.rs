//! `--in-toto`: the statement's shape, its subject, and its predicate.

mod common;

use common::*;
use oss_verdict_cli::api::Api;
use oss_verdict_cli::artifact::Source;
use oss_verdict_cli::flow::{self, Report};
use oss_verdict_cli::intoto::{statement, MANIFEST_DIGEST_KEY, PREDICATE_TYPE, STATEMENT_TYPE};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;

const DOC: &str = include_str!("../../../docs/verdict-predicate-v1.md");

async fn judged(api: &Api, dir: &Path, run: &str, source: Source) -> Report {
    let p = project(dir, 1, "It works.", run);
    flow::run(api, &p, &opts("env-a", source)).await.unwrap()
}

fn keys(v: &Value) -> BTreeSet<String> {
    v.as_object().unwrap().keys().cloned().collect()
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|s| s.to_string()).collect()
}

#[tokio::test]
async fn in_toto_statement_has_the_v1_shape() {
    let dir = temp("shape");
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    git_repo(&dir);
    let s = statement(&judged(&Api::memory(), &dir, "true", Source::Auto).await);
    assert_eq!(
        keys(&s),
        set(&["_type", "subject", "predicateType", "predicate"])
    );
    assert_eq!(s["_type"], STATEMENT_TYPE);
    assert_eq!(s["predicateType"], PREDICATE_TYPE);
    let subject = s["subject"].as_array().unwrap();
    assert_eq!(subject.len(), 1);
    assert_eq!(subject[0]["name"], "p");
    assert_eq!(keys(&subject[0]["digest"]), set(&["gitTree"]));
    let tree = subject[0]["digest"]["gitTree"].as_str().unwrap();
    assert!(
        tree.len() == 40
            && tree
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    );
    assert_eq!(
        keys(&s["predicate"]),
        set(&["verdict", "contract", "evidence", "artifact"])
    );

    // The binary prints the same statement.
    let mut c = bin();
    c.args(["run", "--ephemeral", "--quiet", "--in-toto", "--dir"])
        .arg(&dir);
    let r = ran(c).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    let printed: Value = serde_json::from_str(&r.stdout).unwrap();
    assert_eq!(printed["subject"], s["subject"]);
    assert_eq!(keys(&printed["predicate"]), keys(&s["predicate"]));
}

#[tokio::test]
async fn in_toto_predicate_is_the_records() {
    let dir = temp("records");
    let api = Api::memory();
    let r = judged(&api, &dir, "true", Source::Manifest).await;
    let s = statement(&r);
    let pr = &s["predicate"];
    let get = |path: String| {
        let api = &api;
        async move { api.get(&path, "test").await.unwrap().unwrap() }
    };
    let digest = &r.artifact.digest;
    assert_eq!(
        pr["verdict"],
        get(format!("/v1/verdicts/local/p/t/1/{digest}")).await
    );
    assert_eq!(
        pr["contract"],
        get("/v1/contracts/local/p/t/1".into()).await
    );
    let listed = get(format!(
        "/v1/evidence?tenant=local&contract={}&artifact={digest}",
        r.contract.id
    ))
    .await;
    assert_eq!(
        pr["evidence"], listed,
        "every listed record was weighed here"
    );
    assert_eq!(
        pr["artifact"],
        serde_json::json!({"digest": digest, "kind": "manifest"})
    );
    // Outside git: the documented custom key, never the standard sha256 key.
    let subject = &s["subject"][0]["digest"];
    assert_eq!(keys(subject), set(&[MANIFEST_DIGEST_KEY]));
    assert_eq!(
        subject[MANIFEST_DIGEST_KEY],
        digest.trim_start_matches("sha256:")
    );
}

/// Every object key under `v`, except inside maps keyed by data.
fn field_names(v: &Value, out: &mut BTreeSet<String>) {
    match v {
        Value::Object(m) => {
            for (k, child) in m {
                out.insert(k.clone());
                if k != "content_hashes" {
                    field_names(child, out);
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|i| field_names(i, out)),
        _ => {}
    }
}

#[tokio::test]
async fn in_toto_predicate_is_documented() {
    let dir = temp("documented");
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    git_repo(&dir);
    let mut names = BTreeSet::new();
    // An accept, and a fail with a note, so every field appears.
    let accept = statement(&judged(&Api::memory(), &dir, "true", Source::Auto).await);
    let other = temp("documented-fail");
    let text = contract_text(1, "It works.", "echo nope").replace(
        "run = \"echo nope\"",
        "run = \"echo nope\"\nexpect = \"yes\"",
    );
    std::fs::write(other.join(oss_verdict_cli::contract::FILE), text).unwrap();
    let p = oss_verdict_cli::contract::Project::load(&other).unwrap();
    let fail = flow::run(&Api::memory(), &p, &opts("env-a", Source::Manifest))
        .await
        .unwrap();
    let fail = statement(&fail);
    let observation = &fail["predicate"]["evidence"][0]["observation"];
    assert_eq!(observation["note"], "expected output missing");
    for s in [&accept, &fail] {
        field_names(s, &mut names);
    }
    let missing: Vec<&String> = names
        .iter()
        .filter(|n| !DOC.contains(&format!("`{n}`")))
        .collect();
    assert!(missing.is_empty(), "undocumented fields: {missing:?}");
}

/// The `sh` block under "Recompute the subject".
fn recipe() -> String {
    let after = DOC.split("### Recompute the subject").nth(1).unwrap();
    let block = after.split("```sh\n").nth(1).unwrap();
    block.split("```").next().unwrap().to_owned()
}

fn tree_of(r: &Report) -> String {
    match &r.artifact.kind {
        oss_verdict_cli::artifact::Kind::GitTree { tree, .. } => tree.clone(),
        k => panic!("{k:?}"),
    }
}

#[tokio::test]
async fn documented_recipe_reproduces_the_subject() {
    let dir = temp("recipe");
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    std::fs::write(dir.join("secret.log"), "tracked\n").unwrap();
    git_repo(&dir);
    std::fs::write(dir.join(".gitignore"), "*.log\n").unwrap();
    git(&dir, &["add", ".gitignore"]);
    git(&dir, &["commit", "-q", "-m", "ignore logs"]);
    // A dirty tree: a tracked-but-ignored edit, a hidden edit, an untracked
    // file and an ignored one.
    std::fs::write(dir.join("secret.log"), "edited\n").unwrap();
    git(&dir, &["update-index", "--assume-unchanged", "a.txt"]);
    std::fs::write(dir.join("a.txt"), "hidden edit\n").unwrap();
    std::fs::write(dir.join("new.txt"), "n\n").unwrap();
    std::fs::write(dir.join("build.log"), "noise\n").unwrap();

    // The recipe runs under the same git config as the CLI.
    let run_recipe = |dir: &Path| {
        let index = index_bytes(dir);
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(recipe())
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(index_bytes(dir), index, "the recipe changed the real index");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    let api = Api::memory();
    let dirty = judged(&api, &dir, "true", Source::Auto).await;
    let s = statement(&dirty);
    assert_eq!(s["subject"][0]["digest"]["gitTree"], run_recipe(&dir));
    assert_ne!(tree_of(&dirty), git(&dir, &["rev-parse", "HEAD^{tree}"]));

    // Clean: the subject is HEAD's tree, the same on any machine.
    git(&dir, &["update-index", "--no-assume-unchanged", "a.txt"]);
    git(&dir, &["add", "--all"]);
    git(&dir, &["commit", "-q", "-m", "everything"]);
    let clean = judged(&api, &dir, "true", Source::Auto).await;
    let head = git(&dir, &["rev-parse", "HEAD^{tree}"]);
    assert_eq!(tree_of(&clean), head);
    assert_eq!(run_recipe(&dir), head);
}
