// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The body watch of a request that arrives over a connection: the `408`,
//! `503` and `413` it answers over the wire.

use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::routing::post;

use crate::section::ServerSection;

use super::start_run;

/// A section whose requests time out after 300 ms and whose body limit is
/// sixteen bytes.
fn short() -> ServerSection {
    ServerSection {
        request_timeout: ferrohealth_config::units::Duration::from_millis(300),
        body_limit: ferrohealth_config::units::ByteSize::from_bytes(16),
        drain_delay: ferrohealth_config::units::Duration::ZERO,
        ..ServerSection::default()
    }
}

/// A product whose one write reads its body, then outlasts any timeout.
fn slow_writes() -> Router {
    Router::new().route(
        "/write",
        post(|body: Bytes| async move {
            tokio::time::sleep(Duration::from_secs(60)).await;
            body.len().to_string()
        }),
    )
}

/// Writes `head` and `body` on a fresh connection to `address`, keeps it
/// open, and returns the status line and the `detail` of the answer.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
async fn answer(address: std::net::SocketAddr, head: &str, body: &[u8]) -> (String, String) {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let mut stream = tokio::net::TcpStream::connect(address)
        .await
        .expect("a connection");
    stream
        .write_all(head.as_bytes())
        .await
        .expect("the head is written");
    stream.write_all(body).await.expect("the body is written");
    let mut read = vec![0_u8; 8192];
    let mut answer = Vec::new();
    while !String::from_utf8_lossy(&answer).contains("\"detail\"") {
        let count = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut read))
            .await
            .expect("the server answers")
            .expect("the read");
        if count == 0 {
            break;
        }
        answer.extend_from_slice(read.get(..count).unwrap_or_default());
    }
    let answer = String::from_utf8_lossy(&answer).into_owned();
    let status = answer.lines().next().unwrap_or_default().to_owned();
    let body = answer.split("\r\n\r\n").nth(1).unwrap_or_default();
    let detail = serde_json::from_str::<serde_json::Value>(body.trim())
        .ok()
        .and_then(|problem| problem["detail"].as_str().map(str::to_owned))
        .unwrap_or_else(|| answer.clone());
    (status, detail)
}

#[tokio::test]
async fn a_body_still_arriving_over_the_wire_at_the_timeout_is_answered_408() {
    let (address, stop, served) = start_run(slow_writes(), short()).await;
    let (status, detail) = answer(
        address,
        "POST /write HTTP/1.1\r\nhost: localhost\r\ncontent-length: 7\r\n\r\n",
        b"a w",
    )
    .await;
    assert!(status.starts_with("HTTP/1.1 408"), "{status}: {detail}");
    assert_eq!(crate::refusal::BODY_TIMEOUT, detail);
    stop.send(()).expect("the server listens for the signal");
    let _drained = served.await.expect("the task ends");
}

#[tokio::test]
async fn a_handler_past_the_timeout_after_reading_its_body_over_the_wire_is_answered_503() {
    let (address, stop, served) = start_run(slow_writes(), short()).await;
    let (status, detail) = answer(
        address,
        "POST /write HTTP/1.1\r\nhost: localhost\r\ncontent-length: 7\r\n\r\n",
        b"a write",
    )
    .await;
    assert!(status.starts_with("HTTP/1.1 503"), "{status}: {detail}");
    assert_eq!(crate::refusal::TIMEOUT, detail);
    stop.send(()).expect("the server listens for the signal");
    let _drained = served.await.expect("the task ends");
}

#[tokio::test]
async fn a_chunked_body_past_the_limit_over_the_wire_is_the_stack_s_413() {
    let product = Router::new().route(
        "/echo",
        post(|body: Bytes| async move { body.len().to_string() }),
    );
    let (address, stop, served) = start_run(product, short()).await;
    let (status, detail) = answer(
        address,
        "POST /echo HTTP/1.1\r\nhost: localhost\r\ntransfer-encoding: chunked\r\n\r\n",
        b"21\r\na body of more than sixteen bytes\r\n0\r\n\r\n",
    )
    .await;
    assert!(status.starts_with("HTTP/1.1 413"), "{status}: {detail}");
    assert_eq!(crate::refusal::TOO_LARGE, detail);
    stop.send(()).expect("the server listens for the signal");
    let _drained = served.await.expect("the task ends");
}
