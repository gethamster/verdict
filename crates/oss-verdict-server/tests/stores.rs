//! The server binary serves from any store that keeps records.

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

async fn serve(database_url: &str) -> (Server, String) {
    let port = free_port();
    let server = Server(
        Command::new(env!("CARGO_BIN_EXE_oss-verdict-server"))
            .env("OSS_VERDICT_AUTH", "none")
            .env_remove("OSS_VERDICT_CREDENTIALS")
            .env("DATABASE_URL", database_url)
            .env("OSS_VERDICT_ADDR", format!("127.0.0.1:{port}"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let base = format!("http://127.0.0.1:{port}");
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(20) {
        if let Ok(r) = reqwest::get(format!("{base}/health")).await {
            if r.status() == 200 {
                return (server, base);
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the server on {database_url} never became healthy");
}

#[tokio::test]
async fn server_opens_any_store() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("verdicts.db");
    let (server, base) = serve(&format!("sqlite://{}", file.display())).await;
    let http = reqwest::Client::new();

    let health: serde_json::Value = serde_json::from_str(
        &http
            .get(format!("{base}/health"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(health["store"], "up");
    assert_eq!(
        health["migration_version"], 13,
        "migrations were applied on start"
    );

    let body = r#"{"tenant":"t","project":"p","thread":"x","version":1,"checks":[],"decision_refs":[],"content_hashes":{},"author_model":"m"}"#;
    let freeze = http
        .post(format!("{base}/v1/contracts"))
        .header("content-type", "application/json")
        .header("idempotency-key", "k")
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(freeze.status(), 202);
    let got = http
        .get(format!("{base}/v1/contracts/t/p/x/1"))
        .send()
        .await
        .unwrap();
    assert_eq!(got.status(), 200);

    // The records are in the file, and outlive the server.
    drop(server);
    let (_again, base) = serve(&format!("sqlite://{}", file.display())).await;
    let got = http
        .get(format!("{base}/v1/contracts/t/p/x/1"))
        .send()
        .await
        .unwrap();
    assert_eq!(got.status(), 200, "the contract did not survive a restart");

    // A store that keeps nothing, or an unknown one, is refused at once, in
    // words, without printing the URL's password.
    for bad in ["memory", "mysql://app:s3cret@h/db"] {
        let child = tokio::process::Command::new(env!("CARGO_BIN_EXE_oss-verdict-server"))
            .env("OSS_VERDICT_AUTH", "none")
            .env_remove("OSS_VERDICT_CREDENTIALS")
            .env("DATABASE_URL", bad)
            .env("OSS_VERDICT_ADDR", format!("127.0.0.1:{}", free_port()))
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let out = tokio::time::timeout(Duration::from_secs(10), child.wait_with_output())
            .await
            .unwrap_or_else(|_| panic!("the server started on {bad}"))
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{bad} was accepted");
        assert!(err.contains("a store that keeps records"), "{bad}: {err}");
        assert!(!err.contains("s3cret"), "{bad}: {err}");
    }
}

/// The change lookup returns the recorded contract and cited evidence after a restart.
#[tokio::test]
async fn change_evidence_survives_a_server_restart() {
    use serde_json::{json, Value};
    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", dir.path().join("verdicts.db").display());
    let (server, base) = serve(&url).await;
    let http = reqwest::Client::new();
    let obligation = json!({"id":"o1", "claim":"the file works", "kind":"outcome", "mandatory":true, "applicability":"always", "scope":"all", "evidence_requirement":{"producer":"check", "required_coverage":"all"}, "acceptance_rule":"passes", "falsifier":"the check fails", "limitations":"none", "origin":"explicit_user_requirement"});
    let contract = json!({"tenant":"t","project":"p","thread":"x","version":1,"checks":[],"obligations":[obligation],"decision_refs":[],"content_hashes":{},"author_model":"m"});
    let response = http
        .post(format!("{base}/v1/contracts"))
        .header("idempotency-key", "freeze")
        .header("content-type", "application/json")
        .body(contract.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 202);
    let frozen: Value = serde_json::from_str(&response.text().await.unwrap()).unwrap();
    let digest = frozen["contract"]["digest"].clone();
    let change = json!({"project":"sp","thread":"th","repository":"repo","head":"abc"});
    let run = json!({"tenant":"t","project":"p","thread":"x","version":1,"artifact_digest":"sha256:art","environment_id":"env","principal_issuer":"test","principal_subject":"test","runner_id":"runner", "attempt":{"id":"attempt"},"change":change,"evidence":[{"obligation_id":"o1","procedure_id":"check","observation":{"result":"fail","exit_code":1,"output_tail":"failure details"},"collection_status":"complete","artifact_match":true}]});
    let response = http
        .post(format!("{base}/v1/runs"))
        .header("idempotency-key", "run")
        .header("content-type", "application/json")
        .body(run.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 202);
    drop(server);
    let (_server, base) = serve(&url).await;
    let response = http
        .get(format!("{base}/v1/change-verdicts/t/sp/th/repo/abc"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let reports: Value = serde_json::from_str(&response.text().await.unwrap()).unwrap();
    assert_eq!(reports[0]["contract"]["digest"], digest);
    assert_eq!(reports[0]["verdict"]["decision"], "reject");
    assert_eq!(
        reports[0]["verdict"]["obligations"][0]["state"],
        "contradicted"
    );
    assert_eq!(
        reports[0]["evidence"][0]["observation"]["output_tail"],
        "failure details"
    );
    let response = http
        .get(format!("{base}/v1/change-verdicts/t/sp/th/repo/other"))
        .send()
        .await
        .unwrap();
    let absent: Value = serde_json::from_str(&response.text().await.unwrap()).unwrap();
    assert_eq!(absent, json!([]));
}

/// Paths and queries that carry a NUL character, `%00`.
const NUL_PATHS: [&str; 5] = [
    "/v1/verdicts?tenant=o%00rg&decision_ref=D-1",
    "/v1/verdicts?tenant=org&decision_ref=D%001",
    "/v1/evidence?tenant=o%00rg&contract=1",
    "/v1/attempts/o%00rg/a1",
    "/v1/verdicts/o%00rg/p/t/1/sha256:a/env",
];

#[tokio::test]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn nul_in_a_query_is_a_400_on_every_store() {
    let pg = std::env::var("DATABASE_URL").expect("DATABASE_URL names a Postgres database");
    let dir = tempfile::tempdir().unwrap();
    let sqlite = format!("sqlite://{}", dir.path().join("verdicts.db").display());
    let http = reqwest::Client::new();
    for url in [sqlite.as_str(), pg.as_str()] {
        let (_server, base) = serve(url).await;
        for path in NUL_PATHS {
            let res = http.get(format!("{base}{path}")).send().await.unwrap();
            let status = res.status().as_u16();
            let body: serde_json::Value =
                serde_json::from_str(&res.text().await.unwrap()).unwrap_or_default();
            assert_eq!(status, 400, "{url} {path}: {body}");
            assert_eq!(body["error"]["code"], "bad_request", "{url} {path}: {body}");
        }
    }
    // Memory, in process.
    use tower::ServiceExt;
    let app = oss_verdict_server::app(std::sync::Arc::new(oss_verdict_store::MemStore::new()));
    for path in NUL_PATHS {
        let res = app
            .clone()
            .oneshot(
                axum::http::Request::get(path)
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status().as_u16(), 400, "memory {path}");
    }
}
