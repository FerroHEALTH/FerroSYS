// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The response compression: the level the section names reaches the
//! encoder.

use axum::Router;
use axum::body::Body;
use axum::routing::get;
use tower::ServiceExt as _;

use ferrohealth_server::section::{CompressionLevel, ServerSection};
use ferrohealth_server::stack::{StackPolicy, app};

use super::{section, serving};

fn record() -> String {
    use std::fmt::Write as _;
    let mut text = String::new();
    for i in 0..400_u32 {
        writeln!(
            text,
            "{{\"patient\":{i},\"code\":\"{}\",\"value\":{}}}",
            i.wrapping_mul(7919) % 1000,
            i.wrapping_mul(104_729) % 977
        )
        .expect("a String takes every write");
    }
    text
}

async fn gzipped(level: Option<u8>) -> Vec<u8> {
    let mut section = ServerSection {
        compression_min_size: ferrohealth_config::units::ByteSize::ZERO,
        body_limit: ferrohealth_config::units::ByteSize::from_kib(64),
        ..section()
    };
    if let Some(level) = level {
        section.compression_level = CompressionLevel::try_from(level).expect("a level");
    }
    let product = Router::new().route("/record", get(|| async { record() }));
    let response = app(product, serving(), &section, StackPolicy::default())
        .oneshot(
            http::Request::builder()
                .uri("/ferrosys/record")
                .header(http::header::ACCEPT_ENCODING, "gzip")
                .body(Body::empty())
                .expect("the request builds"),
        )
        .await
        .expect("the request is served");
    assert_eq!(
        Some("gzip"),
        response
            .headers()
            .get(http::header::CONTENT_ENCODING)
            .and_then(|v| v.to_str().ok())
    );
    axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("the body")
        .to_vec()
}

#[tokio::test]
async fn the_default_level_is_3_and_the_section_sets_another() {
    let default = gzipped(None).await;
    assert_eq!(default, gzipped(Some(3)).await, "the default is level 3");
    assert_ne!(default, gzipped(Some(6)).await, "level 6 codes otherwise");
    // NOTE: RFC 1952 §2.3.1, XFL is 4 for the fastest level, 2 for the smallest, else 0.
    for (level, xfl) in [(1, 4), (3, 0), (9, 2)] {
        let body = gzipped(Some(level)).await;
        assert_eq!(Some(&xfl), body.get(8), "XFL of level {level}");
    }
    assert!(
        gzipped(Some(1)).await.len() > gzipped(Some(9)).await.len(),
        "level 1 sends more bytes than level 9"
    );
}
