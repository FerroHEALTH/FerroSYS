<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Changelog of ferrohealth-telemetry

Every change a product sees is recorded here, following
[Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/). The crate
follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html) and is
released by the tag `ferrohealth-telemetry-vX.Y.Z`.

## [Unreleased]

## [0.6.6] - 2026-12-23

### Added

- `telemetry::Console::silence`: a target the console never writes, neither
  its events nor its spans, whatever `telemetry.filter` and the forced
  directives say (#702). A product whose framework logs the raw path of a
  request keeps that line out of its log with it.

### Changed

- The crate builds with Rust 1.100.1 and declares Rust 1.99 as its minimum
  supported version (`rust-version`), the toolchain minus one minor release
  as every FerroHEALTH crate does; it was 1.98. The manifest no longer sets
  `homepage`, which repeated the `repository` URL and which Cargo 1.100
  reports as redundant.

## [0.6.5] - 2026-12-12

### Changed

- Under the `json` console with no span export, no span is opened: the
  console's filter lets events through and no span, since that rendering
  writes neither the current span nor the span list. The request span, and
  any span no other layer reads, is then `Span::none()`, so a request and every
  future polled under it, a sqlx row stream under `in_current_span`
  included, enter and exit no span. The request line keeps its fields, the
  matched route and the request id among them, and with `[telemetry.otlp]`
  set the request span and its attributes are unchanged. The `pretty`
  console, which renders the span list, keeps its spans. A span directive in
  `filter` (`[name{field=value}]`) no longer matches under the `json`
  console with no export, since the span it names is not opened. The
  `request_span` bench measures a request whose handler polls an
  instrumented future 64 times at 8.5 µs, from 19.8 µs (#645).

## [0.6.4] - 2026-12-10

### Changed

- rustls is required at 0.23.48 or newer, without the `prefer-post-quantum`
  feature, which has no effect from that release on (#635).

## [0.6.3] - 2026-12-07

### Changed

- The console's writer thread joins every line queued when it wakes into one
  write of at most 64 KiB, flushed when the channel runs empty, where it
  wrote each line on its own. On a line-buffered stdout that is one system
  call for many lines where it was one a line: a server writing a request
  line and an audit line per request no longer makes two `write` calls per
  request. Line order, the lossless bounded channel and the drain at
  `Telemetry::shutdown` and drop are unchanged (#587).

## [0.6.2] - 2026-12-05

### Fixed

- Dropping `Telemetry` writes every console line queued before the drop,
  with the same wait `Telemetry::shutdown` makes, so a `main` that returns on
  an early error without calling `shutdown()` no longer loses its last
  lines, often the one saying why it refused to start. A shutdown followed
  by the drop writes each line once. Shared through an `Arc`, the telemetry
  drains when its last owner lets go (#551).

## [0.6.1] - 2026-11-30

### Fixed

- `Telemetry::install` hands each console line to one writer thread over a
  bounded channel, so the thread that emits an event never waits on the
  stdout lock or its write. A full channel holds the emitter back until
  there is room, so no line is dropped, audit lines included.
  `Telemetry::shutdown` writes every line queued before it, and a later line
  is written by the thread that emits it. A server that writes a request
  line and an audit line per request no longer serializes its workers on
  stdout at high rates. `InitError::Console` reports a writer thread the
  system cannot start (#503).

## [0.6.0] - 2026-11-28

### Changed

- Breaking: the TLS table of `[telemetry.otlp]`,
  `ferrohealth_config::tls::TlsClientSection`, comes from
  `ferrohealth-config` 0.5, which adds `trust_roots_without_revocation_file`
  for the roots of a PKI that publishes no revocation service.
  `ferrohealth-server` 0.14 keeps an `https` collector under
  `trust_roots_file` cleared for revocation (FerroHEALTH/FerroSYS#470).

## [0.5.1] - 2026-11-22

### Changed

- The `json` console no longer renders a span's fields, which no `json`
  line writes: the `fmt` layer formatted them when a span opened and again
  on every `record`. A request through the request log costs 1.3 µs and 23
  allocations less (#416).

## [0.5.0] - 2026-11-15

### Added

- `log_bridge::install` installs the process subscriber with the crate's own
  bridge from the `log` crate, for a product that builds its subscriber from
  `Telemetry::layers` and layers of its own. `InitError::Subscriber` and
  `InitError::Logger` report a subscriber or a `log` logger the process
  already has (#389).

### Changed

- `Telemetry::install` installs the `log` bridge beside the subscriber in
  place of `tracing-subscriber`'s `try_init`, which installed `tracing-log`'s
  `LogTracer` whenever a crate in the build enabled that feature (#389).

### Removed

- Breaking: `InitError::AlreadyInstalled`. `Telemetry::install` reports
  `InitError::Subscriber` or `InitError::Logger` in its place (#389, #391).

### Fixed

- A `log` check no longer drops the next event on its thread. Under a
  console filter that lets a target through above its default level, such
  as `info,ferrohealth_smart=debug`, a dependency's `log::log_enabled!` at
  `debug` (sqlx asks it for every query) reached the per-layer console
  filter through `LogTracer`, which answered false and left that decision on
  the thread, so `tracing-subscriber` 0.3.23 dropped the next event of a
  callsite whose interest it had cached (#388): in a running product, the
  request line of every request that ran a query. The bridge answers
  `log::Log::enabled` from the global maximum level and dispatches each
  record as the event of a callsite registered for its target and level, so
  every layer decides on it through callsite interest (#389).

## [0.4.2] - 2026-11-15

### Fixed

- The span export no longer loses request spans after a `tracing` or `log`
  check that no event follows, such as a dependency's `log::log_enabled!`
  through `LogTracer`. The export filter of `Telemetry::layers` cached its
  answer per callsite, so the registry stopped asking it about the request
  span and read a stale per-thread decision left by that check; in a
  running product most request spans never reached the collector. The
  filter now answers every span of an exported crate per call (#386).

## [0.4.1] - 2026-11-10

### Changed

- With the `schema` feature, `OtlpSection::endpoint` takes the `SecretUrl`
  schema of ferrohealth-secret 0.2.1, a string that names its `<key>_file`
  form and its masked userinfo and query, in place of a plain string, and
  the `TlsClientSection` it reaches takes the `writeOnly` `Secret` schema on
  `client_identity`. The `schema` feature now enables
  `ferrohealth-secret/schema`, and the crate requires ferrohealth-secret
  0.2.1 and ferrohealth-config 0.4.4 (#369).

## [0.4.0] - 2026-11-09

### Changed

- Breaking: the crate builds on `ferrohealth-config` 0.4, so
  `OtlpSection.tls` is that release's `TlsClientSection`. A product moves
  to `ferrohealth-config` 0.4 in the same change (#329).

### Removed

- The named refusal of `telemetry.otlp.trust_roots_file` and
  `client_identity_file`, retired in 0.3.0, is deleted under the owner's
  rule that a removal aid lives for the one release that retires it; both
  are refused as unknown keys when the table loads (#328).

## [0.3.0] - 2026-11-09

### Changed

- Breaking: `[telemetry.otlp]` takes the shared outbound TLS table,
  `tls` (`ferrohealth_config::tls::TlsClientSection`: `trust_roots_file`,
  `client_identity` or `client_identity_file`, `min_version`), in place of
  its own `trust_roots_file` and `client_identity_file`, which are refused
  at load naming `telemetry.otlp.tls.trust_roots_file` and
  `telemetry.otlp.tls.client_identity_file` (#312).
- Breaking: the crate reads no TLS file. A product reads
  `telemetry.otlp.tls` with `ferrohealth-server`'s `tls_client::TlsClient`
  and hands the rustls configuration to the new `Telemetry::with_tls`; the
  export dials the collector through it with the ALPN protocol `h2`, so
  the minimum version and the client identity hold, which tonic's own TLS
  could not hold for `min_version`. `Telemetry::new` refuses an
  `https://` collector (`InitError::TlsNotHanded`). `InitError::TlsFile`,
  `InitError::TlsPem` and `InitError::Identity` are gone,
  `InitError::TlsWithoutHttps` names the table and carries no key, and
  `InitError::Endpoint` and `InitError::ServerName` refuse an endpoint the
  export cannot dial (#312).
- The `otlp` feature links tonic without its TLS features, so tonic passes
  the dialed stream through as it is (#312).

### Added

- Feature `schema`: `schemars::JsonSchema` on `TelemetrySection` and every
  type it reaches, for a product that generates its configuration
  reference (#312).

## [0.2.5] - 2026-11-05

### Changed

- The request log and the telemetry split by concern into private
  modules, with the public API and the behaviour unchanged (#218).

## [0.2.4] - 2026-10-29

### Added

- The panic line of `panic::install_hook` carries `request_id`, the
  server's id of the request the panicking thread is serving, when the
  request log (feature `axum`, as `RequestLog` layer or `middleware`) wraps
  that request and the request carries a `request_log::RequestId`. A panic
  outside a request, or in a request with no id, leaves the field off. The
  id is the server's own, so nothing a client wrote reaches the line, and
  the panic message stays withheld. A product with a hook of its own for
  the request id can drop it for this one. A task the handler spawns runs
  outside the request and names none (#181).

## [0.2.3] - 2026-10-29

### Added

- `request_log::ValueShape` and `RequestLog::with_query_shape` and
  `RequestLog::with_default_query_shape`: a product can require a logged
  query value to be one to `max` ASCII digits, per parameter or for the
  whole allow-list, and a value of another shape is left out of the line
  with its key, so `offset=<an identifier>` never reaches it. With no shape
  set, `[telemetry] logged_query_parameters` logs any text cut to 64
  characters, as before (#167).
- `RequestLog::with_metrics` also records `http.server.active_requests`
  (`request_log::ACTIVE_REQUESTS`), the up-down counter of the requests in
  flight by `http.request.method` and `url.scheme` (OpenTelemetry semantic
  conventions v1.44.0, `docs/http/http-metrics.md`). A request is counted
  in when it begins and out when its future completes or is dropped, so a
  request whose client goes away is counted out too. A product that calls
  `with_metrics` gains the series `http_server_active_requests` (#169).

### Changed

- The request span is a server span named `{method} {route}` (`HTTP
  {route}` for a method outside the known set, the method alone when no
  route matched or was named), and its status is `Error` for a 5xx, under
  the OpenTelemetry semantic conventions v1.44.0 (`docs/http/http-spans.md`,
  Name and Status), read by `tracing-opentelemetry` from `otel.name`,
  `otel.kind` and `otel.status_code`. The `tracing` span keeps the name
  `request`; a product test that reads the exported span's name `request`
  reads the new name (#166).
- `Telemetry::new` refuses `telemetry.otlp.trust_roots_file` or
  `telemetry.otlp.client_identity_file` beside an endpoint that is not
  `https://` (`InitError::TlsWithoutHttps`, naming the key), where it read
  the table and exported in plain text with the files ignored. It also
  refuses a trust roots file that holds no PEM certificate and a client
  identity file that lacks a PEM certificate or a PEM private key
  (`InitError::TlsPem`, naming the key and the path and quoting no part of
  the file), where it handed the file to tonic and failed, or did not, at
  the first export. Migration: point the endpoint at `https://` when the
  collector speaks TLS, or drop the two keys when it does not; and fix a
  file the load now refuses (#168).

### Fixed

- A method outside the known set is `_OTHER` in the request line's
  `method` and the span's `http.request.method`, as it already was in the
  histogram; the client's token reaches neither (#166).

## [0.2.2] - 2026-10-27

### Added

- `request_log::RequestLog` is a `tower::Layer`, whose
  `RequestLogService` writes the line, the span and the sample
  `request_log::middleware` writes, with no boxed future (#129).

### Changed

- A clone of `RequestLog` or `RequestId` shares its contents in place of
  copying them, so a stack that clones its layers for every request pays no
  allocation for either, and the request log copies neither the route
  template nor the request id per request (#129).

## [0.2.1] - 2026-10-26

### Changed

- Requires `ferrohealth-secret` as `0.2.0`, caret requirements in place of exact pins, so a product takes a patch of those crates without waiting for a release of this one.

## [0.2.0] - 2026-10-26

### Added

- `telemetry::Console`, how the console is drawn: `NO_COLOR` set to any
  non-empty value turns colour off (<https://no-color.org/>), and
  `Console::force` names directives that write whatever the configured
  filter says, such as a security log at `info` (#53, #54).
- `telemetry::FilterHandle`, returned by `Telemetry::install` and in
  `telemetry::Layers`, replaces the configured console filter at run time,
  refuses a directive that does not parse, keeps the forced directives and
  reads the running filter back (#55).
- `[telemetry] environment` sets `deployment.environment.name` on the
  resource, and `Service::environment` sets it in code (#56).
- `RequestLog::with_metrics` records every request in the
  `http.server.request.duration` histogram (seconds, the advisory buckets)
  of the OpenTelemetry HTTP semantic conventions, with
  `http.request.method`, `url.scheme`, `http.response.status_code`,
  `http.route`, `network.protocol.version` and, on a server error,
  `error.type`; `RequestLog::serving_tls` sets `url.scheme` to `https`
  (#51).
- `request_log::fields::LineFields`, a response extension whose fields the request
  log writes as named fields of the line, each a lower-case name and a
  short visible-ASCII `Token` the product vouches for (#52).
- `request_log::RouteNamer`, set with `RequestLog::with_route_namer`,
  names the route of a request no route matched, for the line, the span,
  the histogram and the recorders (#52).
- `telemetry::prometheus_route` (features `axum` and `prometheus`) answers
  `GET` with the metrics in the Prometheus text format under
  `text/plain; version=0.0.4` (#57).

### Changed

- `Telemetry::layers` and `Telemetry::install` take a `Console` in place
  of the terminal flag; `layers` returns `Layers` and `install` returns the
  `FilterHandle` (#53, #54, #55).

## [0.1.0] - 2026-10-26

### Added

- `section::TelemetrySection`, the `[telemetry]` section: the console
  format, a `Filter` refused at load when it does not parse, the query
  parameters the request log may carry, and the OTLP collector with its
  sample ratio and TLS files (#15).
- `telemetry::Telemetry`, the one OpenTelemetry provider of a process: one
  meter provider read by Prometheus (feature `prometheus`) and pushed over
  OTLP (feature `otlp`), and one tracer provider that exports only the
  product's own spans; no propagator is installed, so a client's
  `traceparent` never parents a server span (#15).
- `console`, the `json` and `pretty` renderings, each record kept on one
  line (#15).
- `panic::install_hook`, one fixed line per panic that withholds the
  message (#15).
- `request_log` (feature `axum`): one line and one span per request with
  the route template and the server's request id, and never a body, the raw
  path, a header value, an unlisted query value or the client's request id;
  a `Recorder` sees every finished request (#15).

[Unreleased]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-telemetry-v0.6.6...HEAD
[0.6.6]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-telemetry-v0.6.5...ferrohealth-telemetry-v0.6.6
[0.6.5]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-telemetry-v0.6.4...ferrohealth-telemetry-v0.6.5
[0.6.4]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-telemetry-v0.6.3...ferrohealth-telemetry-v0.6.4
[0.6.3]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-telemetry-v0.6.2...ferrohealth-telemetry-v0.6.3
[0.6.2]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-telemetry-v0.6.1...ferrohealth-telemetry-v0.6.2
[0.6.1]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-telemetry-v0.6.0...ferrohealth-telemetry-v0.6.1
[0.6.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-telemetry-v0.5.1...ferrohealth-telemetry-v0.6.0
[0.5.1]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-telemetry-v0.5.0...ferrohealth-telemetry-v0.5.1
[0.5.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-telemetry-v0.4.2...ferrohealth-telemetry-v0.5.0
[0.4.2]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-telemetry-v0.4.1...ferrohealth-telemetry-v0.4.2
[0.4.1]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-telemetry-v0.4.0...ferrohealth-telemetry-v0.4.1
[0.4.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-telemetry-v0.3.0...ferrohealth-telemetry-v0.4.0
[0.3.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-telemetry-v0.2.5...ferrohealth-telemetry-v0.3.0
[0.2.5]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-telemetry-v0.2.4...ferrohealth-telemetry-v0.2.5
[0.2.4]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-telemetry-v0.2.3...ferrohealth-telemetry-v0.2.4
[0.2.3]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-telemetry-v0.2.2...ferrohealth-telemetry-v0.2.3
[0.2.2]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-telemetry-v0.2.1...ferrohealth-telemetry-v0.2.2
[0.2.1]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-telemetry-v0.2.0...ferrohealth-telemetry-v0.2.1
[0.2.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-telemetry-v0.1.0...ferrohealth-telemetry-v0.2.0
[0.1.0]: https://github.com/FerroHEALTH/FerroSYS/releases/tag/ferrohealth-telemetry-v0.1.0
