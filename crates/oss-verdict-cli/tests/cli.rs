//! The binary end to end: the demo, exit codes, and the `--server` path.

mod common;

use axum::body::{to_bytes, Body};
use axum::extract::Request;
use axum::http::{header, Method, StatusCode};
use axum::middleware::{from_fn, Next};
use axum::response::{Html, IntoResponse, Response};
use common::*;
use oss_verdict_cli::contract::FILE;
use oss_verdict_cli::exit_code;
use oss_verdict_schema::verdict::Decision;
use serde_json::Value;
use std::path::Path;
use std::time::{Duration, Instant};

fn empty_dir(tag: &str) -> std::path::PathBuf {
    let d = temp(tag);
    std::fs::remove_dir(d.join(".oss-verdict")).unwrap();
    d
}

fn is_empty(d: &Path) -> bool {
    std::fs::read_dir(d).unwrap().next().is_none()
}

#[tokio::test]
async fn demo_needs_nothing_and_shows_accept_then_reject() {
    let (home, cwd, tmp) = (empty_dir("home"), empty_dir("cwd"), empty_dir("tmp"));
    let mut c = bin();
    c.arg("demo")
        .current_dir(&cwd)
        .env_clear()
        .env("PATH", path_with_only_sh())
        .env("HOME", &home)
        .env("TMPDIR", &tmp);
    let started = Instant::now();
    let r = ran(c).await;
    let took = started.elapsed();
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    let accept = r.stdout.find("## oss-verdict: ACCEPT").expect("an accept");
    let reject = r.stdout.find("## oss-verdict: REJECT").expect("a reject");
    assert!(accept < reject, "{}", r.stdout);
    assert!(r.stdout.contains("| supported |") && r.stdout.contains("| contradicted |"));
    assert!(took < Duration::from_secs(5), "took {took:?}");
    for (what, d) in [
        ("HOME", &home),
        ("the working directory", &cwd),
        ("TMPDIR", &tmp),
    ] {
        assert!(is_empty(d), "the demo left files in {what}");
    }
}

fn project_dir(tag: &str, run: &str) -> std::path::PathBuf {
    let d = temp(tag);
    std::fs::write(d.join(FILE), contract_text(1, "It works.", run)).unwrap();
    d
}

async fn cli(args: &[&str], dir: Option<&Path>) -> Ran {
    let mut c = bin();
    c.args(args);
    if let Some(d) = dir {
        c.arg("--dir").arg(d);
    }
    ran(c).await
}

#[tokio::test]
async fn exit_codes_are_total() {
    if std::env::var_os("OV_PANIC_CHILD").is_some() {
        oss_verdict_cli::exit_on_panic();
        panic!("a deliberate panic");
    }
    for (d, code) in [
        (Decision::Accept, 0),
        (Decision::Reject, 1),
        (Decision::GatherEvidence, 2),
        (Decision::NeedsClarification, 2),
        (Decision::Blocked, 2),
    ] {
        assert_eq!(exit_code(d), code, "{d:?}");
    }
    let run = ["run", "--ephemeral", "--quiet"];
    let accept = cli(&run, Some(&project_dir("x-accept", "true"))).await;
    assert_eq!(accept.code, 0, "{}", accept.stderr);
    let reject = cli(&run, Some(&project_dir("x-reject", "false"))).await;
    assert_eq!(reject.code, 1, "{}", reject.stderr);
    let broken = cli(&run, Some(&project_dir("x-cnr", "no-such-tool-xyz"))).await;
    assert_eq!(broken.code, 3, "{}", broken.stderr);
    assert!(broken.stderr.contains("could not run"), "{}", broken.stderr);

    // Usage errors are errors, not "needs evidence".
    let dir = project_dir("x-usage", "true");
    for args in [
        &["run", "--bogus"][..],
        &["run", "--ephemeral", "--json", "--in-toto"],
        &[],
        &["run"], // no store
    ] {
        let r = cli(args, Some(&dir)).await;
        assert_eq!(r.code, 3, "{args:?}: {}", r.stderr);
    }
    for args in [&["--help"][..], &["--version"], &["run", "--help"]] {
        assert_eq!(cli(args, None).await.code, 0, "{args:?}");
    }

    // No verdict yet: 2, with a message.
    let url = serve(mem_app()).await;
    let r = cli(&["verdict", "show", "--server", &url], Some(&dir)).await;
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.contains("no verdict"), "{}", r.stderr);

    // A panic exits 3.
    let me = std::env::current_exe().unwrap();
    let child = std::process::Command::new(me)
        .args(["exit_codes_are_total", "--exact", "--nocapture"])
        .env("OV_PANIC_CHILD", "1")
        .output()
        .unwrap();
    assert_eq!(child.status.code(), Some(3), "a panic did not exit 3");
}

