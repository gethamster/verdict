//! `--format in-toto`: the statement's shape, its subject, and its predicate.

mod common;

use axum::body::{to_bytes, Body};
use axum::extract::Request;
use axum::http::{header, Method, StatusCode};
use axum::middleware::{from_fn, Next};
use axum::response::Response;
use common::*;
use oss_verdict_cli::api::Api;
use oss_verdict_cli::artifact::{Kind, Source};
use oss_verdict_cli::contract::{Project, FILE};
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
        set(&["verdict", "contract", "evidence"])
    );
}

/// The real service, with an extra field added to every GET reply object, so
/// a statement built from re-serialized local types would lose it.
fn with_future_field() -> axum::Router {
    mem_app().layer(from_fn(|req: Request, next: Next| async move {
        let get = req.method() == Method::GET;
        let res = next.run(req).await;
        if !get || res.status() != StatusCode::OK {
            return res;
        }
        let (mut parts, body) = res.into_parts();
        let mut v: Value =
            serde_json::from_slice(&to_bytes(body, usize::MAX).await.unwrap()).unwrap();
        let mark = |o: &mut Value| {
            if let Some(m) = o.as_object_mut() {
                m.insert("future_field".into(), "kept".into());
            }
        };
        match &mut v {
            Value::Array(items) => items.iter_mut().for_each(mark),
            other => mark(other),
        }
        parts.headers.remove(header::CONTENT_LENGTH);
        Response::from_parts(parts, Body::from(v.to_string()))
    }))
}

