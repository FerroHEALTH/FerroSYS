// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The heap allocations of one request through the stack.

// NOTE: no specification governs this: our own design; `allocation-counter` counts in
// the whole binary's allocator, so this test runs alone in its own binary.
#![cfg(test)]

use std::convert::Infallible;
use std::pin::Pin;
use std::task::{Context, Poll};

use axum::Router;
use axum::body::{Body, Bytes, HttpBody};
use axum::routing::{get, post};
use ferrohealth_health::lifecycle::Lifecycle;
use ferrohealth_health::registry::Registry;
use http::StatusCode;
use hyper::body::{Frame, SizeHint};
use tower::ServiceExt as _;

use ferrohealth_server::health::Health;
use ferrohealth_server::section::{BasePath, ServerSection};
use ferrohealth_server::stack::{Stack, StackPolicy};

// NOTE: #570; the figure measured for this request, 56 in 0.16.1 and 57 in 0.16.2 and 0.12.0.
const CEILING: u64 = 56;

// NOTE: #570; the bytes measured for this request on Linux (CI) and on macOS, which differ
// by target; on macOS 0.16.1 took 12948 and 0.16.2 took 13715.
#[cfg(target_os = "linux")]
const CEILING_BYTES: u64 = 12_948;
#[cfg(not(target_os = "linux"))]
const CEILING_BYTES: u64 = 12_924;

// NOTE: #570; the figure measured for one refusal past the bound, 40 before #554, 37 after.
const REFUSAL_CEILING: u64 = 36;

// NOTE: #570; the bytes measured for one refusal past the bound on Linux (CI) and on
// macOS; on macOS 0.16.2 took 5610.
#[cfg(target_os = "linux")]
const REFUSAL_CEILING_BYTES: u64 = 4_827;
#[cfg(not(target_os = "linux"))]
const REFUSAL_CEILING_BYTES: u64 = 4_819;

async fn send(app: Router) -> StatusCode {
    let response = app
        .oneshot(
            http::Request::builder()
                .uri("/ferrosys/fhir/Patient/1")
                .body(Body::empty())
                .expect("the request builds"),
        )
        .await
        .expect("the request is served");
    let status = response.status();
    axum::body::to_bytes(response.into_body(), 4096)
        .await
        .expect("the body");
    status
}

#[test]
fn one_admitted_request_allocates_no_more_than_the_ceiling() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the runtime");
    let lifecycle = Lifecycle::default();
    lifecycle.booted();
    let section = ServerSection {
        base_path: BasePath::new("/ferrosys").expect("a base path"),
        ..ServerSection::default()
    };
    let product = Router::new().route("/fhir/Patient/{id}", get(|| async { "ok" }));
    let app = Stack::new(
        product,
        Health::new(Registry::default(), lifecycle),
        &section,
        StackPolicy::default(),
    )
    .into_router();
    assert_eq!(StatusCode::OK, runtime.block_on(send(app.clone())));
    let app = app.clone();
    let mut status = None;
    let info = allocation_counter::measure(|| status = Some(runtime.block_on(send(app))));
    let (allocations, bytes) = (info.count_total, info.bytes_total);
    let status = status.expect("the request ran");
    assert_eq!(StatusCode::OK, status);
    assert!(
        allocations <= CEILING,
        "one request allocated {allocations} times, above the ceiling of {CEILING}"
    );
    assert!(
        bytes <= CEILING_BYTES,
        "one request allocated {bytes} bytes, above the ceiling of {CEILING_BYTES}"
    );
}

#[test]
fn one_refusal_past_the_bound_allocates_no_more_than_its_ceiling() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the runtime");
    let lifecycle = Lifecycle::default();
    lifecycle.booted();
    let section = ServerSection {
        base_path: BasePath::new("/ferrosys").expect("a base path"),
        max_concurrent_requests: std::num::NonZeroUsize::MIN,
        max_waiting_requests: 0,
        ..ServerSection::default()
    };
    let release = std::sync::Arc::new(tokio::sync::Semaphore::new(0));
    let entered = std::sync::Arc::new(tokio::sync::Notify::new());
    let (gate, signal) = (
        std::sync::Arc::clone(&release),
        std::sync::Arc::clone(&entered),
    );
    let product = Router::new()
        .route("/fhir/Patient/{id}", get(|| async { "ok" }))
        .route(
            "/held",
            get(move || {
                let (gate, signal) = (std::sync::Arc::clone(&gate), std::sync::Arc::clone(&signal));
                async move {
                    signal.notify_one();
                    let _slot = gate.acquire().await.expect("the gate stays open");
                    "held"
                }
            }),
        );
    let app = Stack::new(
        product,
        Health::new(Registry::default(), lifecycle),
        &section,
        StackPolicy::default(),
    )
    .into_router();
    let held = runtime.spawn(
        app.clone().oneshot(
            http::Request::builder()
                .uri("/ferrosys/held")
                .body(Body::empty())
                .expect("the request builds"),
        ),
    );
    runtime.block_on(entered.notified());
    assert_eq!(
        StatusCode::SERVICE_UNAVAILABLE,
        runtime.block_on(send(app.clone()))
    );
    let mut status = None;
    let info = allocation_counter::measure(|| status = Some(runtime.block_on(send(app.clone()))));
    let (allocations, bytes) = (info.count_total, info.bytes_total);
    assert_eq!(Some(StatusCode::SERVICE_UNAVAILABLE), status);
    release.add_permits(1);
    let held = runtime.block_on(held).expect("the held request ends");
    assert_eq!(
        StatusCode::OK,
        held.expect("the held request is served").status()
    );
    assert!(
        allocations <= REFUSAL_CEILING,
        "one refusal allocated {allocations} times, above the ceiling of {REFUSAL_CEILING}"
    );
    assert!(
        bytes <= REFUSAL_CEILING_BYTES,
        "one refusal allocated {bytes} bytes, above the ceiling of {REFUSAL_CEILING_BYTES}"
    );
}

