//! Keep the tracing subscriber in its own test process. Other server tests use
//! the same callsite with no subscriber and can race registration of the span.

use axum::{
    body::Body,
    http::{Request, StatusCode},
    middleware,
    routing::get,
    Router,
};
use oss_verdict_server::request_id::{layer, HEADER};
use tower::ServiceExt;

#[tokio::test(flavor = "current_thread")]
async fn interleaved_requests_resume_in_their_own_span() {
    let _subscriber = tracing::subscriber::set_default(tracing_subscriber::registry());
    let app = Router::new()
        .route(
            "/",
            get(|| async {
                let before = tracing::Span::current().id().expect("request span");
                tokio::task::yield_now().await;
                if tracing::Span::current().id() == Some(before) {
                    StatusCode::OK
                } else {
                    StatusCode::INTERNAL_SERVER_ERROR
                }
            }),
        )
        .layer(middleware::from_fn(layer));
    let send = |id: &'static str| {
        let req = Request::builder()
            .uri("/")
            .header(HEADER, id)
            .body(Body::empty())
            .unwrap();
        app.clone().oneshot(req)
    };
    // Poll A, B, A, B on one worker. A must not resume inside B's span.
    let (a, b) = tokio::join!(biased; send("a"), send("b"));
    for (res, id) in [(a.unwrap(), "a"), (b.unwrap(), "b")] {
        assert_eq!(res.headers()[HEADER], id);
        assert_eq!(res.status(), StatusCode::OK);
    }
    assert!(tracing::Span::current().id().is_none());
}
