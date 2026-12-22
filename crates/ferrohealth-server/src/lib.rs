// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The HTTP server plumbing of the FerroHEALTH products.
//!
//! [`stack::app`] wraps a product's router in the one stack every server
//! runs, under its base path, and [`stack::Stack`] also mounts routes
//! beside the base path and the product's fallback inside it:
//!
//! - [`request_id`]: the server mints its own id for every request and logs
//!   it; a client's `X-Request-Id` is echoed and never logged.
//! - [`mod@panic`]: a handler panic becomes a `500` with a body the product
//!   supplies, and the panic message reaches neither the body nor the log.
//! - the request timeout (`503` for a handler that ran out of time, `408`
//!   for a request body still arriving) and the body limit (`413`);
//! - [`overload`]: past `max_concurrent_requests` (256 by default, always
//!   on) a request waits up to `admission_wait` (100 ms) in a queue of
//!   `max_waiting_requests` (256), then is answered `503` with
//!   `Retry-After`; the health routes are never refused or queued;
//! - [`client_address`]: the address a request came from, read behind the
//!   trusted proxies;
//! - gzip and Brotli response compression, on by default at level 3
//!   (`compression_level`), and the decoding of a gzip or Brotli request
//!   body under the same body limit, off by default
//!   (`request_decompression`);
//! - [`api_headers`]: the security headers of an API response, outermost,
//!   so the stack's own refusals carry them too;
//! - the request log of `ferrohealth-telemetry`;
//! - [`health`]: `/health`, `/health/liveness`, `/health/readiness` and,
//!   when the product supplies it, `/health/info`.
//!
//! [`problem`] writes RFC 9457 problem details, for a product's own error
//! bodies outside FHIR and, when the product opts in, for the stack's
//! refusals and panics.
//!
//! [`caller_rate`] is the per-caller rate limit a product mounts inside its
//! authentication, and [`caller_concurrency`] the per-caller bound on the
//! requests in flight beside it.
//!
//! [`serve::serve`] runs the app until `SIGTERM` or `SIGINT`, then withdraws
//! readiness, waits the drain delay and finishes the requests in flight
//! within a bound, over TLS when `[server.tls]` is set ([`tls`]);
//! [`serve::run_all`] serves several listeners under one signal.
//! [`tls_client`] reads the TLS material of a product's outbound calls,
//! `telemetry` (feature `otlp`) builds a product's telemetry with its OTLP
//! collector dialed over that TLS,
//! and `revocation` (feature `revocation`) checks every certificate an
//! outbound peer presents by CRL, then OCSP, before any data is sent.
//! [`healthcheck`] is the container probe, [`cli::Common`] and
//! [`cli::ConfigArgs`] the subcommands and arguments every binary shares,
//! [`run::Run`] the run path around them (the parse, the runtime and the
//! error chain),
//! [`build_info`] the build facts and the boot banner,
//! and `console` (feature `console`) the browser security headers of an
//! operator console, with `same_origin` the check of its state-changing
//! requests and `console_page` the page a refused form goes back to.
//! `test_peer` (feature `test-peer`, for a product's `[dev-dependencies]`) is
//! the TLS 1.3 key exchange test peer and probe.
//!
//! The stack answers with the status codes and `Retry-After` of RFC 9110
//! and writes the problem details of RFC 9457; no specification governs
//! the order of its layers: our own design.

pub mod api_headers;
pub mod build_info;
pub mod caller_concurrency;
pub mod caller_rate;
pub mod cli;
pub mod client_address;
#[cfg(feature = "console")]
pub mod console;
#[cfg(feature = "console")]
pub mod console_page;
mod decoding;
mod edge;
pub mod health;
pub mod healthcheck;
pub mod overload;
pub mod panic;
pub mod problem;
pub mod refusal;
pub mod request_id;
#[cfg(feature = "revocation")]
pub mod revocation;
pub mod run;
#[cfg(feature = "console")]
pub mod same_origin;
pub mod section;
pub mod serve;
pub mod stack;
#[cfg(feature = "otlp")]
pub mod telemetry;
#[cfg(feature = "test-peer")]
pub mod test_peer;
pub mod tls;
pub mod tls_client;