/// A body of one frame that declares no upper bound, so the edge watches it
/// against the limit unless the request declares its length.
struct Unbounded(Option<Bytes>);

impl HttpBody for Unbounded {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        Poll::Ready(self.0.take().map(|data| Ok(Frame::data(data))))
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::default()
    }
}

/// The allocations of one `POST` of [`Unbounded`] that the handler reads
/// whole, with a `Content-Length` when `declared`; the request is built
/// outside the count.
fn posted(runtime: &tokio::runtime::Runtime, app: &Router, declared: bool) -> u64 {
    let request = || {
        let builder = http::Request::builder()
            .method("POST")
            .uri("/ferrosys/sink");
        let builder = if declared {
            builder.header(http::header::CONTENT_LENGTH, "4")
        } else {
            builder
        };
        builder
            .body(Body::new(Unbounded(Some(Bytes::from_static(b"body")))))
            .expect("the request builds")
    };
    let send = |request: http::Request<Body>| async {
        let response = app
            .clone()
            .oneshot(request)
            .await
            .expect("the request is served");
        let status = response.status();
        axum::body::to_bytes(response.into_body(), 4096)
            .await
            .expect("the body");
        status
    };
    assert_eq!(StatusCode::OK, runtime.block_on(send(request())));
    let request = request();
    let mut status = None;
    let allocations =
        allocation_counter::measure(|| status = Some(runtime.block_on(send(request)))).count_total;
    assert_eq!(Some(StatusCode::OK), status);
    allocations
}

#[test]
fn a_body_watched_against_the_limit_costs_no_more_than_one_of_declared_length() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the runtime");
    let lifecycle = Lifecycle::default();
    lifecycle.booted();
    let section = ServerSection {
        base_path: BasePath::new("/ferrosys").expect("a base path"),
        ..ServerSection::default()
    };
    let product = Router::new().route(
        "/sink",
        post(|body: Bytes| async move { body.len().to_string() }),
    );
    let app = Stack::new(
        product,
        Health::new(Registry::default(), lifecycle),
        &section,
        StackPolicy::default(),
    )
    .into_router();
    let declared = posted(&runtime, &app, true);
    let watched = posted(&runtime, &app, false);
    assert_eq!(
        declared, watched,
        "a body of undeclared length allocated {watched} times, one of declared length {declared}"
    );
}

/// Reads `body` frame by frame and answers its length, allocating for
/// nothing but the answer, so a body of bytes costs what an ended one does.
async fn count(mut body: Body) -> String {
    let mut length = 0;
    while let Some(Ok(frame)) = http_body_util::BodyExt::frame(&mut body).await {
        length += frame.data_ref().map_or(0, Bytes::len);
    }
    length.to_string()
}

/// The allocations of one `POST` of the buffered `body`, with its
/// `Content-Length`, that the handler reads whole; the request is built
/// outside the count.
fn buffered(runtime: &tokio::runtime::Runtime, app: &Router, body: &'static [u8]) -> u64 {
    let request = || {
        http::Request::builder()
            .method("POST")
            .uri("/ferrosys/sink")
            .header(http::header::CONTENT_LENGTH, body.len().to_string())
            .body(Body::from(Bytes::from_static(body)))
            .expect("the request builds")
    };
    let send = |request: http::Request<Body>| async {
        let response = app
            .clone()
            .oneshot(request)
            .await
            .expect("the request is served");
        let status = response.status();
        axum::body::to_bytes(response.into_body(), 4096)
            .await
            .expect("the body");
        status
    };
    assert_eq!(StatusCode::OK, runtime.block_on(send(request())));
    let request = request();
    let mut status = None;
    let allocations =
        allocation_counter::measure(|| status = Some(runtime.block_on(send(request)))).count_total;
    assert_eq!(Some(StatusCode::OK), status);
    allocations
}

#[test]
fn a_body_already_in_memory_costs_the_watch_nothing() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the runtime");
    let lifecycle = Lifecycle::default();
    lifecycle.booted();
    let section = ServerSection {
        base_path: BasePath::new("/ferrosys").expect("a base path"),
        ..ServerSection::default()
    };
    let product = Router::new().route("/sink", post(count));
    let app = Stack::new(
        product,
        Health::new(Registry::default(), lifecycle),
        &section,
        StackPolicy::default(),
    )
    .into_router();
    let ended = buffered(&runtime, &app, b"");
    let in_memory = buffered(&runtime, &app, b"body");
    assert_eq!(
        ended, in_memory,
        "a body in memory allocated {in_memory} times, an ended one {ended}"
    );
}
