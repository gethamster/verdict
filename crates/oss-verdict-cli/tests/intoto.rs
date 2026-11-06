//! `--format in-toto`: the statement's shape, its subject, and its predicate.

mod common;

use axum::body::{to_bytes, Body};
use axum::extract::Request;
use axum::http::{header, Method, StatusCode};
use axum::middleware::{from_fn, Next};
use axum::response::Response;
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
    assert_eq!(keys(&subject[0]["digest"]), set(&[MANIFEST_DIGEST_KEY]));
    let hex = |v: &Value, len: usize| {
        let s = v.as_str().unwrap();
        s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    };
    assert!(hex(&subject[0]["digest"][MANIFEST_DIGEST_KEY], 64));
    // In a work tree, the commit checked out, as information only.
    assert_eq!(
        keys(&s["predicate"]),
        set(&["verdict", "contract", "evidence", "commit"])
    );
    assert_eq!(s["predicate"]["commit"], git(&dir, &["rev-parse", "HEAD"]));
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

/// The `python` block under "Recompute the subject".
fn recipe() -> String {
    let after = DOC.split("### Recompute the subject").nth(1).unwrap();
    let block = after.split("```python\n").nth(1).unwrap();
    block.split("```").next().unwrap().to_owned()
}

/// The recipe's output, run in `dir` by whichever Python is on PATH.
fn run_recipe(dir: &Path) -> String {
    let script = recipe();
    for python in ["python3", "python"] {
        let Ok(out) = std::process::Command::new(python)
            .args(["-I", "-c", &script])
            .current_dir(dir)
            .output()
        else {
            continue;
        };
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        return String::from_utf8(out.stdout).unwrap().trim().to_owned();
    }
    panic!("no Python to run the recipe");
}

#[tokio::test]
async fn documented_recipe_reproduces_the_subject() {
    // A clean checkout with a nested folder, an empty one, an executable
    // and (where there are links) a link: the recipe needs no git.
    let dir = temp("recipe");
    std::fs::create_dir_all(dir.join("sub/deeper")).unwrap();
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    std::fs::write(dir.join("sub/deeper/b.txt"), "b\n").unwrap();
    std::fs::write(dir.join("caf\u{e9}.txt"), "c\n").unwrap();
    std::fs::write(dir.join("run.sh"), "#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.join("run.sh"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        std::os::unix::fs::symlink("a.txt", dir.join("link")).unwrap();
    }
    git_repo(&dir);
    std::fs::create_dir_all(dir.join("empty")).unwrap();
    let s = statement(&judged(&Api::memory(), &dir, "true", Source::Auto).await);
    assert_eq!(
        s["subject"][0]["digest"][MANIFEST_DIGEST_KEY],
        run_recipe(&dir)
    );
}
