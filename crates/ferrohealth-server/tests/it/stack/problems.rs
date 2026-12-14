// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A product's own problem details take the server's request id as their
//! `instance` inside the stack (RFC 9457 §3.1.5).

use axum::Router;
use axum::body::Body;
use axum::response::{IntoResponse as _, Response};
use axum::routing::get;
use http::{HeaderValue, StatusCode, header};

use ferrohealth_server::problem::Problem;
use ferrohealth_server::stack::{self, StackPolicy};

use super::{get_status, section, serving};

fn product() -> Router {
    Router::new()
        .route(
            "/conflict",
            get(|| async {
                Problem::new(StatusCode::CONFLICT)
                    .with_detail("the state refuses the move")
                    .into_response()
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
            "/members",
            get(|| async {
                rewritten(
                    "application/problem+json",
                    r#"{"type":"about:blank","status":409,"errors":[{"path":"/a"}]}"#,
                )
            }),
        )
        .route(
            "/identified",
            get(|| async {
                rewritten(
                    "application/problem+json",
                    r#"{"status":409,"instance":"urn:example:other"}"#,
                )
            }),
        )
        .route(
            "/outcome",
            get(|| async {
                rewritten(
                    "application/fhir+json",
                    r#"{"resourceType":"OperationOutcome"}"#,
                )
            }),
        )
        .route(
            "/text",
            get(|| async { rewritten("application/problem+json", "no JSON here") }),
        )
}

/// A product's answer that wrote `body` of `content_type` over the problem
/// it answered first, keeping that answer's parts.
fn rewritten(content_type: &'static str, body: &'static str) -> Response {
    let (mut parts, _) = Problem::new(StatusCode::CONFLICT)
        .into_response()
        .into_parts();
    parts
        .headers
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(parts, Body::from(body))
}

#[tokio::test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
async fn the_instance_joins_the_members_the_product_wrote() {
    let app = stack::app(product(), serving(), &section(), StackPolicy::default());
    let (status, headers, body) = get_status(app, "/ferrosys/members").await;
    assert_eq!(StatusCode::CONFLICT, status);
    let id = headers["x-request-id"].to_str().expect("ASCII");
    let json: serde_json::Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(
        serde_json::json!({
            "type": "about:blank",
            "status": 409,
            "errors": [{"path": "/a"}],
            "instance": format!("urn:uuid:{id}"),
        }),
        json
    );
}

#[tokio::test]
async fn an_identified_another_or_a_non_json_body_passes_untouched() {
    let app = stack::app(product(), serving(), &section(), StackPolicy::default());
    for (path, content_type, expected) in [
        (
            "/ferrosys/identified",
            "application/problem+json",
            r#"{"status":409,"instance":"urn:example:other"}"#,
        ),
        (
            "/ferrosys/outcome",
            "application/fhir+json",
            r#"{"resourceType":"OperationOutcome"}"#,
        ),
        ("/ferrosys/text", "application/problem+json", "no JSON here"),
    ] {
        let (status, headers, body) = get_status(app.clone(), path).await;
        assert_eq!(StatusCode::CONFLICT, status, "{path}");
        assert_eq!(content_type, headers[header::CONTENT_TYPE], "{path}");
        assert_eq!(expected, body, "{path}");
    }
}

#[tokio::test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
async fn a_product_problem_carries_the_request_id_the_response_echoes() {
    let app = stack::app(product(), serving(), &section(), StackPolicy::default());
    let (status, headers, body) = get_status(app.clone(), "/ferrosys/conflict").await;
    assert_eq!(StatusCode::CONFLICT, status);
    assert_eq!("application/problem+json", headers[header::CONTENT_TYPE]);
    let id = headers["x-request-id"].to_str().expect("ASCII");
    let json: serde_json::Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(
        serde_json::json!(format!("urn:uuid:{id}")),
        json["instance"]
    );
    assert_eq!(
        serde_json::json!("the state refuses the move"),
        json["detail"]
    );
    let (_, _, body) = get_status(app, "/ferrosys/own").await;
    let json: serde_json::Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(serde_json::json!("urn:example:own"), json["instance"]);
}
