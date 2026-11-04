//! The binary end to end: the demo, exit codes, signals, and the `--server`
//! path.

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
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn is_empty(d: &Path) -> bool {
    std::fs::read_dir(d).unwrap().next().is_none()
}

fn empty(tag: &str) -> Dir {
    let d = temp(tag);
    std::fs::remove_dir(d.join(".oss-verdict")).unwrap();
    d
}

#[tokio::test]
async fn demo_needs_nothing_and_shows_accept_then_reject() {
    let (home, cwd, tmp) = (empty("home"), empty("cwd"), empty("tmp"));
    let only_sh = path_with_only_sh();
    let mut c = bin();
    c.arg("demo")
        .current_dir(&*cwd)
        .env_clear()
        .env("PATH", &*only_sh)
        .env("HOME", &*home)
        .env("TMPDIR", &*tmp);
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

fn project_dir(tag: &str, run: &str) -> Dir {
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

/// A port nothing listens on.
fn closed_port() -> String {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    drop(l);
    url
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

    // Usage errors are errors, not "undecided".
    let dir = project_dir("x-usage", "true");
    for args in [
        &["run", "--bogus"][..],
        &["run", "--ephemeral", "--format", "yaml"],
        &["run", "--ephemeral", "--server", "http://x"],
    ] {
        let r = cli(args, Some(&dir)).await;
        assert_eq!(r.code, 3, "{args:?}: {}", r.stderr);
    }
    assert_eq!(cli(&[], None).await.code, 3, "no subcommand");
    for args in [&["--help"][..], &["--version"], &["run", "--help"]] {
        assert_eq!(cli(args, None).await.code, 0, "{args:?}");
    }

    // No verdict yet: 2. No service: 4.
    let url = serve(mem_app()).await;
    let r = cli(&["verdict", "show", "--server", &url], Some(&dir)).await;
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.contains("no verdict"), "{}", r.stderr);
    let r = cli(&["run", "--server", &closed_port()], Some(&dir)).await;
    assert_eq!(r.code, 4, "{}", r.stderr);

    // The hook the binary installs first thing in main exits 3 on a panic.
    let me = std::env::current_exe().unwrap();
    let child = std::process::Command::new(me)
        .args(["exit_codes_are_total", "--exact", "--nocapture"])
        .env("OV_PANIC_CHILD", "1")
        .output()
        .unwrap();
    assert_eq!(child.status.code(), Some(3), "a panic did not exit 3");
}

#[tokio::test]
async fn persistence_goes_through_a_service() {
    let dir = project_dir("service", "true");
    // Without --server the CLI uses $OSS_VERDICT_SERVER; DATABASE_URL is
    // never opened, whatever it says.
    let mut c = bin();
    c.args(["run", "--quiet", "--dir"])
        .arg(&*dir)
        .env("OSS_VERDICT_SERVER", closed_port())
        .env("DATABASE_URL", "postgres://nobody@127.0.0.1:1/none");
    let r = ran(c).await;
    assert_eq!(r.code, 4, "{}", r.stderr);
    assert!(
        r.stderr.contains("Run the service") && r.stderr.contains("--ephemeral"),
        "{}",
        r.stderr
    );
    assert!(
        !r.stderr.to_lowercase().contains("postgres"),
        "{}",
        r.stderr
    );

    // Through a running service: freeze, run, show.
    let url = serve(mem_app()).await;
    let at = ["--server", url.as_str()];
    let freeze = cli(&[&["freeze"][..], &at].concat(), Some(&dir)).await;
    assert_eq!(freeze.code, 0, "{}", freeze.stderr);
    assert!(
        freeze.stdout.contains("local/p/t v1 sha256:"),
        "{}",
        freeze.stdout
    );
    let run = cli(&[&["run", "--quiet"][..], &at].concat(), Some(&dir)).await;
    assert_eq!(run.code, 0, "{}", run.stderr);
    let show = cli(&[&["verdict", "show"][..], &at].concat(), Some(&dir)).await;
    assert_eq!(show.code, 0, "{}", show.stderr);
}

/// The real service, with replies under `prefix` for `method` rewritten.
fn rewrite(method: Method, prefix: &'static str, f: fn(Response) -> Response) -> axum::Router {
    mem_app().layer(from_fn(move |req: Request, next: Next| {
        let method = method.clone();
        async move {
            let hit = req.method() == method && req.uri().path().starts_with(prefix);
            let res = next.run(req).await;
            if hit {
                f(res)
            } else {
                res
            }
        }
    }))
}

/// The real service, with GET replies under `prefix` rewritten as JSON.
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

fn conflict(code: &str) -> Response {
    let body = serde_json::json!({"error": {"code": code, "message": format!("{code} here"), "request_id": "r"}});
    (StatusCode::CONFLICT, axum::Json(body)).into_response()
}

#[tokio::test]
async fn conflicts_are_told_apart() {
    let dir = project_dir("conflicts", "true");
    let cases: Vec<(&str, axum::Router, i32, &str)> = vec![
        (
            "attempt in progress",
            rewrite(Method::POST, "/v1/attempts", |_| {
                conflict("idempotency_in_progress")
            }),
            4,
            "still handling an identical request",
        ),
        (
            "attempt conflict",
            rewrite(Method::POST, "/v1/attempts", |_| conflict("conflict")),
            3,
            "conflict here",
        ),
        (
            "evidence conflict",
            rewrite(Method::POST, "/v1/evidence", |_| conflict("conflict")),
            3,
            "conflict here",
        ),
        (
            "store unavailable",
            rewrite(Method::GET, "/v1/contracts/", |_| {
                let body = serde_json::json!({"error": {"code": "store_unavailable", "message": "store unavailable", "request_id": "r"}});
                (StatusCode::SERVICE_UNAVAILABLE, axum::Json(body)).into_response()
            }),
            4,
            "retry shortly",
        ),
        (
            "verdict in progress",
            rewrite(Method::POST, "/v1/verdicts", |_| {
                conflict("idempotency_in_progress")
            }),
            4,
            "still handling an identical request",
        ),
    ];
    for (what, app, code, says) in cases {
        let url = serve(app).await;
        let freeze = cli(&["freeze", "--server", &url], Some(&dir)).await;
        if what == "store unavailable" {
            assert_eq!(freeze.code, code, "{what}: {}", freeze.stderr);
            assert!(freeze.stderr.contains(says), "{what}: {}", freeze.stderr);
            continue;
        }
        assert_eq!(freeze.code, 0, "{what}: {}", freeze.stderr);
        let r = cli(&["run", "--quiet", "--server", &url], Some(&dir)).await;
        assert_eq!(r.code, code, "{what}: {}{}", r.stdout, r.stderr);
        assert!(r.stdout.is_empty(), "{what}: {}", r.stdout);
        assert!(r.stderr.contains(says), "{what}: {}", r.stderr);
    }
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
            "unexpected reply while reading the verdict",
        ),
        (
            "an unknown state",
            corrupt("/v1/verdicts/", |v| {
                v["obligations"][0]["state"] = "fine".into()
            }),
            &["run", "--quiet"],
            "unexpected reply while reading the verdict",
        ),
        (
            "a verdict for other files",
            corrupt("/v1/verdicts/", |v| {
                v["artifact_digest"] = "sha256:00".into()
            }),
            &["run", "--quiet"],
            "another contract, artifact or environment",
        ),
        (
            "a verdict from another environment",
            corrupt("/v1/verdicts/", |v| {
                v["environment_id"] = "elsewhere".into()
            }),
            &["run", "--quiet"],
            "another contract, artifact or environment",
        ),
        (
            "a verdict citing missing evidence",
            corrupt("/v1/verdicts/", |v| {
                v["obligations"][0]["evidence_ids"] = serde_json::json!([999])
            }),
            &["run", "--quiet"],
            "#999 it cites cannot be found",
        ),
        (
            "an obligation outside the contract",
            corrupt("/v1/verdicts/", |v| {
                v["obligations"][0]["obligation_id"] = "zz".into()
            }),
            &["run", "--quiet"],
            "`zz` is not in the frozen contract",
        ),
        (
            "an evidence list that is not a list",
            corrupt("/v1/evidence", |v| *v = serde_json::json!({})),
            &["run", "--quiet"],
            "unexpected reply while listing evidence",
        ),
        (
            "a contract without an id",
            corrupt("/v1/contracts/", |v| {
                v.as_object_mut().unwrap().remove("id");
            }),
            &["run", "--quiet"],
            "unexpected reply while reading the contract",
        ),
    ];
    for (what, app, args, says) in cases {
        let url = serve(app).await;
        let _ = cli(&["freeze", "--server", &url], Some(&dir)).await;
        let mut a = args.to_vec();
        a.extend(["--server", &url]);
        let r = cli(&a, Some(&dir)).await;
        assert_eq!(r.code, 3, "{what}: {}{}", r.stdout, r.stderr);
        assert!(r.stdout.is_empty(), "{what}: {}", r.stdout);
        assert!(r.stderr.contains(says), "{what}: {}", r.stderr);
        assert!(!r.stderr.contains("no verdict"), "{what}: {}", r.stderr);
    }
}

