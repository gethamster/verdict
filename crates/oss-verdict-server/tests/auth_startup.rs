//! The binary chooses authentication from its environment: credentials from
//! `OSS_VERDICT_CREDENTIALS`, or none with `OSS_VERDICT_AUTH=none` and a
//! warning. Anything else, or a bad credential, stops it at once with a
//! message that names the problem and never a token. A running service never
//! logs a token.

use sha2::{Digest, Sha256};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::process::Command;

const TOKEN: &str = "ovt_startup-token-0000000000000000000000000001";

fn sha(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// The server on a fresh SQLite file, with no authentication settings
/// inherited.
fn server(dir: &std::path::Path, port: u16) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_oss-verdict-server"));
    c.env_remove("OSS_VERDICT_AUTH")
        .env_remove("OSS_VERDICT_CREDENTIALS")
        .env(
            "DATABASE_URL",
            format!("sqlite://{}", dir.join("verdicts.db").display()),
        )
        .env("OSS_VERDICT_ADDR", format!("127.0.0.1:{port}"))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    c
}

fn grant(hash: &str, ops: &[&str]) -> serde_json::Value {
    serde_json::json!({"caller_id": "ci", "tenant_id": "acme", "token_sha256": hash,
                       "allowed_operations": ops})
}

#[tokio::test]
async fn bad_settings_stop_the_service_and_name_the_problem() {
    let ok = sha(TOKEN);
    let list = |v: serde_json::Value| v.to_string();
    // The settings, and what the error must say.
    type Case = (Vec<(&'static str, String)>, &'static [&'static str]);
    let cases: Vec<Case> = vec![
        (
            vec![],
            &[
                "OSS_VERDICT_CREDENTIALS",
                "OSS_VERDICT_AUTH=none",
                "https://github.com/gethamster/oss-verdict/blob/main/docs/server.md#authentication",
            ],
        ),
        (
            vec![("OSS_VERDICT_CREDENTIALS", "[]".into())],
            &["empty array"],
        ),
        (
            vec![("OSS_VERDICT_CREDENTIALS", TOKEN.into())],
            &["must be a JSON array"],
        ),
        (
            vec![(
                "OSS_VERDICT_CREDENTIALS",
                list(serde_json::json!([{"caller_id": "ci", "tenant_id": "acme",
                                         "token_sha256": ok}])),
            )],
            &["credential 1", "must have the fields"],
        ),
        (
            vec![(
                "OSS_VERDICT_CREDENTIALS",
                list(serde_json::json!([grant(TOKEN, &["read"])])),
            )],
            &["credential 1", "64 lowercase hex"],
        ),
        (
            vec![(
                "OSS_VERDICT_CREDENTIALS",
                list(serde_json::json!([grant(&ok.to_uppercase(), &["read"])])),
            )],
            &["64 lowercase hex"],
        ),
        (
            vec![(
                "OSS_VERDICT_CREDENTIALS",
                list(serde_json::json!([grant(&sha(""), &["read"])])),
            )],
            &["empty token"],
        ),
        (
            vec![(
                "OSS_VERDICT_CREDENTIALS",
                list(serde_json::json!([
                    grant(&ok, &["read"]),
                    grant(&ok, &["read"])
                ])),
            )],
            &["credentials 1 and 2", "same token_sha256"],
        ),
        (
            vec![(
                "OSS_VERDICT_CREDENTIALS",
                list(serde_json::json!([grant(&ok, &["read", "admin"])])),
            )],
            &["unknown operation `admin`"],
        ),
        (
            vec![
                ("OSS_VERDICT_AUTH", "none".into()),
                (
                    "OSS_VERDICT_CREDENTIALS",
                    list(serde_json::json!([grant(&ok, &["read"])])),
                ),
            ],
            &["both set"],
        ),
        (
            vec![("OSS_VERDICT_AUTH", "off".into())],
            &["OSS_VERDICT_AUTH takes only `none`"],
        ),
        (
            vec![
                ("OSS_VERDICT_AUTH", "".into()),
                (
                    "OSS_VERDICT_CREDENTIALS",
                    list(serde_json::json!([grant(&ok, &["read"])])),
                ),
            ],
            &["OSS_VERDICT_AUTH takes only `none`"],
        ),
    ];
    let dir = tempfile::tempdir().unwrap();
    for (env, says) in cases {
        let mut c = server(dir.path(), free_port());
        for (k, v) in &env {
            c.env(k, v);
        }
        let out = tokio::time::timeout(
            Duration::from_secs(20),
            c.spawn().unwrap().wait_with_output(),
        )
        .await
        .unwrap_or_else(|_| panic!("the service started with {env:?}"))
        .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        let all = format!("{err}{}", String::from_utf8_lossy(&out.stdout));
        assert!(!out.status.success(), "{env:?} was accepted");
        assert_eq!(err.trim_end().lines().count(), 1, "{env:?}: {err}");
        for s in says {
            assert!(err.contains(s), "{env:?}: no {s:?} in {err}");
        }
        assert!(!all.contains(TOKEN), "{env:?}: the token is in {all}");
    }
}

async fn healthy(base: &str) {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(20) {
        if let Ok(r) = reqwest::get(format!("{base}/health")).await {
            if r.status() == 200 {
                return;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the server never became healthy");
}

fn freeze(tenant: &str) -> String {
    format!(
        r#"{{"tenant":"{tenant}","project":"p","thread":"x","version":1,"checks":[],"decision_refs":[],"content_hashes":{{}},"author_model":"m"}}"#
    )
}

/// Stop the server and return everything it printed.
async fn stop(mut child: tokio::process::Child) -> String {
    child.start_kill().unwrap();
    let out = child.wait_with_output().await.unwrap();
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[tokio::test]
async fn auth_none_serves_without_tokens_and_warns() {
    let dir = tempfile::tempdir().unwrap();
    let port = free_port();
    let child = server(dir.path(), port)
        .env("OSS_VERDICT_AUTH", "none")
        .spawn()
        .unwrap();
    let base = format!("http://127.0.0.1:{port}");
    healthy(&base).await;
    let r = reqwest::Client::new()
        .post(format!("{base}/v1/contracts"))
        .header("content-type", "application/json")
        .header("idempotency-key", "k")
        .body(freeze("acme"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 202);
    let printed = stop(child).await;
    let warning = printed
        .lines()
        .find(|l| l.contains("no authentication"))
        .unwrap_or_else(|| panic!("no warning in {printed}"));
    assert!(warning.contains("WARN"), "{warning}");
}

#[tokio::test]
async fn with_credentials_the_service_needs_a_token_and_never_logs_one() {
    let dir = tempfile::tempdir().unwrap();
    let port = free_port();
    let creds = serde_json::json!([grant(&sha(TOKEN), &["read", "contract:freeze"])]);
    let child = server(dir.path(), port)
        .env("OSS_VERDICT_CREDENTIALS", creds.to_string())
        .env("RUST_LOG", "debug")
        .spawn()
        .unwrap();
    let base = format!("http://127.0.0.1:{port}");
    healthy(&base).await;
    let http = reqwest::Client::new();
    let post = |token: Option<&str>, tenant: &str| {
        let mut r = http
            .post(format!("{base}/v1/contracts"))
            .header("content-type", "application/json")
            .header("idempotency-key", "k")
            .body(freeze(tenant));
        if let Some(t) = token {
            r = r.bearer_auth(t);
        }
        r.send()
    };
    let r = post(None, "acme").await.unwrap();
    assert_eq!(r.status(), 401);
    assert_eq!(
        r.headers().get("www-authenticate").map(|v| v.as_bytes()),
        Some(&b"Bearer"[..])
    );
    let body: serde_json::Value = serde_json::from_str(&r.text().await.unwrap()).unwrap();
    assert_eq!(body["error"]["code"], "unauthorized", "{body}");
    let wrong = TOKEN.replace("0001", "0002");
    assert_eq!(post(Some(&wrong), "acme").await.unwrap().status(), 401);
    assert_eq!(post(Some(TOKEN), "elsewhere").await.unwrap().status(), 403);
    assert_eq!(post(Some(TOKEN), "acme").await.unwrap().status(), 202);
    let r = http
        .get(format!("{base}/v1/contracts/acme/p/x/1"))
        .bearer_auth(TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let printed = stop(child).await;
    assert!(
        printed.contains("refused"),
        "refusals are logged: {printed}"
    );
    let frozen = printed
        .lines()
        .find(|l| l.contains("contract frozen"))
        .unwrap_or_else(|| panic!("the freeze is not logged: {printed}"));
    assert!(frozen.contains("\"caller\":\"ci\""), "{frozen}");
    assert!(frozen.contains("INFO"), "{frozen}");
    let elsewhere = printed
        .lines()
        .find(|l| l.contains("another organization"))
        .unwrap_or_else(|| panic!("no refusal for another organization: {printed}"));
    assert!(elsewhere.contains("\"named\":\"elsewhere\""), "{elsewhere}");
    for t in [TOKEN, wrong.as_str()] {
        assert!(!printed.contains(t), "a token is in the log: {printed}");
    }
}

/// Without authentication, and without OSS_VERDICT_ADDR, the service listens
/// on this machine only. Whether 8080 is free or not, it says where.
#[tokio::test]
async fn auth_none_listens_on_this_machine_by_default() {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt};
    let dir = tempfile::tempdir().unwrap();
    let mut child = server(dir.path(), 0)
        .env_remove("OSS_VERDICT_ADDR")
        .env("OSS_VERDICT_AUTH", "none")
        .spawn()
        .unwrap();
    let mut lines = tokio::io::BufReader::new(child.stdout.take().unwrap()).lines();
    let mut said = tokio::time::timeout(Duration::from_secs(20), async {
        while let Ok(Some(line)) = lines.next_line().await {
            if line.contains("listening") {
                return line;
            }
        }
        String::new()
    })
    .await
    .unwrap_or_default();
    let _ = child.start_kill();
    // Port 8080 already taken: the error names the address instead.
    let mut err = child.stderr.take().unwrap();
    let _ = err.read_to_string(&mut said).await;
    let _ = child.wait().await;
    assert!(said.contains("127.0.0.1:8080"), "{said:?}");
    assert!(!said.contains("0.0.0.0"), "{said:?}");
}
