//! A run whose reply is lost: the request is sent again as it was, nothing
//! is stored twice, no check runs twice, and the run reports its own verdict.

mod common;

use axum::body::{to_bytes, Body};
use axum::extract::Request;
use axum::http::Method;
use axum::middleware::{from_fn, Next};
use axum::response::Response;
use common::*;
use oss_verdict_cli::api::Api;
use oss_verdict_cli::artifact::Source;
use oss_verdict_cli::contract::Project;
use oss_verdict_cli::{flow, Error};
use oss_verdict_schema::verdict::Decision;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use tower::ServiceExt;

/// What the service in front of the store does with `POST /v1/runs`.
#[derive(Default)]
struct Faults {
    /// How many more replies to lose.
    lose: AtomicUsize,
    /// Whether a request whose reply is lost never reaches the service.
    unsent: AtomicBool,
    /// Whether, once a request whose reply is lost is stored, another run
    /// redoes its verdict before the request is sent again.
    then_redone: AtomicBool,
    /// Whether a request that is answered arrives under another
    /// Idempotency-Key, so the service does not know it for a replay.
    rekeyed: AtomicBool,
    /// How many `POST /v1/runs` arrived.
    posts: AtomicUsize,
}

/// A reply that ends before it is whole: the connection closes on it.
fn lost() -> Response {
    let broken = futures_util::stream::once(async {
        Err::<axum::body::Bytes, std::io::Error>(std::io::Error::other("the reply is lost"))
    });
    Response::new(Body::from_stream(broken))
}

