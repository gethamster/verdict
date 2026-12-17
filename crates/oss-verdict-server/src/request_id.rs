use axum::{extract::Request, http::HeaderValue, middleware::Next, response::Response};
use tracing::Instrument;

pub const HEADER: &str = "x-request-id";

#[derive(Clone, Debug)]
pub struct RequestId(pub String);

/// Accept an incoming x-request-id or mint one; echo it on the response.
pub async fn layer(mut req: Request, next: Next) -> Response {
    let id = req
        .headers()
        .get(HEADER)
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .map(str::to_owned)
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    req.extensions_mut().insert(RequestId(id.clone()));
    let span = tracing::info_span!("request", request_id = %id, method = %req.method(), path = %req.uri().path());
    // Enter the span only while this request is being polled.
    let mut res = next.run(req).instrument(span).await;
    if let Ok(v) = HeaderValue::from_str(&id) {
        res.headers_mut().insert(HEADER, v);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::StatusCode, middleware, routing::get, Router};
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
}
