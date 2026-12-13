// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The server's request id as the `instance` of a product's own problem.
//!
//! [`Problem`]'s answer without an `instance` carries the problem in its
//! extensions, and [`InstanceLayer`], innermost in the stack, writes it again
//! with the request id as a `urn:uuid:` URI (RFC 9457 §3.1.5, RFC 9562 §4),
//! so a product's `409` carries the `instance` the stack's own `503`
//! carries. A problem with an `instance` of its own, and every other
//! response, pass untouched. No specification governs where the id comes
//! from: our own design.

use std::pin::Pin;
use std::task::{Context, Poll};

use axum::body::Body;
use axum::response::Response;
use ferrohealth_telemetry::request_log::RequestId;
use http::Request;
use http::header;

use super::Problem;

/// The problem an answer was written from, while it has no `instance`.
#[derive(Debug, Clone)]
pub(crate) struct Pending(pub(crate) Box<Problem>);

/// The length of a hyphenated UUID, the form the server mints its ids in.
const ID_LENGTH: usize = uuid::fmt::Hyphenated::LENGTH;

/// The layer the stack mounts innermost.
#[derive(Debug, Clone, Copy)]
pub(crate) struct InstanceLayer;

impl<S> tower::Layer<S> for InstanceLayer {
    type Service = Instance<S>;

    fn layer(&self, inner: S) -> Self::Service {
        Instance { inner }
    }
}

/// The service of [`InstanceLayer`]: writes each pending problem again with
/// the request's server id as its `instance`, keeping the status and every
/// other header.
#[derive(Debug, Clone)]
pub(crate) struct Instance<S> {
    inner: S,
}

impl<S, B> tower::Service<Request<B>> for Instance<S>
where
    S: tower::Service<Request<B>, Response = Response>,
{
    type Response = Response;
    type Error = S::Error;
    type Future = InstanceFuture<S::Future>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, request: Request<B>) -> Self::Future {
        // NOTE: no specification governs this: our own design; the id is copied
        // onto the stack, so a request that answers no problem allocates nothing here.
        let id = request
            .extensions()
            .get::<RequestId>()
            .and_then(|id| <[u8; ID_LENGTH]>::try_from(id.id().as_bytes()).ok());
        InstanceFuture {
            id,
            inner: self.inner.call(request),
        }
    }
}

pin_project_lite::pin_project! {
    /// The future of [`Instance`].
    pub(crate) struct InstanceFuture<F> {
        id: Option<[u8; ID_LENGTH]>,
        #[pin]
        inner: F,
    }
}

impl<F: Future<Output = Result<Response, E>>, E> Future for InstanceFuture<F> {
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let id = self.id;
        self.project()
            .inner
            .poll(cx)
            .map_ok(|response| identify(id, response))
    }
}

/// `response` written again with `id` as its problem's `instance`, when it
/// answers a pending problem; otherwise `response` as it is.
fn identify(id: Option<[u8; ID_LENGTH]>, mut response: Response) -> Response {
    if response.extensions().get::<Pending>().is_none() {
        return response;
    }
    let Some(Pending(problem)) = response.extensions_mut().remove::<Pending>() else {
        return response;
    };
    let Some(id) = id.as_ref().and_then(|id| std::str::from_utf8(id).ok()) else {
        return response;
    };
    let identified = problem.with_request_id(id);
    if identified.instance().is_none() {
        return response;
    }
    let (mut parts, _body) = response.into_parts();
    parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(parts, Body::from(identified.to_json().to_string()))
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::body::Body;
    use axum::response::{IntoResponse as _, Response};
    use axum::routing::get;
    use ferrohealth_telemetry::request_log::RequestId;
    use http::{HeaderValue, StatusCode, header};
    use tower::ServiceExt as _;

    use super::InstanceLayer;
    use crate::problem::Problem;

    const ID: &str = "67e55044-10b1-426f-9247-bb680e5fe0c8";

    fn app() -> Router {
        Router::new()
            .route(
                "/problem",
                get(|| async {
                    let mut response = Problem::new(StatusCode::CONFLICT)
                        .with_detail("the state refuses the move")
                        .with_extension("codes", ["P-STATE"])
                        .expect("a legal member")
                        .into_response();
                    response
                        .headers_mut()
                        .insert(header::ETAG, HeaderValue::from_static("\"a::2\""));
                    response
                }),
            )
            .route(
                "/own",
                get(|| async {
                    Problem::new(StatusCode::CONFLICT)
                        .with_instance("urn:example:own")
                        .into_response()
                }),
            )
            .route(
                "/json",
                get(|| async {
                    Response::builder()
                        .status(StatusCode::CONFLICT)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from("{\"message\":\"no\"}"))
                        .expect("a response")
                }),
            )
            .layer(InstanceLayer)
            .layer(axum::middleware::from_fn(
                |mut request: axum::extract::Request, next: axum::middleware::Next| async move {
                    request.extensions_mut().insert(RequestId::new(ID, false));
                    next.run(request).await
                },
            ))
    }

    async fn call(path: &str) -> (StatusCode, http::HeaderMap, Vec<u8>) {
        let response = app()
            .oneshot(
                http::Request::builder()
                    .uri(path)
                    .body(Body::empty())
                    .expect("the request builds"),
            )
            .await
            .expect("served");
        let status = response.status();
        let headers = response.headers().clone();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("the body reads");
        (status, headers, body.to_vec())
    }

    #[tokio::test]
    async fn a_product_problem_takes_the_request_id_as_its_instance() {
        let (status, headers, body) = call("/problem").await;
        assert_eq!(StatusCode::CONFLICT, status);
        assert_eq!("application/problem+json", headers[header::CONTENT_TYPE]);
        assert_eq!("\"a::2\"", headers[header::ETAG], "its headers are kept");
        let json: serde_json::Value = serde_json::from_slice(&body).expect("JSON");
        assert_eq!(
            serde_json::json!(format!("urn:uuid:{ID}")),
            json["instance"]
        );
        assert_eq!(serde_json::json!(["P-STATE"]), json["codes"]);
        assert_eq!(
            serde_json::json!("the state refuses the move"),
            json["detail"]
        );
    }

    #[tokio::test]
    async fn an_own_instance_and_another_body_pass_untouched() {
        let (_, _, body) = call("/own").await;
        let json: serde_json::Value = serde_json::from_slice(&body).expect("JSON");
        assert_eq!(serde_json::json!("urn:example:own"), json["instance"]);
        let (status, headers, body) = call("/json").await;
        assert_eq!(StatusCode::CONFLICT, status);
        assert_eq!("application/json", headers[header::CONTENT_TYPE]);
        assert_eq!(b"{\"message\":\"no\"}".to_vec(), body);
    }
}