#[tokio::test]
async fn each_environment_settles_its_own_verdict_and_a_race_never_exits_0() {
    // Same files, two environments: env-a's verdict is not env-b's.
    let dir = project_dir("envs", "true");
    let url = serve(mem_app()).await;
    let at = ["--server", url.as_str()];
    let show = |env: &'static str| {
        let args = [&["verdict", "show", "--env", env][..], &at].concat();
        let dir: &Path = &dir;
        let dir = dir.to_owned();
        async move { cli(&args, Some(&dir)).await }
    };
    assert_eq!(cli(&["freeze", "--server", &url], Some(&dir)).await.code, 0);
    let a = cli(
        &[&["run", "--quiet", "--env", "env-a"][..], &at].concat(),
        Some(&dir),
    )
    .await;
    assert_eq!(a.code, 0, "{}", a.stderr);
    let none = show("env-b").await;
    assert_eq!(none.code, 2, "{}", none.stderr);
    assert!(
        none.stderr.contains("no verdict for these files in env-b")
            && none.stderr.contains("--env"),
        "{}",
        none.stderr
    );
    // An environment a URL cannot carry is refused before anything runs.
    let dots = cli(
        &[&["run", "--quiet", "--env", ".."][..], &at].concat(),
        Some(&dir),
    )
    .await;
    assert_eq!(dots.code, 3, "{}", dots.stderr);
    assert!(
        dots.stderr.contains("cannot be `.` or `..`"),
        "{}",
        dots.stderr
    );
    let b = cli(
        &[&["run", "--quiet", "--env", "env-b"][..], &at].concat(),
        Some(&dir),
    )
    .await;
    assert_eq!(b.code, 0, "{}", b.stderr);
    assert!(!b.stderr.contains("already judged"), "{}", b.stderr);
    for env in ["env-a", "env-b"] {
        let shown = show(env).await;
        assert_eq!(shown.code, 0, "{env}: {}", shown.stderr);
        assert!(
            shown.stdout.contains(&format!("| Environment | `{env}` |")),
            "{env}: {}",
            shown.stdout
        );
    }

    // A race: two runs of the same files in the same environment. The quick
    // one passes and issues the verdict; the slow one fails afterwards, and
    // its failure is not weighed, so it must not exit 0.
    let race = project_dir(
        "race",
        "if [ -n \\\"$SLOW_FAIL\\\" ]; then sleep 2; exit 1; fi; sleep 0.3",
    );
    let url = serve(mem_app()).await;
    assert_eq!(
        cli(&["freeze", "--server", &url], Some(&race)).await.code,
        0
    );
    let run = |slow: bool| {
        let mut c = bin();
        c.args(["run", "--quiet", "--env", "e", "--server", &url, "--dir"])
            .arg(&*race);
        if slow {
            c.env("SLOW_FAIL", "1");
        }
        ran(c)
    };
    let (quick, slow) = tokio::join!(run(false), run(true));
    assert_eq!(quick.code, 0, "{}", quick.stderr);
    assert_eq!(slow.code, 2, "{}{}", slow.stdout, slow.stderr);
    assert!(
        slow.stderr.contains("another run issued the verdict")
            && slow.stderr.contains("did not weigh this run's evidence"),
        "{}",
        slow.stderr
    );
}