/// The real service, with GET replies under `prefix` rewritten by `f`.
fn corrupt(prefix: &'static str, f: fn(&mut Value)) -> axum::Router {
    mem_app().layer(from_fn(move |req: Request, next: Next| async move {
        let hit = req.method() == Method::GET && req.uri().path().starts_with(prefix);
        let res = next.run(req).await;
        if !hit || res.status() != StatusCode::OK {
            return res;
        }
        let (mut parts, body) = res.into_parts();
        let mut v: Value =
            serde_json::from_slice(&to_bytes(body, usize::MAX).await.unwrap()).unwrap();
        f(&mut v);
        parts.headers.remove(header::CONTENT_LENGTH);
        Response::from_parts(parts, Body::from(v.to_string()))
    }))
}

#[tokio::test]
async fn malformed_server_replies_are_errors() {
    let dir = project_dir("malformed", "true");
    let html: axum::Router =
        axum::Router::new().fallback(|| async { Html("<html>hello</html>").into_response() });
    let bare_404 = axum::Router::new();
    let cases: Vec<(&str, axum::Router, &[&str], &str)> = vec![
        ("an HTML page", html, &["run", "--quiet"], "not JSON"),
        (
            "a bare 404",
            bare_404.clone(),
            &["verdict", "show"],
            "is this an oss-verdict",
        ),
        (
            "a bare 404 on run",
            bare_404,
            &["run", "--quiet"],
            "is this an oss-verdict",
        ),
        (
            "an unknown decision",
            corrupt("/v1/verdicts/", |v| v["decision"] = "maybe".into()),
            &["run", "--quiet"],
            "unexpected reply",
        ),
        (
            "a verdict without an id",
            corrupt("/v1/verdicts/", |v| {
                v.as_object_mut().unwrap().remove("id");
            }),
            &["run", "--quiet"],
            "unexpected reply",
        ),
        (
            "an evidence list that is not a list",
            corrupt("/v1/evidence", |v| *v = serde_json::json!({})),
            &["run", "--quiet"],
            "unexpected reply",
        ),
        (
            "a contract without an id",
            corrupt("/v1/contracts/", |v| {
                v.as_object_mut().unwrap().remove("id");
            }),
            &["run", "--quiet"],
            "unexpected reply",
        ),
    ];
    for (what, app, args, says) in cases {
        let url = serve(app).await;
        let mut a = args.to_vec();
        a.extend(["--server", &url]);
        let r = cli(&a, Some(&dir)).await;
        assert_eq!(r.code, 3, "{what}: {}{}", r.stdout, r.stderr);
        assert!(r.stdout.is_empty(), "{what}: {}", r.stdout);
        assert!(r.stderr.contains(says), "{what}: {}", r.stderr);
        assert!(!r.stderr.contains("no verdict"), "{what}: {}", r.stderr);
    }
}

/// Markdown with timings blanked, since two runs never take the same time.
fn untimed(md: &str) -> String {
    let mut out = String::new();
    for word in md.split_inclusive(' ') {
        let digits = word.trim_end_matches(' ');
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) && out.ends_with(", ") {
            out.push_str("N ");
        } else {
            out.push_str(word);
        }
    }
    out
}

#[tokio::test]
async fn server_path_matches_in_process() {
    let dir = project_dir("server", "true");
    let url = serve(mem_app()).await;
    let server = ["--server", url.as_str()];

    let run = cli(
        &[&["run", "--quiet", "--json"][..], &server].concat(),
        Some(&dir),
    )
    .await;
    assert_eq!(run.code, 0, "{}", run.stderr);
    let record: Value = serde_json::from_str(&run.stdout).unwrap();
    let digest = record["artifact_digest"].as_str().unwrap();
    let stored = reqwest::get(format!("{url}/v1/verdicts/local/p/t/1/{digest}"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let stored: Value = serde_json::from_str(&stored).unwrap();
    assert_eq!(record, stored, "--json is not the stored record");

    let show = |extra: &'static [&'static str]| {
        let args = [&["verdict", "show"][..], &server, extra].concat();
        let dir = dir.clone();
        async move { cli(&args, Some(&dir)).await }
    };
    let shown = show(&["--json"]).await;
    assert_eq!((shown.code, &shown.stdout), (0, &run.stdout));

    // In process (a fresh in-memory store) judges the same way.
    let local = cli(&["run", "--quiet", "--ephemeral"], Some(&dir)).await;
    let remote = show(&[]).await;
    assert_eq!((local.code, remote.code), (0, 0));
    assert_eq!(untimed(&local.stdout), untimed(&remote.stdout));

    let local = cli(&["run", "--quiet", "--ephemeral", "--in-toto"], Some(&dir)).await;
    let remote = show(&["--in-toto"]).await;
    let (local, remote): (Value, Value) = (
        serde_json::from_str(&local.stdout).unwrap(),
        serde_json::from_str(&remote.stdout).unwrap(),
    );
    assert_eq!(local["subject"], remote["subject"]);
    assert_eq!(
        local["predicate"]["artifact"],
        remote["predicate"]["artifact"]
    );
    assert_eq!(
        local["predicate"]["verdict"]["obligations"],
        remote["predicate"]["verdict"]["obligations"]
    );
    assert_eq!(remote["predicate"]["verdict"], stored);
}
