// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The server's request id as the `instance` of a product's own problem.
//!
//! [`Problem`](super::Problem)'s answer without an `instance` carries the
//! [`Pending`] marker, and [`InstanceLayer`], innermost in the stack, adds
//! the request id as a `urn:uuid:` URI (RFC 9457 §3.1.5, RFC 9562 §4) to the
//! `application/problem+json` body the response carries when it leaves the
//! product, so the members a product wrote after `into_response` are kept.
//! A body with an `instance` of its own, a body of another media type and
//! one that is not a JSON object pass untouched, as does every response
//! without the marker. No specification governs where the id comes from:
//! our own design.

#![expect(
    clippy::disallowed_types,
    reason = "this module adds the instance member to a problem document read as a JSON object (RFC 9457 section 3)"
)]

use std::pin::Pin;
use std::task::{Context, Poll, ready};

use axum::body::{Body, Bytes, HttpBody};
use axum::response::Response;
use ferrohealth_telemetry::request_log::RequestId;
use http::header;
use http::{Request, response::Parts};
use http_body_util::BodyExt as _;
use http_body_util::combinators::Collect;
use hyper::body::Frame;
use serde_json::Value;

use super::MEDIA_TYPE;

/// The mark of an answer written from a problem without an `instance`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Pending;

/// The length of a hyphenated UUID, the form the server mints its ids in.
const ID_LENGTH: usize = uuid::fmt::Hyphenated::LENGTH;

// NOTE: no specification governs this: our own design; a problem body past it passes
// untouched rather than be held whole in memory a second time.
const BODY_LIMIT: u64 = 1 << 20;

/// The layer the stack mounts innermost.
#[derive(Debug, Clone, Copy)]
pub(crate) struct InstanceLayer;

impl<S> tower::Layer<S> for InstanceLayer {
    type Service = Instance<S>;

    fn layer(&self, inner: S) -> Self::Service {
        Instance { inner }
    }
}

/// The service of [`InstanceLayer`]: adds the request's server id to each
/// marked problem body as its `instance`, keeping the status and every
/// header but the length.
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
            state: State::Inner {
                inner: self.inner.call(request),
            },
        }
    }
}

pin_project_lite::pin_project! {
    /// The future of [`Instance`].
    pub(crate) struct InstanceFuture<F> {
        id: Option<[u8; ID_LENGTH]>,
        #[pin]
        state: State<F>,
    }
}

pin_project_lite::pin_project! {
    /// Where [`InstanceFuture`] is: waiting on the product, or reading the
    /// problem body it answered.
    #[project = StateProj]
    enum State<F> {
        Inner {
            #[pin]
            inner: F,
        },
        Read {
            #[pin]
            body: Collect<Body>,
            parts: Parts,
            urn: String,
        },
        Done,
    }
}

impl<F: Future<Output = Result<Response, E>>, E> Future for InstanceFuture<F> {
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let mut this = self.project();
        loop {
            match this.state.as_mut().project() {
                StateProj::Inner { inner } => {
                    let response = ready!(inner.poll(cx))?;
                    match readable(*this.id, response) {
                        Ok((parts, body, urn)) => this.state.set(State::Read {
                            body: body.collect(),
                            parts,
                            urn,
                        }),
                        Err(response) => return Poll::Ready(Ok(response)),
                    }
                }
                StateProj::Read { body, parts, urn } => {
                    let read = ready!(body.poll(cx));
                    let parts = std::mem::replace(parts, Response::new(()).into_parts().0);
                    let body = match read {
                        Ok(read) => Body::from(identified(read.to_bytes(), urn)),
                        Err(error) => Body::new(Failed(Some(error))),
                    };
                    this.state.set(State::Done);
                    return Poll::Ready(Ok(Response::from_parts(parts, body)));
                }
                StateProj::Done => return Poll::Pending,
            }
        }
    }
}

/// The parts, the body and the `instance` of `response` when it answers a
/// marked problem body this layer reads; otherwise `response` as it is.
fn readable(
    id: Option<[u8; ID_LENGTH]>,
    mut response: Response,
) -> Result<(Parts, Body, String), Response> {
    if response.extensions_mut().remove::<Pending>().is_none() {
        return Err(response);
    }
    let problem = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|essence| essence.trim().eq_ignore_ascii_case(MEDIA_TYPE));
    let small = response
        .body()
        .size_hint()
        .exact()
        .is_some_and(|length| length <= BODY_LIMIT);
    let id = id.and_then(|id| uuid::Uuid::try_parse_ascii(&id).ok());
    let (Some(id), true, true) = (id, problem, small) else {
        return Err(response);
    };
    let (mut parts, body) = response.into_parts();
    parts.headers.remove(header::CONTENT_LENGTH);
    Ok((parts, body, id.urn().to_string()))
}

/// `body` with `urn` as its `instance`, when it is a JSON object without one.
fn identified(body: Bytes, urn: &str) -> Bytes {
    // NOTE: RFC 9457 §3; a body that is not a JSON object is no problem to add a member to.
    let Ok(Value::Object(mut problem)) = serde_json::from_slice::<Value>(&body) else {
        return body;
    };
    if problem.contains_key("instance") {
        return body;
    }
    problem.insert("instance".to_owned(), Value::from(urn));
    Bytes::from(Value::Object(problem).to_string())
}

/// The body of a problem whose read failed: it answers the read's error.
struct Failed(Option<axum::Error>);

impl HttpBody for Failed {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        Poll::Ready(self.get_mut().0.take().map(Err))
    }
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