/// The redo another run would send for the verdict `stored` holds: `sent`
/// with its own attempt.
fn redo_by_another_run(sent: &[u8], stored: &[u8]) -> Request {
    let stored: Value = serde_json::from_slice(stored).unwrap();
    let mut body: Value = serde_json::from_slice(sent).unwrap();
    body["attempt"]["id"] = "att-other".into();
    body["runner_id"] = "another runner".into();
    body["redo"] = json!({"revises": stored["verdict"]["id"], "reason": "another run"});
    Request::post("/v1/runs")
        .header("idempotency-key", "another-run")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

/// The real service over an in-memory store, losing replies as `faults` says.
fn faulty(faults: Arc<Faults>) -> axum::Router {
    let inner = mem_app();
    let service = inner.clone();
    inner.layer(from_fn(move |req: Request, next: Next| {
        let (faults, service) = (faults.clone(), service.clone());
        async move {
            let mut req = req;
            if req.method() != Method::POST || req.uri().path() != "/v1/runs" {
                return next.run(req).await;
            }
            faults.posts.fetch_add(1, Ordering::SeqCst);
            let lose = faults
                .lose
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok();
            if !lose {
                if faults.rekeyed.load(Ordering::SeqCst) {
                    req.headers_mut()
                        .insert("idempotency-key", "another-key".parse().unwrap());
                }
                return next.run(req).await;
            }
            if faults.unsent.load(Ordering::SeqCst) {
                return lost();
            }
            let (parts, body) = req.into_parts();
            let sent = to_bytes(body, usize::MAX).await.unwrap();
            let res = next
                .run(Request::from_parts(parts, Body::from(sent.clone())))
                .await;
            assert!(res.status().is_success(), "{}", res.status());
            if faults.then_redone.load(Ordering::SeqCst) {
                let stored = to_bytes(res.into_body(), usize::MAX).await.unwrap();
                let redone = service
                    .oneshot(redo_by_another_run(&sent, &stored))
                    .await
                    .unwrap();
                assert!(redone.status().is_success(), "{}", redone.status());
            }
            lost()
        }
    }))
}

/// A project whose one check adds a line to `ran`, a file outside it.
fn counting(dir: &Path, ran: &Path) -> Project {
    project(dir, 1, "It works.", &format!("echo x >> {}", sh_path(ran)))
}

fn times(ran: &Path) -> usize {
    std::fs::read_to_string(ran)
        .map(|s| s.lines().count())
        .unwrap_or(0)
}

async fn evidence_count(api: &Api, contract_id: i64) -> usize {
    let list = get(
        api,
        &format!("/v1/evidence?tenant=local&contract={contract_id}"),
    )
    .await
    .unwrap();
    list.as_array().unwrap().len()
}

/// The run settled its own verdict, as a run whose reply arrived does.
fn assert_own(r: &flow::Report) {
    assert_eq!(
        (r.decision, r.settled, r.exit_code()),
        (Decision::Accept, true, 0),
        "{:?}",
        r.notes
    );
    assert!(r.notes.is_empty(), "{:?}", r.notes);
    assert!(r.verdict.verdict.runner_id.starts_with("oss-verdict-cli "));
}

#[tokio::test]
async fn a_run_whose_reply_is_lost_reports_its_own_verdict() {
    let faults = Arc::new(Faults::default());
    let api = Api::remote(&serve(faulty(faults.clone())).await).unwrap();
    let (dir, out) = (temp("lost"), temp("lost-ran"));
    let ran = out.join("ran");
    let p = counting(&dir, &ran);

    faults.lose.store(1, Ordering::SeqCst);
    let r = flow::run(&api, &p, &opts("env-a", Source::Manifest))
        .await
        .unwrap();
    assert_own(&r);
    // The request was sent twice and stored once, and the check ran once.
    assert_eq!(faults.posts.load(Ordering::SeqCst), 2);
    assert_eq!(times(&ran), 1);
    assert_eq!(evidence_count(&api, r.contract.id).await, r.judged.len());
    assert_eq!(r.verdict.revision, 1);
}

#[tokio::test]
async fn a_run_refused_for_the_verdict_it_stored_reports_it_as_its_own() {
    let faults = Arc::new(Faults::default());
    let api = Api::remote(&serve(faulty(faults.clone())).await).unwrap();
    let (dir, out) = (temp("refused"), temp("refused-ran"));
    let ran = out.join("ran");
    let p = counting(&dir, &ran);

    // The request sent again is not known for a replay, so the service
    // refuses it: the files have a verdict, which is this run's.
    faults.rekeyed.store(true, Ordering::SeqCst);
    faults.lose.store(1, Ordering::SeqCst);
    let r = flow::run(&api, &p, &opts("env-a", Source::Manifest))
        .await
        .unwrap();
    assert_own(&r);
    assert_eq!(faults.posts.load(Ordering::SeqCst), 2);
    assert_eq!(times(&ran), 1);
    assert_eq!(evidence_count(&api, r.contract.id).await, r.judged.len());
}

#[tokio::test]
async fn a_request_lost_on_its_way_is_stored_when_sent_again() {
    let faults = Arc::new(Faults::default());
    let api = Api::remote(&serve(faulty(faults.clone())).await).unwrap();
    let (dir, out) = (temp("unsent"), temp("unsent-ran"));
    let ran = out.join("ran");
    let p = counting(&dir, &ran);

    faults.unsent.store(true, Ordering::SeqCst);
    faults.lose.store(2, Ordering::SeqCst);
    let r = flow::run(&api, &p, &opts("env-a", Source::Manifest))
        .await
        .unwrap();
    assert_own(&r);
    assert_eq!(faults.posts.load(Ordering::SeqCst), 3);
    assert_eq!(times(&ran), 1);
    assert_eq!(evidence_count(&api, r.contract.id).await, r.judged.len());
}

#[tokio::test]
async fn a_redo_whose_reply_is_lost_reports_its_own_revision() {
    let faults = Arc::new(Faults::default());
    let api = Api::remote(&serve(faulty(faults.clone())).await).unwrap();
    let (dir, out) = (temp("lost-redo"), temp("lost-redo-ran"));
    let ran = out.join("ran");
    let p = counting(&dir, &ran);
    let first = flow::run(&api, &p, &opts("env-a", Source::Manifest))
        .await
        .unwrap();
    assert_eq!(faults.posts.load(Ordering::SeqCst), 1);

    faults.lose.store(1, Ordering::SeqCst);
    let redo = flow::Options {
        redo: Some("the machine was busy".into()),
        ..kept("env-a", Source::Manifest)
    };
    let r = flow::run(&api, &p, &redo).await.unwrap();
    assert_own(&r);
    assert_eq!(
        (r.verdict.revision, r.verdict.revises),
        (2, Some(first.verdict.id))
    );
    assert_eq!(faults.posts.load(Ordering::SeqCst), 3);
    assert_eq!(times(&ran), 2);
    assert_eq!(
        evidence_count(&api, r.contract.id).await,
        2 * r.judged.len()
    );
}

#[tokio::test]
async fn a_verdict_another_run_issued_is_not_taken_for_this_runs() {
    let faults = Arc::new(Faults::default());
    let api = Api::remote(&serve(faulty(faults.clone())).await).unwrap();
    let (dir, out) = (temp("lost-other"), temp("lost-other-ran"));
    let ran = out.join("ran");
    let p = counting(&dir, &ran);

    // This run's request is stored and its reply lost; before it is sent
    // again, another run redoes the verdict. The replay then finds a verdict
    // that is not this run's.
    faults.then_redone.store(true, Ordering::SeqCst);
    faults.lose.store(1, Ordering::SeqCst);
    let r = flow::run(&api, &p, &opts("env-a", Source::Manifest))
        .await
        .unwrap();
    assert_eq!(r.verdict.verdict.runner_id, "another runner");
    assert_eq!((r.settled, r.exit_code()), (false, 2), "{:?}", r.notes);
    assert!(
        r.notes.iter().any(|n| n.contains("another run")),
        "{:?}",
        r.notes
    );
    assert_eq!(faults.posts.load(Ordering::SeqCst), 2);
    assert_eq!(times(&ran), 1);
}

#[tokio::test]
async fn a_service_that_stays_out_of_reach_is_unavailable() {
    let faults = Arc::new(Faults::default());
    let api = Api::remote(&serve(faulty(faults.clone())).await).unwrap();
    let (dir, out) = (temp("down"), temp("down-ran"));
    let ran = out.join("ran");
    let p = counting(&dir, &ran);

    faults.unsent.store(true, Ordering::SeqCst);
    faults.lose.store(usize::MAX, Ordering::SeqCst);
    let e = flow::run(&api, &p, &opts("env-a", Source::Manifest))
        .await
        .unwrap_err();
    assert!(matches!(e, Error::Unavailable(_)), "{e}");
    assert_eq!(e.exit_code(), 4);
    assert!(e.to_string().contains("the reply was lost"), "{e}");
    // The first request and a bounded number sent again; the check ran once.
    assert_eq!(faults.posts.load(Ordering::SeqCst), 4);
    assert_eq!(times(&ran), 1);

    // Nothing was stored, so the next run judges the files.
    faults.lose.store(0, Ordering::SeqCst);
    let r = flow::run(&api, &p, &opts("env-a", Source::Manifest))
        .await
        .unwrap();
    assert_own(&r);
    assert_eq!(times(&ran), 2);
    assert_eq!(evidence_count(&api, r.contract.id).await, r.judged.len());
}

#[tokio::test]
async fn a_link_retry_pins_the_original_verdict_even_after_edits() {
    use oss_verdict_store::{MemStore, Store};
    for delivered in [false, true] {
        let dir = temp("retry-link");
        let store = Arc::new(MemStore::new());
        let outage = Arc::new(AtomicBool::new(true));
        let flag = outage.clone();
        let app = oss_verdict_server::app(store.clone()).layer(from_fn(
            move |req: Request, next: Next| {
                let unavailable = flag.load(Ordering::SeqCst);
                async move {
                    if unavailable
                        && req.uri().path() == "/v1/outcomes"
                        && req.method() == Method::POST
                    {
                        if delivered {
                            let _ = next.run(req).await;
                        }
                        return lost();
                    }
                    next.run(req).await
                }
            },
        ));
        let server = serve(app).await;
        std::fs::write(
            dir.join(oss_verdict_cli::contract::FILE),
            checks_text(&[("ready", "true")]),
        )
        .unwrap();
        let call = |args: &[&str]| {
            let mut cmd = bin();
            cmd.current_dir(&*dir)
                .args(args)
                .args(["--server", &server]);
            ran(cmd)
        };
        assert_eq!(call(&["freeze"]).await.code, 0);
        std::fs::write(dir.join("input"), "before").unwrap();
        assert_eq!(call(&["run"]).await.code, 0);
        std::fs::write(dir.join("input"), "repair").unwrap();
        let failed = call(&["run", "--fixes", "1"]).await;
        assert_ne!(failed.code, 0);
        assert!(
            failed
                .stderr
                .contains("outcome 1 boomerang --corrected-by 2"),
            "{}",
            failed.stderr
        );
        assert_eq!(
            store.outcomes_for_verdict("local", 1).await.unwrap().len(),
            usize::from(delivered)
        );
        outage.store(false, Ordering::SeqCst);
        if delivered {
            // A redo changes the current verdict. The caller still needs
            // confirmation of the original link whose response was lost.
            assert_eq!(call(&["run", "--redo", "check again"]).await.code, 0);
        }
        std::fs::write(dir.join("input"), "unrelated edits").unwrap();
        let retry = call(&["outcome", "1", "boomerang", "--corrected-by", "2"]).await;
        assert_eq!(retry.code, 0, "{}", retry.stderr);
        let links = store.outcomes_for_verdict("local", 1).await.unwrap();
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].outcome.cites.as_deref(), Some("verdict:2"));
        let next_id = if delivered { 4 } else { 3 };
        assert!(store
            .get_verdict_by_id("local", next_id)
            .await
            .unwrap()
            .is_none());
    }
}
