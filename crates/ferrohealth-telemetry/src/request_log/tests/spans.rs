// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The request span: the trace parent and the span status.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::request_log::{RequestId, RequestLog};
use crate::section::{Format, TelemetrySection};
use crate::telemetry::{Console, Service, Telemetry};
use axum::Router;
use axum::body::Body;
use axum::routing::get;
use opentelemetry::trace::{SpanId, TraceId};
use opentelemetry_sdk::trace::{InMemorySpanExporter, SdkTracerProvider};
use tower::ServiceExt as _;
use tracing::Instrument as _;
use tracing::instrument::WithSubscriber as _;
use tracing_subscriber::layer::SubscriberExt as _;

use super::{Capture, app, get_request, request};

#[tokio::test]
async fn a_client_traceparent_is_never_the_parent_of_the_request_span() {
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let telemetry = Telemetry::with_tracers(Service::new("ferrosys", "0.0.0"), provider);
    let section = TelemetrySection::default();
    let subscriber = tracing_subscriber::registry().with(
        telemetry
            .layers(&section, &Console::new(false, None), std::io::sink)
            .expect("the layers build")
            .layers,
    );
    let _default = tracing::subscriber::set_default(subscriber);
    let response = app(RequestLog::default())
        .oneshot(request())
        .await
        .expect("the request is served");
    assert_eq!(http::StatusCode::OK, response.status());
    // The simple exporter exports each span as it ends, so no flush is needed.
    let spans = exporter.get_finished_spans().expect("the spans");
    telemetry.shutdown().expect("the providers stop");
    assert_eq!(1, spans.len(), "one span: the request's");
    let span = spans.first().expect("the request span");
    assert_eq!("GET /fhir/Patient/{id}", span.name);
    assert_eq!(opentelemetry::trace::SpanKind::Server, span.span_kind);
    assert_eq!(opentelemetry::trace::Status::Unset, span.status);
    assert_eq!(SpanId::INVALID, span.parent_span_id, "the span is a root");
    assert_ne!(
        TraceId::from_hex("4bf92f3577b34da6a3ce929d0e0e4736").expect("the client's trace id"),
        span.span_context.trace_id(),
        "the trace is the server's own"
    );
    let route = span
        .attributes
        .iter()
        .find(|kv| kv.key.as_str() == "http.route")
        .map(|kv| kv.value.to_string());
    assert_eq!(Some("/fhir/Patient/{id}".to_owned()), route);
    let status = span
        .attributes
        .iter()
        .find(|kv| kv.key.as_str() == "http.response.status_code")
        .map(|kv| kv.value.to_string());
    assert_eq!(Some("200".to_owned()), status);
}

