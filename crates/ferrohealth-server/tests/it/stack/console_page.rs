// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The page a refused console form goes back to, with several tabs open in
//! one session, and what the request leaves in the log.

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::response::Redirect;
use axum::routing::get;
use http::{HeaderMap, StatusCode};

use ferrohealth_server::console_page;
use ferrohealth_server::same_origin::{self, SameOrigin};
use ferrohealth_server::section::ServerSection;
use ferrohealth_server::stack::{StackPolicy, app};

use super::lines::capturing;
use super::{send, serving};

/// A console whose form is always refused. Like the consoles' framework, it
/// goes back to the `Referer`, or without one to the last page any tab of
/// the session loaded.
fn console() -> Router {
    let last = Arc::new(Mutex::new(String::from("/")));
    let seen = Arc::clone(&last);
    let page = move |uri: http::Uri| async move {
        *seen.lock().expect("the session") = uri.to_string();
    };
    let refuse = move |headers: HeaderMap| async move {
        assert!(!headers.contains_key(console_page::CONSOLE_PAGE));
        tracing::info!(?headers, "a form was refused");
        let referer = headers.get("referer").and_then(|page| page.to_str().ok());
        Redirect::to(referer.unwrap_or(&last.lock().expect("the session")))
    };
    let check = SameOrigin::default();
    let routes = Router::new()
        .route("/records/{id}", get(page).post(refuse))
        .layer(axum::middleware::from_fn(console_page::referer))
        .layer(axum::middleware::from_fn(move |request, next| {
            same_origin::only(check.clone(), request, next)
        }));
    app(
        routes,
        serving(),
        &ServerSection::default(),
        StackPolicy::default(),
    )
}

/// Posts the form of `/records/{record}`, naming the page `named`, and
/// returns where the refusal goes back to.
async fn refused(console: &Router, record: &str, named: Option<&str>) -> String {
    let mut form = http::Request::builder()
        .method("POST")
        .uri(format!("/records/{record}"))
        .header("sec-fetch-site", "same-origin");
    if let Some(page) = named {
        form = form.header(console_page::CONSOLE_PAGE, page);
    }
    let form = form.body(Body::empty()).expect("the request builds");
    let (status, headers, _) = send(console.clone(), form).await;
    assert_eq!(StatusCode::SEE_OTHER, status);
    let back = headers.get("location").expect("a location");
    back.to_str().expect("ASCII").to_owned()
}

async fn load(console: &Router, page: &str) {
    let request = http::Request::builder()
        .uri(page)
        .body(Body::empty())
        .expect("the request builds");
    assert_eq!(StatusCode::OK, send(console.clone(), request).await.0);
}

#[tokio::test]
async fn a_refused_form_goes_back_to_the_page_of_its_own_tab() {
    let console = console();
    load(&console, "/records/first?tab=edit").await;
    load(&console, "/records/second").await;
    assert_eq!(
        "/records/second",
        refused(&console, "first", None).await,
        "without the header the other tab's page comes back"
    );
    assert_eq!(
        "/records/first?tab=edit",
        refused(&console, "first", Some("/records/first?tab=edit")).await
    );
    assert_eq!(
        "/records/second",
        refused(&console, "second", Some("/records/second")).await
    );
}

#[tokio::test]
async fn a_refused_form_never_goes_to_another_origin() {
    let console = console();
    load(&console, "/records/first").await;
    for named in ["https://evil.example.org/", "//evil.example.org/", "first"] {
        let back = refused(&console, "first", Some(named)).await;
        assert_eq!("/records/first", back, "{named}");
    }
}

#[tokio::test]
async fn the_page_reaches_no_log_line() {
    let (capture, _default) = capturing();
    let back = refused(&console(), "first", Some("/records/invented-7?q=8")).await;
    assert_eq!("/records/invented-7?q=8", back);
    let log = String::from_utf8(capture.0.lock().expect("the buffer").clone()).expect("UTF-8");
    assert!(log.contains("a form was refused"), "{log}");
    assert!(!log.contains("invented-7"), "{log}");
}
