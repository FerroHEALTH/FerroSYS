<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# ferrohealth-server

The HTTP server plumbing of the FerroHEALTH products, part of
[FerroSYS](https://github.com/FerroHEALTH/FerroSYS). Every server and console
runs the same stack, the same health routes and the same shutdown.

## What it does

- `stack::app` wraps a product's router, under its base path, in:
  - the request id: the server mints its own and logs it; a client's
    `X-Request-Id` is echoed and never logged;
  - the panic catch: a `500` with the body the product supplies, RFC 9457
    problem details when it supplies none, and no panic message in the body
    or the log;
  - the request timeout and the body limit (`413`): a handler that runs
    past the timeout is answered `503` (RFC 9110 §15.6.4), and `408` only
    while it still waits for the request body (RFC 9110 §15.5.9), since a
    `408` lets the client repeat a request the handler may have acted on;
    the listener watches a body it carries at the cost of one allocation,
    and a body handed to the router already in memory (a known exact
    length, not from a connection) is not watched and never answered `408`;
  - with `request_decompression` on (off by default), a request body in
    `Content-Encoding: gzip` or `br` decoded before the handler reads it,
    any other coding refused `415` with `Accept-Encoding`, and the body
    limit held on the decoded bytes, so a body that decodes past it is
    refused `413` without decoding the rest;
  - the refusals the stack writes itself (`408`, `413`, `415`, `429`, `503`) in
    the body the product supplies, such as a FHIR `OperationOutcome`, which
    may answer a status of its own with `refusal::keep_status`, or as RFC
    9457 problem details when it supplies none;
  - the overload bound, always on: past `max_concurrent_requests` (256 by
    default) a request waits for a slot up to `admission_wait` (100 ms) in
    a first-come queue of `max_waiting_requests` (256), and is answered
    `503` with `Retry-After` when the queue is full or the wait expires;
    the health routes are never refused or queued. The slot is tried
    before the request id, the request log and the body limit, so a
    refusal reads no body and leaves no request line: each is counted in
    `ferrohealth.server.admission.refusals` by reason, and the console has
    at most one line a second with the count since the line before;
  - the request log of `ferrohealth-telemetry`, one line for every request
    the bound admits, a refusal and a panic included.
  - the security headers of an API response, outermost, so the stack's
    own refusals carry them too: `no-store`, `nosniff`, a referrer policy,
    `Cross-Origin-Resource-Policy`, `DENY` framing and a CSP that admits
    nothing, each set only when the response lacks it, and
    `Strict-Transport-Security` when the listener serves TLS itself. A
    route tree that answers with headers of its own opts out with
    `api_headers::exempt`.
- `stack::Stack` builds the same stack and also mounts routes beside the
  base path (`beside`) and the product's own answer to a request no route
  matched (`fallback`), each inside every layer above.
- `health::routes` serves `/health`, `/health/liveness` and
  `/health/readiness` over `ferrohealth-health`. Readiness names each
  indicator and its state and never its detail, since anyone who reaches
  the port reads it.
- `serve::serve` runs until `SIGTERM` or `SIGINT`. It then withdraws
  readiness, waits the drain delay, and gives the requests in flight a
  bounded time to finish. A client gets `header_read_timeout` to send a
  request head, counted from the head's first byte, so a connection that
  never finishes one is closed, and a kept-alive connection is closed
  after `idle_timeout` without a request.
- `healthcheck::check` is the container probe: readiness over loopback,
  exit `0` only on `200`. `healthcheck::Get` makes the same exchange for a
  product that reads more from its own listener, over plain HTTP or the
  pinned TLS, and answers the status and the body, read up to a bound and
  within a timeout.
- `cli::Common` holds the `serve`, `config check` and `healthcheck`
  subcommands every binary flattens into its own, and `cli::ConfigArgs`
  the `--config` and `--set` arguments.
- `run::Run` is the run path around them: the command line parsed with
  clap's exit codes, the multi-threaded runtime started, the product's job
  run on it, and a `run::Failure` written with its whole cause chain and
  its exit code, 1 or `run::EXIT_CONFIG`. `run::Failure::refused_configuration`
  and `run::Failure::not_up` are the two failures of a configuration that
  does not load, which `cli::Common::refused` picks for its job, and
  `run::config_check` is the `config check` job over the loaded tree.
- `section::ServerSection` is the `[server]` section, with the listener's
  TLS (mutual TLS, reload on `SIGHUP`, TLS 1.3 unless `min_version`
  lowers it to 1.2), the trusted proxies, the caller
  rate, the response compression with its level (`compression_level`, 1
  to 9, 3 by default) and the request decoding.
- `serve::run_with_tls` and `serve::Listener::with_reloadable_tls` serve
  a `tls::ReloadableTls` the product keeps and reloads from its own reload
  path; `tls::TlsKeys` (`tls_keys!("metrics.tls")`) names the table a
  listener's TLS faults come from.
- `serve::run_all` serves several listeners under one signal,
  `client_address` names a request's client, `caller_rate` limits one
  caller, `health::Health::with_info` serves `/health/info`, and
  `tls_client` reads the TLS material of outbound calls. Feature
  `platform-verifier` gives `platform_config`, the configuration every
  outbound client takes: a chain to a root the table names is verified by
  webpki over the provider's algorithms, ML-DSA among them, and a chain to
  any other root by the platform's verifier under the operating system's
  policy. A chain to a root of `trust_roots_file` opens a connection only
  once a revocation check cleared it, so a product keeps its private
  endpoints cleared with `revocation::Clearing`; a chain to a root of
  `trust_roots_without_revocation_file` is trusted with no check and logged
  at each connection, and `PlatformTls::unchecked_roots` is the line the
  startup banner names those roots by.
- `revocation` (feature `revocation`) checks every certificate an outbound
  peer presents by its CRL, then its OCSP responder, before any data is
  sent, and hands out a reqwest client that connects only over a chain a
  check cleared; a certificate no source gives a status for fails closed.
- `problem` writes RFC 9457 problem details (`application/problem+json`)
  for a product's error bodies outside FHIR: a `Problem` with the RFC's
  members and extension members, the product's types defined once in a
  `ProblemTypes` registry under a URI it documents, and
  `problem::refusal_body` and `problem::panic_body`, the refusal and panic
  bodies `StackPolicy::default` sets, so the stack's refusals and panics are
  problems unless a product names bodies of its own. The body is `application/problem+json` whatever the client
  asked for; it is JSON, so a client that accepts `application/json`
  reads it.
- `console` (feature `console`) adds an operator console's
  Content-Security-Policy and the security headers beside it: a nonce
  policy for a hydrated console (`ConsoleHeaders::new`), or
  `script-src 'self'; style-src 'self'` with no nonce for a server-rendered
  one (`ConsoleHeaders::server_rendered`); `same_origin`, which refuses
  a state-changing request another site sent; and `console_page`, which
  sends a refused form back to its own page: the console's script names that
  page in the `Console-Page` header, and `console_page::referer` makes it the
  request's `Referer`.
- `test_peer` (feature `test-peer`, enabled in a product's
  `[dev-dependencies]` only) is the TLS 1.3 key exchange test peer and
  probe. `KxPeer` listens on a loopback port, offers only the groups a test
  names, answers one request with `204` and records the group each
  connection agreed on, even when the client then refuses its certificate;
  `KxPeer::start_trusted` presents a certificate under an authority the
  test can trust, and `KxPeer::serving` runs the same peer over a
  configuration of the test's own. `kx_probe` is the client a listener is
  tested with: it offers only the test's groups and returns the one agreed
  on, X25519MLKEM768 (RFC 10024) for a hybrid side and X25519 for a
  classical-only one.

## Use

```toml
[dependencies]
ferrohealth-server = "=0.17.1"
```

Start the telemetry with `telemetry::install` (feature `otlp`), which also
installs `ferrohealth_telemetry::panic::install_hook`, so Rust's own hook
prints no panic message. Pin the version exactly, as every FerroHEALTH
product does.

## Licence

Business Source License 1.1, with Apache License 2.0 as the Change License
four years after each version; see the repository's `LICENSE`.
