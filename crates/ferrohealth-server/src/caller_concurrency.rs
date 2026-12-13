// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The requests one caller may have in flight at once.
//!
//! [`caller_rate`](crate::caller_rate) bounds how often a caller sends;
//! this bounds how many of its requests run at the same time, keyed by the
//! same [`CallerKey`] the product's authentication inserts. The bound is
//! read from the product's [`Bound`] at each request, so a bound the
//! product lowers at run time applies to the next request, and a bound
//! that cannot be read admits nothing. A request over the bound is
//! answered `503 Service Unavailable` with `Retry-After` (RFC 9110
//! §15.6.4, §10.2.3), written as the stack writes its own refusals. A
//! request without a key is not limited. No specification governs the
//! rest: our own design.
//!
//! A product that decides outside the middleware, such as on a route that
//! answers in a body of its own shape, takes a [`Permit`] with
//! [`CallerConcurrency::take`] and holds it while the work runs; the
//! middleware does the same through the same call, so both share one count.
//!
//! ```
//! use std::sync::Arc;
//!
//! use ferrohealth_server::caller_concurrency::CallerConcurrency;
//! use ferrohealth_server::caller_rate::CallerKey;
//!
//! let limit = CallerConcurrency::new(|_caller: &CallerKey| Some(1));
//! let caller = CallerKey(Arc::from("partner-app"));
//! let permit = limit.take(&caller)?;
//! assert!(limit.take(&caller).is_err(), "one request is in flight");
//! drop(permit);
//! assert!(limit.take(&caller).is_ok(), "the place was given back");
//! # Ok::<(), ferrohealth_server::caller_concurrency::Busy>(())
//! ```

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::Response;
use http::{HeaderValue, StatusCode, header};

use crate::caller_rate::CallerKey;

/// Where the bound of each caller is read from, at each request.
pub trait Bound: Send + Sync + 'static {
    /// The most requests `caller` may have in flight, or `None` while the
    /// bound cannot be read, which admits nothing.
    fn bound(&self, caller: &CallerKey) -> Option<u32>;
}

impl<F> Bound for F
where
    F: Fn(&CallerKey) -> Option<u32> + Send + Sync + 'static,
{
    fn bound(&self, caller: &CallerKey) -> Option<u32> {
        self(caller)
    }
}

/// A request over its caller's bound, or one whose bound cannot be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the caller has as many requests in flight as it may")]
pub struct Busy;

/// The requests in flight of each caller.
type Counts = Mutex<BTreeMap<CallerKey, u32>>;

/// The bound shared by every request: each caller's requests in flight.
#[derive(Clone)]
pub struct CallerConcurrency {
    bound: Arc<dyn Bound>,
    counts: Arc<Counts>,
}

impl std::fmt::Debug for CallerConcurrency {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CallerConcurrency").finish_non_exhaustive()
    }
}

impl CallerConcurrency {
    /// The limit reading each caller's bound from `bound` at each request.
    #[must_use]
    pub fn new(bound: impl Bound) -> Self {
        Self {
            bound: Arc::new(bound),
            counts: Arc::default(),
        }
    }

    /// Admits one request of `caller`, held until the [`Permit`] drops.
    ///
    /// # Errors
    ///
    /// [`Busy`] when `caller` has as many requests in flight as its bound
    /// allows, or its bound cannot be read; the request is then not counted.
    pub fn take(&self, caller: &CallerKey) -> Result<Permit, Busy> {
        let bound = self.bound.bound(caller).ok_or(Busy)?;
        // NOTE: no specification governs this: our own design; a panic while
        // holding the map leaves counts only, which stay valid to read.
        let mut counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        let count = counts.entry(caller.clone()).or_default();
        if *count >= bound {
            if *count == 0 {
                counts.remove(caller);
            }
            return Err(Busy);
        }
        *count = count.saturating_add(1);
        Ok(Permit {
            counts: Arc::clone(&self.counts),
            caller: Some(caller.clone()),
        })
    }

