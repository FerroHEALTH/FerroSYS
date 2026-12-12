// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What the request span costs a request whose handler polls an instrumented
//! stream, as a sqlx row stream polls under `in_current_span`.
//!
//! Each request runs under the subscriber `Telemetry::layers` builds with no
//! OTLP exporter and the default filter, writing its line to a sink.
//! `request_span/json` renders the `json` console and `request_span/pretty`
//! the `pretty` one; `polls` is how often the handler's stream is polled.
#![allow(
    clippy::expect_used,
    missing_docs,
    reason = "a benchmark harness fails loud, like a test binary"
)]

use std::hint::black_box;

use axum::Router;
use axum::body::Body;
use axum::routing::get;
use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use ferrohealth_telemetry::request_log::RequestLog;
use ferrohealth_telemetry::section::{Format, TelemetrySection};
use ferrohealth_telemetry::telemetry::{Console, Service, Telemetry};
use tower::ServiceExt as _;
use tracing::Instrument as _;
use tracing_subscriber::layer::SubscriberExt as _;

/// A handler that polls `polls` times, each poll under the current span.
fn app(polls: usize) -> Router {
    Router::new()
        .route(
            "/rows/{id}",
            get(move || async move {
                for _ in 0..polls {
                    tokio::task::yield_now().in_current_span().await;
                }
                "rows"
            }),
        )
        .layer(RequestLog::default())
}

fn request_span(c: &mut Criterion) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("runtime");
    let mut group = c.benchmark_group("request_span");
    for format in [Format::Json, Format::Pretty] {
        let section = TelemetrySection {
            format,
            ..TelemetrySection::default()
        };
        let telemetry = Telemetry::new(&section, Service::new("ferrosys", "bench"))
            .expect("the telemetry builds");
        let subscriber = tracing_subscriber::registry().with(
            telemetry
                .layers(&section, &Console::new(false, None), std::io::sink)
                .expect("the layers build")
                .layers,
        );
        let _default = tracing::subscriber::set_default(subscriber);
        let name = match format {
            Format::Json => "json",
            _ => "pretty",
        };
        for polls in [1_usize, 64] {
            let router = app(polls);
            group.bench_with_input(BenchmarkId::new(name, polls), &polls, |b, _| {
                b.iter(|| {
                    let request = http::Request::get("/rows/7")
                        .body(Body::empty())
                        .expect("request");
                    runtime.block_on(async {
                        let response = router.clone().oneshot(request).await.expect("response");
                        black_box(
                            axum::body::to_bytes(response.into_body(), usize::MAX)
                                .await
                                .expect("body"),
                        )
                    })
                });
            });
        }
    }
    group.finish();
}

criterion_group!(benches, request_span);
criterion_main!(benches);