fn alive(pid: &str) -> bool {
    std::process::Command::new("kill")
        .args(["-0", pid])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

#[tokio::test]
async fn signals_stop_checks_and_exit_3() {
    for sig in ["TERM", "HUP", "INT"] {
        let dir = temp("signals");
        let pids = temp("signals-pids");
        let pidfile: PathBuf = pids.join("check.pid");
        std::fs::write(
            dir.join(FILE),
            contract_text(
                1,
                "It works.",
                &format!("echo $$ > {}; sleep 60", pidfile.display()),
            ),
        )
        .unwrap();
        let mut c = bin();
        c.args(["run", "--ephemeral", "--quiet", "--dir"])
            .arg(&*dir)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let child = c.spawn().unwrap();
        let cli_pid = child.id().unwrap();
        let started = Instant::now();
        while !pidfile.exists() {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "the check never started"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let check_pid = std::fs::read_to_string(&pidfile).unwrap().trim().to_owned();
        std::process::Command::new("kill")
            .args([format!("-{sig}"), cli_pid.to_string()])
            .status()
            .unwrap();
        let out = tokio::time::timeout(Duration::from_secs(10), child.wait_with_output())
            .await
            .expect("the CLI did not stop")
            .unwrap();
        assert_eq!(out.status.code(), Some(3), "SIG{sig}");
        assert!(String::from_utf8_lossy(&out.stderr).contains(&format!("interrupted by SIG{sig}")));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!alive(&check_pid), "SIG{sig}: the check outlived the CLI");
    }

    // Started with HUP and INT ignored (as under nohup or a script's
    // background job), the CLI still gives its checks default handling.
    let dir = project_dir(
        "ignored",
        "kill -INT $$; sleep 1; kill -HUP $$; echo survived",
    );
    let mut c = tokio::process::Command::new("sh");
    c.arg("-c")
        .arg("trap '' HUP INT; exec \"$0\" run --ephemeral --quiet --dir \"$1\"")
        .arg(env!("CARGO_BIN_EXE_oss-verdict"))
        .arg(&*dir);
    let r = ran(c).await;
    assert_eq!(r.code, 3, "{}{}", r.stdout, r.stderr);
    assert!(r.stderr.contains("stopped by SIGINT"), "{}", r.stderr);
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
    assert_eq!(
        cli(&[&["freeze"][..], &server].concat(), Some(&dir))
            .await
            .code,
        0
    );

    let run = cli(
        &[&["run", "--quiet", "--format", "json"][..], &server].concat(),
        Some(&dir),
    )
    .await;
    assert_eq!(run.code, 0, "{}", run.stderr);
    let record: Value = serde_json::from_str(&run.stdout).unwrap();
    let digest = record["artifact_digest"].as_str().unwrap();
    let env = record["environment_id"].as_str().unwrap();
    let stored = reqwest::get(format!("{url}/v1/verdicts/local/p/t/1/{digest}/{env}"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let stored: Value = serde_json::from_str(&stored).unwrap();
    assert_eq!(record, stored, "--format json is not the stored record");

    let show = |format: &'static str| {
        let args = [&["verdict", "show", "--format", format][..], &server].concat();
        let dir: &Path = &dir;
        let dir = dir.to_owned();
        async move { cli(&args, Some(&dir)).await }
    };
    let shown = show("json").await;
    assert_eq!((shown.code, &shown.stdout), (0, &run.stdout));

    // In process (a fresh in-memory store) judges the same way.
    let local = cli(&["run", "--quiet", "--ephemeral"], Some(&dir)).await;
    let remote = show("markdown").await;
    assert_eq!((local.code, remote.code), (0, 0));
    assert_eq!(untimed(&local.stdout), untimed(&remote.stdout));

    let local = cli(
        &["run", "--quiet", "--ephemeral", "--format", "in-toto"],
        Some(&dir),
    )
    .await;
    let remote = show("in-toto").await;
    let (local, remote): (Value, Value) = (
        serde_json::from_str(&local.stdout).unwrap(),
        serde_json::from_str(&remote.stdout).unwrap(),
    );
    assert_eq!(local["subject"], remote["subject"]);
    assert_eq!(
        local["predicate"]["verdict"]["obligations"],
        remote["predicate"]["verdict"]["obligations"]
    );
    assert_eq!(remote["predicate"]["verdict"], stored);
}
