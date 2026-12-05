// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The security headers of an API response, which the stack sets outermost.
//!
//! The set follows the OWASP Secure Headers Project
//! (<https://owasp.org/www-project-secure-headers/>) for a JSON API whose
//! responses carry patient data:
//!
//! | Header | Value | Authority |
//! | --- | --- | --- |
//! | `Cache-Control` | `no-store` | RFC 9111 §5.2.2.5 |
//! | `X-Content-Type-Options` | `nosniff` | WHATWG Fetch, the `X-Content-Type-Options` header |
//! | `Referrer-Policy` | `strict-origin-when-cross-origin` | W3C Referrer Policy §3 |
//! | `Cross-Origin-Resource-Policy` | `same-site` | WHATWG Fetch, the `Cross-Origin-Resource-Policy` header |
//! | `X-Frame-Options` | `DENY` | RFC 7034 §2.1 |
//! | `Content-Security-Policy` | `default-src 'none'; frame-ancestors 'none'` | W3C Content Security Policy Level 3 §6.1.3, §6.4.2 |
//! | `Strict-Transport-Security` | `max-age=31536000`, only when the listener serves TLS | RFC 6797 §6.1, §7.2 |
//!
//! `no-store` keeps a patient record out of every cache, and an `ETag` beside
//! it still serves a conditional request. The referrer policy keeps a path
//! that names a record out of a cross-origin `Referer`. The policy and the
//! framing refusal cover the HTML an API origin can still serve, such as an
//! error page.
//!
//! The stack sets a header only when the response lacks it, so a route that
//! sets its own `Content-Security-Policy` or `Cache-Control` keeps it, and an
//! operator console keeps every header the `console` feature's middleware
//! sets. A route tree that answers with headers of its own design
//! opts out with [`exempt`]; the refusals the stack writes itself never reach
//! that tree, so they keep the set.
//!
//! `Strict-Transport-Security` is sent only when the section's listener
//! serves TLS itself (`[server.tls]`). A browser ignores the header over
//! plain HTTP (RFC 6797 §8.1), and the server must not send it there
//! (§7.2); behind a proxy that terminates TLS, the proxy owns it.
//! `includeSubDomains` is left out, because a product does not decide for
//! the hosts beside it (§6.1.2).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, ready};

use axum::extract::Request;
use axum::response::Response;
use http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, REFERRER_POLICY, STRICT_TRANSPORT_SECURITY,
    X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use http::{HeaderMap, HeaderName, HeaderValue};

/// The `Cross-Origin-Resource-Policy` header.
const CROSS_ORIGIN_RESOURCE_POLICY: HeaderName =
    HeaderName::from_static("cross-origin-resource-policy");

/// The headers every API response carries, with their values.
const SET: [(HeaderName, &str); 6] = [
    (CACHE_CONTROL, "no-store"),
    (X_CONTENT_TYPE_OPTIONS, "nosniff"),
    (REFERRER_POLICY, "strict-origin-when-cross-origin"),
    (CROSS_ORIGIN_RESOURCE_POLICY, "same-site"),
    (X_FRAME_OPTIONS, "DENY"),
    (
        CONTENT_SECURITY_POLICY,
        "default-src 'none'; frame-ancestors 'none'",
    ),
];

/// One year, the `max-age` the OWASP Secure Headers Project names.
const HSTS: &str = "max-age=31536000";

/// The marker [`exempt`] puts on a response.
#[derive(Debug, Clone, Copy)]
struct Exempt;

/// Marks a response as one the stack adds no security header to.
///
/// Mount it on a route tree whose headers are its own, with
/// `axum::middleware::map_response(api_headers::exempt)`.
///
/// # Examples
///
/// ```
/// use axum::Router;
/// use axum::routing::get;
/// use ferrohealth_server::api_headers;
///
/// let site: Router = Router::new()
///     .route("/", get(|| async { "<!doctype html>" }))
///     .layer(axum::middleware::map_response(api_headers::exempt));
/// # let _ = site;
/// ```
#[expect(
    clippy::unused_async,
    reason = "axum's map_response middleware takes an async function"
)]
pub async fn exempt(mut response: Response) -> Response {
    response.extensions_mut().insert(Exempt);
    response
}

/// Whether the listener serves TLS itself, which admits
/// `Strict-Transport-Security`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Transport {
    pub(crate) tls: bool,
}

/// The layer the stack mounts outermost, with the headers it sets built
/// once.
#[derive(Debug, Clone)]
pub(crate) struct ApiHeadersLayer(Arc<HeaderMap>);

impl ApiHeadersLayer {
    /// The layer for a listener of `transport`.
    pub(crate) fn new(transport: Transport) -> Self {
        // NOTE: no specification governs this: our own design; room for the set and a
        // response's own headers, so no response grows the map it starts from.
        let mut headers = HeaderMap::with_capacity(16);
        for (name, value) in SET {
            headers.insert(name, HeaderValue::from_static(value));
        }
        if transport.tls {
            headers.insert(STRICT_TRANSPORT_SECURITY, HeaderValue::from_static(HSTS));
        }
        Self(Arc::new(headers))
    }
}

impl<S> tower::Layer<S> for ApiHeadersLayer {
    type Service = ApiHeaders<S>;

    fn layer(&self, inner: S) -> Self::Service {
        ApiHeaders {
            headers: Arc::clone(&self.0),
            inner,
        }
    }
}

/// The service of [`ApiHeadersLayer`].
#[derive(Debug, Clone)]
pub(crate) struct ApiHeaders<S> {
    headers: Arc<HeaderMap>,
    inner: S,
}

impl<S> tower::Service<Request> for ApiHeaders<S>
where
    S: tower::Service<Request, Response = Response>,
{
    type Response = Response;
    type Error = S::Error;
    type Future = ApiHeadersFuture<S::Future>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, request: Request) -> Self::Future {
        ApiHeadersFuture {
            headers: Arc::clone(&self.headers),
            inner: self.inner.call(request),
        }
    }
}

pin_project_lite::pin_project! {
    /// The future of [`ApiHeaders`].
    pub(crate) struct ApiHeadersFuture<F> {
        headers: Arc<HeaderMap>,
        #[pin]
        inner: F,
    }
}

impl<F, E> Future for ApiHeadersFuture<F>
where
    F: Future<Output = Result<Response, E>>,
{
    type Output = Result<Response, E>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.project();
        let response = ready!(this.inner.poll(cx))?;
        Poll::Ready(Ok(set(this.headers, response)))
    }
}

/// Sets the headers of `set` that `response` lacks, unless it is exempt.
///
/// The response starts from a copy of `set` and its own headers replace any
/// of the same name, every value kept (http 1 `HeaderMap`, `Extend`), which
/// costs less than looking each header of `set` up in the response.
fn set(set: &HeaderMap, mut response: Response) -> Response {
    if response.extensions().get::<Exempt>().is_some() {
        return response;
    }
    let own = std::mem::replace(response.headers_mut(), set.clone());
    response.headers_mut().extend(own);
    response
}
