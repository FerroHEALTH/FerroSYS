// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A temporary probe of what each step of a refusal costs, for #554.

use std::time::Duration;

use axum::response::IntoResponse as _;
use http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, REFERRER_POLICY, RETRY_AFTER,
    X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use http::{HeaderMap, HeaderName, HeaderValue, StatusCode};

fn cpu() -> Duration {
    let spent = rustix::time::clock_gettime(rustix::time::ClockId::ThreadCPUTime);
    Duration::new(
        u64::try_from(spent.tv_sec).expect("positive"),
        u32::try_from(spent.tv_nsec).expect("below a second"),
    )
}

fn each(name: &str, mut step: impl FnMut()) {
    const N: u32 = 20_000;
    for _ in 0..N {
        step();
    }
    let mut best = Duration::MAX;
    for _ in 0..5 {
        let before = cpu();
        for _ in 0..N {
            step();
        }
        best = best.min(cpu().saturating_sub(before));
    }
    eprintln!("PROBE {name}: {:?}", best / N);
}

const SET: [(HeaderName, &str); 6] = [
    (CACHE_CONTROL, "no-store"),
    (X_CONTENT_TYPE_OPTIONS, "nosniff"),
    (REFERRER_POLICY, "strict-origin-when-cross-origin"),
    (
        HeaderName::from_static("cross-origin-resource-policy"),
        "same-site",
    ),
    (X_FRAME_OPTIONS, "DENY"),
    (
        CONTENT_SECURITY_POLICY,
        "default-src 'none'; frame-ancestors 'none'",
    ),
];

fn base() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    headers.insert(
        HeaderName::from_static("x-request-id"),
        HeaderValue::from_static("67e55044-10b1-426f-9247-bb680e5fe0c8"),
    );
    headers.insert(RETRY_AFTER, HeaderValue::from(1_u64));
    headers
}

#[derive(Clone, Copy)]
struct Mark;

#[test]
fn probe_refusal_steps() {
    each("uuid_new_v4", || {
        std::hint::black_box(uuid::Uuid::new_v4());
    });
    each("uuid_v4_hyphenate", || {
        let mut buffer = uuid::Uuid::encode_buffer();
        std::hint::black_box(
            uuid::Uuid::new_v4()
                .hyphenated()
                .encode_lower(&mut buffer)
                .len(),
        );
    });
    let id = uuid::Uuid::new_v4().to_string();
    let body = ferrohealth_server::problem::refusal_body();
    let uri: http::Uri = "/fhir/Patient/7".parse().expect("a uri");
    each("refusal_body", || {
        std::hint::black_box(body(
            &uri,
            ferrohealth_server::request_id::RequestIds::new(&id, None),
            StatusCode::SERVICE_UNAVAILABLE,
            "the server is busy; retry later",
        ));
    });
    each("header_from_str", || {
        std::hint::black_box(HeaderValue::from_str(&id).expect("legal"));
    });
    each("bare_503", || {
        std::hint::black_box(
            (
                StatusCode::SERVICE_UNAVAILABLE,
                [(RETRY_AFTER, "1")],
                "the server is busy; retry later",
            )
                .into_response(),
        );
    });
    each("headers_base3", || {
        std::hint::black_box(base());
    });
    each("headers_base3_set6", || {
        let mut headers = base();
        for (name, value) in SET {
            headers
                .entry(name)
                .or_insert(HeaderValue::from_static(value));
        }
        std::hint::black_box(headers);
    });
    let mut full = base();
    for (name, value) in SET {
        full.insert(name, HeaderValue::from_static(value));
    }
    each("headers_clone9", || {
        std::hint::black_box(full.clone());
    });
    let mut template = HeaderMap::new();
    for (name, value) in SET {
        template.insert(name, HeaderValue::from_static(value));
    }
    each("template_clone_extend3", || {
        let own = base();
        let mut headers = template.clone();
        headers.extend(own);
        std::hint::black_box(headers);
    });
    let mut wide = HeaderMap::with_capacity(16);
    for (name, value) in SET {
        wide.insert(name, HeaderValue::from_static(value));
    }
    each("wide_template_clone_extend3", || {
        let own = base();
        let mut headers = wide.clone();
        headers.extend(own);
        std::hint::black_box(headers);
    });
    each("extensions_insert_get", || {
        let mut extensions = http::Extensions::new();
        extensions.insert(Mark);
        std::hint::black_box(extensions.get::<Mark>().is_some());
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    runtime.block_on(async {
        let telemetry = ferrohealth_telemetry::telemetry::Telemetry::new(
            &ferrohealth_telemetry::section::TelemetrySection::default(),
            ferrohealth_telemetry::telemetry::Service::new("probe", "0.0.0"),
        )
        .expect("the telemetry");
        let counter = telemetry.meter("probe").u64_counter("probe").build();
        each("counter_with_attribute", || {
            counter.add(1, &[opentelemetry::KeyValue::new("r", "queue_full")]);
        });
        each("counter_bare", || counter.add(1, &[]));
        each("tokio_instant_now", || {
            std::hint::black_box(tokio::time::Instant::now());
        });
    });
}
