// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A product's own problem details take the server's request id as their
//! `instance` inside the stack (RFC 9457 §3.1.5).

use axum::Router;
use axum::response::IntoResponse as _;
use axum::routing::get;
use http::StatusCode;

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
}

#[tokio::test]
async fn a_product_problem_carries_the_request_id_the_response_echoes() {
    let app = stack::app(product(), serving(), &section(), StackPolicy::default());
    let (status, headers, body) = get_status(app.clone(), "/ferrosys/conflict").await;
    assert_eq!(StatusCode::CONFLICT, status);
    assert_eq!(
        "application/problem+json",
        headers[http::header::CONTENT_TYPE]
    );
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