#[test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn an_unknown_method_is_other_everywhere_and_a_server_error_marks_the_span() {
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let telemetry = Telemetry::with_tracers(Service::new("ferrosys", "0.0.0"), provider);
    let section = TelemetrySection {
        format: Format::Json,
        ..TelemetrySection::default()
    };
    let capture = Capture::default();
    let subscriber = tracing_subscriber::registry().with(
        telemetry
            .layers(&section, &Console::new(false, None), capture.clone())
            .expect("the layers build")
            .layers,
    );
    let app = Router::new()
        .route("/v1/query/aql", axum::routing::any(|| async { "ok" }))
        .route("/broken", get(|| async { http::StatusCode::BAD_GATEWAY }))
        .layer(RequestLog::default());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("the runtime builds");
    tracing::subscriber::with_default(subscriber, || {
        for (method, uri) in [
            ("QZ7METHOD", "/v1/query/aql"),
            ("POST", "/v1/query/aql"),
            ("GET", "/broken"),
            ("GET", "/elsewhere"),
        ] {
            let request = http::Request::builder()
                .method(method)
                .uri(uri)
                .body(Body::empty())
                .expect("the request builds");
            runtime
                .block_on(app.clone().oneshot(request))
                .expect("the request is served");
        }
    });
    let spans = exporter.get_finished_spans().expect("the spans");
    telemetry.shutdown().expect("the providers stop");
    let seen: Vec<(String, String, opentelemetry::trace::Status)> = spans
        .iter()
        .map(|span| {
            let method = span
                .attributes
                .iter()
                .find(|kv| kv.key.as_str() == "http.request.method")
                .map_or_default(|kv| kv.value.to_string());
            assert_eq!(opentelemetry::trace::SpanKind::Server, span.span_kind);
            (span.name.to_string(), method, span.status.clone())
        })
        .collect();
    assert_eq!(
        vec![
            (
                "HTTP /v1/query/aql".to_owned(),
                "_OTHER".to_owned(),
                opentelemetry::trace::Status::Unset
            ),
            (
                "POST /v1/query/aql".to_owned(),
                "POST".to_owned(),
                opentelemetry::trace::Status::Unset
            ),
            (
                "GET /broken".to_owned(),
                "GET".to_owned(),
                opentelemetry::trace::Status::error("")
            ),
            (
                "GET".to_owned(),
                "GET".to_owned(),
                opentelemetry::trace::Status::Unset
            ),
        ],
        seen
    );
    let text = capture.text();
    let methods: Vec<String> = text
        .lines()
        .map(|line| {
            let line: serde_json::Value = serde_json::from_str(line).expect("a JSON line");
            line["method"].as_str().unwrap_or_default().to_owned()
        })
        .collect();
    assert_eq!(vec!["_OTHER", "POST", "GET", "GET"], methods);
    assert!(!text.contains("QZ7METHOD"), "{text}");
    assert!(
        !format!("{spans:?}").contains("QZ7METHOD"),
        "no span carries the client's token"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_event_checked_and_never_written_takes_no_request_span_from_the_export() {
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let telemetry = Telemetry::with_tracers(Service::new("ferrosys", "0.0.0"), provider);
    let section = TelemetrySection::default();
    let dispatch = tracing::Dispatch::new(
        tracing_subscriber::registry().with(
            telemetry
                .layers(&section, &Console::new(false, None), std::io::sink)
                .expect("the layers build")
                .layers,
        ),
    );
    let requests = 64;
    let mut served = Vec::new();
    for _ in 0..requests {
        // An INFO event the console writes and the export never does, checked
        // the way `log::log_enabled!` checks it through `LogTracer`, with no
        // event after the check, and then a request on the same worker thread.
        served.push(tokio::spawn(
            async {
                assert!(tracing::enabled!(target: "sqlx::query", tracing::Level::INFO));
                app(RequestLog::default())
                    .oneshot(request())
                    .await
                    .expect("the request is served")
                    .status()
            }
            .with_subscriber(dispatch.clone()),
        ));
    }
    for status in served {
        assert_eq!(http::StatusCode::OK, status.await.expect("the task ends"));
    }
    let spans = exporter.get_finished_spans().expect("the spans");
    telemetry.shutdown().expect("the providers stop");
    assert_eq!(requests, spans.len(), "every request span is exported");
}

/// Serves one request to a handler that reports whether it runs in a span,
/// under the `json` console and `telemetry`, and returns that report and the
/// console's line.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn served_in_span(telemetry: &Telemetry) -> (bool, serde_json::Value) {
    let section = TelemetrySection {
        format: Format::Json,
        ..TelemetrySection::default()
    };
    let capture = Capture::default();
    let subscriber = tracing_subscriber::registry().with(
        telemetry
            .layers(&section, &Console::new(false, None), capture.clone())
            .expect("the layers build")
            .layers,
    );
    let in_span = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&in_span);
    let app = Router::new()
        .route(
            "/rows/{id}",
            get(move || async move {
                // A row stream polled the way sqlx polls one, under the current span.
                let current = async { !tracing::Span::current().is_none() }
                    .in_current_span()
                    .await;
                seen.store(current, Ordering::SeqCst);
                "rows"
            }),
        )
        .layer(RequestLog::default())
        .layer(axum::middleware::map_request(
            |mut request: axum::extract::Request| async move {
                request
                    .extensions_mut()
                    .insert(RequestId::new("srv-7", false));
                request
            },
        ));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("the runtime builds");
    let status = tracing::subscriber::with_default(subscriber, || {
        runtime
            .block_on(app.oneshot(get_request("/rows/999911120")))
            .expect("the request is served")
            .status()
    });
    assert_eq!(http::StatusCode::OK, status);
    let line = serde_json::from_str(capture.text().trim_end()).expect("one JSON line");
    (in_span.load(Ordering::SeqCst), line)
}

#[test]
fn the_json_console_with_no_export_opens_no_request_span_and_keeps_the_line() {
    let section = TelemetrySection {
        format: Format::Json,
        ..TelemetrySection::default()
    };
    let telemetry =
        Telemetry::new(&section, Service::new("ferrosys", "0.0.0")).expect("the telemetry builds");
    assert!(telemetry.tracer().is_none(), "no span export");
    let (in_span, line) = served_in_span(&telemetry);
    assert!(!in_span, "the handler runs in no span");
    assert_eq!("/rows/{id}", line["route"]);
    assert_eq!("GET", line["method"]);
    assert_eq!(200, line["status"]);
    assert_eq!("srv-7", line["request_id"]);
    assert_eq!(false, line["client_named"]);
}

#[test]
fn the_json_console_with_the_export_keeps_the_request_span_and_its_attributes() {
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let telemetry = Telemetry::with_tracers(Service::new("ferrosys", "0.0.0"), provider);
    let (in_span, line) = served_in_span(&telemetry);
    let spans = exporter.get_finished_spans().expect("the spans");
    telemetry.shutdown().expect("the providers stop");
    assert!(in_span, "the handler runs in the request span");
    assert_eq!("/rows/{id}", line["route"]);
    assert_eq!("srv-7", line["request_id"]);
    assert_eq!(1, spans.len(), "one span: the request's");
    let span = spans.first().expect("the request span");
    assert_eq!("GET /rows/{id}", span.name);
    assert_eq!(opentelemetry::trace::SpanKind::Server, span.span_kind);
    assert_eq!(opentelemetry::trace::Status::Unset, span.status);
    let attributes: BTreeMap<String, String> = span
        .attributes
        .iter()
        .map(|kv| (kv.key.as_str().to_owned(), kv.value.to_string()))
        .collect();
    assert_eq!(
        Some("GET"),
        attributes.get("http.request.method").map(String::as_str)
    );
    assert_eq!(
        Some("/rows/{id}"),
        attributes.get("http.route").map(String::as_str)
    );
    assert_eq!(
        Some("200"),
        attributes
            .get("http.response.status_code")
            .map(String::as_str)
    );
    assert_eq!(
        Some("srv-7"),
        attributes.get("request_id").map(String::as_str)
    );
    assert!(
        !format!("{attributes:?}").contains("999911120"),
        "no attribute carries the path"
    );
}