#[tokio::test]
async fn in_toto_predicate_is_the_records() {
    let url = serve(with_future_field()).await;
    let api = Api::remote(&url).unwrap();
    let dir = temp("records");
    let r = judged(&api, &dir, "true", Source::Manifest).await;
    let s = statement(&r);
    let pr = &s["predicate"];
    let digest = r.artifact.digest();
    let verdict = get(&api, &format!("/v1/verdicts/local/p/t/1/{digest}/env-a"))
        .await
        .unwrap();
    let contract = get(&api, "/v1/contracts/local/p/t/1").await.unwrap();
    let listed = get(
        &api,
        &format!(
            "/v1/evidence?tenant=local&contract={}&artifact={digest}",
            r.contract.id
        ),
    )
    .await
    .unwrap();
    assert_eq!(pr["verdict"], verdict);
    assert_eq!(pr["contract"], contract);
    assert_eq!(
        pr["evidence"], listed,
        "every listed record was weighed here"
    );
    for record in [&pr["verdict"], &pr["contract"], &pr["evidence"][0]] {
        assert_eq!(
            record["future_field"], "kept",
            "a field the service sent was dropped"
        );
    }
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

/// The field names the doc lists for one record: in each bullet under the
/// section, the backticked names before the first colon.
fn documented(section: &str) -> BTreeSet<String> {
    let heading = format!("### `{section}`\n");
    let body = DOC.split(&heading).nth(1).expect(section);
    let body = body.split("\n### ").next().unwrap();
    let mut names = BTreeSet::new();
    for line in body.lines() {
        let Some(item) = line.trim_start().strip_prefix("- ") else {
            continue;
        };
        let head = item.split(':').next().unwrap();
        for (i, part) in head.split('`').enumerate() {
            if i % 2 == 1 {
                names.insert(part.to_owned());
            }
        }
    }
    names
}

#[tokio::test]
async fn in_toto_predicate_is_documented_both_ways() {
    let dir = temp("documented");
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    git_repo(&dir);
    // An accept, and a fail with a note, so every field appears.
    let accept = statement(&judged(&Api::memory(), &dir, "true", Source::Auto).await);
    let other = temp("documented-fail");
    let text = contract_text(1, "It works.", "echo nope")
        .replace(
            "run = \"echo nope\"",
            "run = \"echo nope\"\nexpect = \"yes\"",
        )
        .replace("id = \"o1\"", "id = \"o1\"\ndecision_ref = \"D-1\"");
    std::fs::write(other.join(FILE), text).unwrap();
    let p = Project::load(&other, "local").unwrap();
    let fail = flow::run(&Api::memory(), &p, &opts("env-a", Source::Manifest))
        .await
        .unwrap();
    let fail = statement(&fail);
    assert_eq!(
        fail["predicate"]["evidence"][0]["observation"]["note"],
        "expected output missing"
    );

    // Emitted, so documented.
    let mut emitted = BTreeSet::new();
    for s in [&accept, &fail] {
        field_names(s, &mut emitted);
    }
    let missing: Vec<&String> = emitted
        .iter()
        .filter(|n| !DOC.contains(&format!("`{n}`")))
        .collect();
    assert!(missing.is_empty(), "undocumented fields: {missing:?}");

    // Documented, so emitted.
    for section in ["verdict", "contract", "evidence"] {
        let mut present = BTreeSet::new();
        for s in [&accept, &fail] {
            field_names(&s["predicate"][section], &mut present);
        }
        let phantom: Vec<String> = documented(section)
            .into_iter()
            .filter(|n| !present.contains(n))
            .collect();
        assert!(
            phantom.is_empty(),
            "`{section}` documents fields it does not have: {phantom:?}"
        );
    }
}

/// The `sh` block under "Recompute the subject".
fn recipe() -> String {
    let after = DOC.split("### Recompute the subject").nth(1).unwrap();
    let block = after.split("```sh\n").nth(1).unwrap();
    block.split("```").next().unwrap().to_owned()
}

fn tree_of(r: &Report) -> String {
    match r.artifact.kind() {
        Kind::GitTree { tree, .. } => tree.clone(),
        k => panic!("{k:?}"),
    }
}

#[tokio::test]
async fn documented_recipe_reproduces_the_subject() {
    let dir = temp("recipe");
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    std::fs::write(dir.join("b.txt"), "b\n").unwrap();
    std::fs::write(dir.join("secret.log"), "tracked\n").unwrap();
    git_repo(&dir);
    std::fs::write(dir.join(".gitignore"), "*.log\n").unwrap();
    git(&dir, &["add", ".gitignore"]);
    git(&dir, &["commit", "-q", "-m", "ignore logs"]);
    // A dirty tree: a tracked-but-ignored edit, edits hidden by both index
    // flags, an untracked file and an ignored one.
    std::fs::write(dir.join("secret.log"), "edited\n").unwrap();
    git(&dir, &["update-index", "--assume-unchanged", "a.txt"]);
    std::fs::write(dir.join("a.txt"), "hidden edit\n").unwrap();
    git(&dir, &["update-index", "--skip-worktree", "b.txt"]);
    std::fs::write(dir.join("b.txt"), "hidden edit\n").unwrap();
    std::fs::write(dir.join("new.txt"), "n\n").unwrap();
    std::fs::write(dir.join("build.log"), "noise\n").unwrap();

    // The recipe runs under the same git config as the CLI, and leaves the
    // shell and the real index as they were.
    let run_recipe = |dir: &Path| {
        let index = index_bytes(dir);
        let script = format!(
            "{}\necho \"after: ${{GIT_INDEX_FILE:-unset}} $#\"",
            recipe()
        );
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(script)
            .current_dir(dir)
            .env_remove("GIT_INDEX_FILE")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(index_bytes(dir), index, "the recipe changed the real index");
        let stdout = String::from_utf8(out.stdout).unwrap();
        let mut lines = stdout.lines().rev();
        assert_eq!(
            lines.next(),
            Some("after: unset 0"),
            "the recipe leaked into the shell"
        );
        lines.next().unwrap().trim().to_owned()
    };
    let api = Api::memory();
    let dirty = judged(&api, &dir, "true", Source::Auto).await;
    let s = statement(&dirty);
    assert_eq!(s["subject"][0]["digest"]["gitTree"], run_recipe(&dir));
    assert_ne!(tree_of(&dirty), git(&dir, &["rev-parse", "HEAD^{tree}"]));

    // Clean: the subject is HEAD's tree, the same on any machine.
    git(&dir, &["update-index", "--no-assume-unchanged", "a.txt"]);
    git(&dir, &["update-index", "--no-skip-worktree", "b.txt"]);
    git(&dir, &["add", "--all"]);
    git(&dir, &["commit", "-q", "-m", "everything"]);
    let clean = judged(&api, &dir, "true", Source::Auto).await;
    let head = git(&dir, &["rev-parse", "HEAD^{tree}"]);
    assert_eq!(tree_of(&clean), head);
    assert_eq!(run_recipe(&dir), head);
}
