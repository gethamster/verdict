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
        health["migration_version"], 10,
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