    /// The requests `caller` has in flight.
    #[must_use]
    pub fn in_flight(&self, caller: &CallerKey) -> u32 {
        self.counts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(caller)
            .copied()
            .unwrap_or_default()
    }
}

/// One admitted request; dropping it gives its place back, also when the
/// request is cancelled or its handler panics.
#[derive(Debug)]
pub struct Permit {
    counts: Arc<Counts>,
    caller: Option<CallerKey>,
}

impl Drop for Permit {
    fn drop(&mut self) {
        let Some(caller) = self.caller.take() else {
            return;
        };
        let mut counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = counts.get_mut(&caller) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                counts.remove(&caller);
            }
        }
    }
}

/// The middleware: serves a request within its caller's bound for as long
/// as it runs, and answers `503` with `Retry-After` otherwise.
pub async fn limit(
    State(limit): State<CallerConcurrency>,
    request: Request,
    next: Next,
) -> Response {
    let Some(caller) = request.extensions().get::<CallerKey>() else {
        return next.run(request).await;
    };
    match limit.take(caller) {
        Ok(permit) => {
            let response = next.run(request).await;
            drop(permit);
            response
        }
        Err(Busy) => refusal(Duration::from_secs(1)),
    }
}

/// The answer to a request over its caller's bound, asking the caller to
/// wait `wait`.
///
/// It is `503 Service Unavailable` with `Retry-After` in whole seconds,
/// rounded up (RFC 9110 §15.6.4, §10.2.3), which the stack renders as it
/// renders its own refusals.
#[must_use]
pub fn refusal(wait: Duration) -> Response {
    tracing::warn!("a request was refused: its caller has as many in flight as it may");
    let mut response = crate::refusal::refused(
        StatusCode::SERVICE_UNAVAILABLE,
        "this caller has as many requests in flight as it may; retry later",
    );
    response.headers_mut().insert(
        header::RETRY_AFTER,
        HeaderValue::from(crate::overload::retry_seconds(wait)),
    );
    response
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    use axum::Router;
    use axum::body::Body;
    use axum::routing::get;
    use http::StatusCode;
    use tower::ServiceExt as _;

    use super::{Busy, CallerConcurrency, CallerKey, limit};

    fn key(name: &str) -> CallerKey {
        CallerKey(Arc::from(name))
    }

    #[test]
    fn each_caller_is_held_to_its_own_bound() {
        let limit = CallerConcurrency::new(|caller: &CallerKey| {
            Some(if &*caller.0 == "wide" { 2 } else { 1 })
        });
        let held = limit.take(&key("a")).expect("the first is admitted");
        assert_eq!(Err(Busy), limit.take(&key("a")).map(drop));
        assert!(limit.take(&key("b")).is_ok(), "another caller has its own");
        let first = limit.take(&key("wide")).expect("admitted");
        let second = limit.take(&key("wide")).expect("admitted");
        assert_eq!(Err(Busy), limit.take(&key("wide")).map(drop));
        assert_eq!(2, limit.in_flight(&key("wide")));
        drop((first, second));
        assert_eq!(0, limit.in_flight(&key("wide")));
        drop(held);
        assert!(limit.take(&key("a")).is_ok(), "a place given back");
    }

    #[test]
    fn a_bound_lowered_at_run_time_applies_to_the_next_request() {
        let bound = Arc::new(AtomicU32::new(3));
        let read = Arc::clone(&bound);
        let limit =
            CallerConcurrency::new(move |_caller: &CallerKey| Some(read.load(Ordering::SeqCst)));
        let held = [
            limit.take(&key("a")).expect("admitted"),
            limit.take(&key("a")).expect("admitted"),
        ];
        bound.store(1, Ordering::SeqCst);
        assert_eq!(Err(Busy), limit.take(&key("a")).map(drop));
        drop(held);
        assert!(limit.take(&key("a")).is_ok());
    }

    #[test]
    fn a_bound_that_cannot_be_read_admits_nothing_and_counts_nothing() {
        let limit = CallerConcurrency::new(|_caller: &CallerKey| None);
        assert_eq!(Err(Busy), limit.take(&key("a")).map(drop));
        let zero = CallerConcurrency::new(|_caller: &CallerKey| Some(0));
        assert_eq!(Err(Busy), zero.take(&key("a")).map(drop));
        assert_eq!(0, zero.in_flight(&key("a")));
    }

    #[test]
    fn a_permit_is_given_back_when_its_holder_panics() {
        let limit = CallerConcurrency::new(|_caller: &CallerKey| Some(1));
        let taken = limit.clone();
        let panicked = std::thread::spawn(move || {
            let _held = taken.take(&key("a")).expect("admitted");
            panic!("the handler panics while it holds the permit");
        })
        .join();
        assert!(panicked.is_err());
        assert_eq!(0, limit.in_flight(&key("a")));
    }

    fn app(limit_of: CallerConcurrency, gate: Arc<tokio::sync::Semaphore>) -> Router {
        Router::new()
            .route(
                "/",
                get(move || {
                    let gate = Arc::clone(&gate);
                    async move {
                        gate.acquire().await.expect("the gate stays open").forget();
                        "ok"
                    }
                }),
            )
            .route_layer(axum::middleware::from_fn_with_state(limit_of, limit))
            .layer(axum::middleware::from_fn(
                |mut request: axum::extract::Request, next: axum::middleware::Next| async move {
                    let caller = request
                        .headers()
                        .get("caller")
                        .and_then(|v| v.to_str().ok())
                        .map(Arc::<str>::from);
                    if let Some(caller) = caller {
                        request.extensions_mut().insert(CallerKey(caller));
                    }
                    next.run(request).await
                },
            ))
    }

    fn get_as(caller: Option<&str>) -> http::Request<Body> {
        let mut request = http::Request::builder().uri("/");
        if let Some(caller) = caller {
            request = request.header("caller", caller);
        }
        request.body(Body::empty()).expect("the request builds")
    }

    #[tokio::test]
    async fn the_middleware_refuses_past_the_bound_and_a_cancelled_request_gives_back() {
        let limit_of = CallerConcurrency::new(|_caller: &CallerKey| Some(1));
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let app = app(limit_of.clone(), Arc::clone(&gate));
        let first = tokio::spawn(app.clone().oneshot(get_as(Some("a"))));
        let wait = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while limit_of.in_flight(&key("a")) == 0 {
                tokio::task::yield_now().await;
            }
        });
        wait.await.expect("the first request is admitted");
        let busy = app
            .clone()
            .oneshot(get_as(Some("a")))
            .await
            .expect("served");
        assert_eq!(StatusCode::SERVICE_UNAVAILABLE, busy.status());
        assert_eq!("1", busy.headers()[http::header::RETRY_AFTER]);
        let open = tokio::spawn(app.clone().oneshot(get_as(None)));
        gate.add_permits(2);
        assert_eq!(
            StatusCode::OK,
            open.await.expect("joined").expect("served").status(),
            "a request without a key is not limited"
        );
        assert_eq!(
            StatusCode::OK,
            first.await.expect("joined").expect("served").status()
        );
        assert_eq!(0, limit_of.in_flight(&key("a")));

        let cancelled = tokio::spawn(app.clone().oneshot(get_as(Some("a"))));
        let wait = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while limit_of.in_flight(&key("a")) == 0 {
                tokio::task::yield_now().await;
            }
        });
        wait.await.expect("admitted");
        cancelled.abort();
        let _aborted = cancelled.await;
        assert_eq!(
            0,
            limit_of.in_flight(&key("a")),
            "a cancelled request gave back"
        );
    }
}
