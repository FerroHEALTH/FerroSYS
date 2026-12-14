<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Changelog of ferrohealth-usage-report

Every change a product sees is recorded here, following
[Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/). The crate
follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html) and is
released by the tag `ferrohealth-usage-report-vX.Y.Z`.

## [Unreleased]

### Changed

- The crate builds with Rust 1.100.1 and declares Rust 1.99 as its minimum
  supported version (`rust-version`), the toolchain minus one minor release
  as every FerroHEALTH crate does; it was 1.98. The manifest no longer sets
  `homepage`, which repeated the `repository` URL and which Cargo 1.100
  reports as redundant.

## [0.10.0] - 2026-12-14

### Changed

- Breaking: `ferrohealth-server` is required at 0.17 (#655), another
  compatibility line than 0.16, so a product that names its types beside
  this crate moves to `ferrohealth-server` 0.17 with it.

## [0.9.1] - 2026-12-10

### Changed

- rustls is required at 0.23.48 or newer, without the `prefer-post-quantum`
  feature, which has no effect from that release on (#635).

## [0.9.0] - 2026-12-09

### Added

- Breaking: `envelope::Product::Task`, FerroTASK, serialised as
  `ferrotask` and named `ferrotask` in the report's user agent, so
  FerroTASK implements `reporter::ProductSection` (#624). The vendored
  FerroPULSE report envelope v2 admits the value. `Product` is matched
  exhaustively, so a product that matches on it adds the arm.

## [0.8.0] - 2026-12-06

### Fixed

- Breaking: the report speaks TLS 1.3 alone to the collector by default,
  with X25519MLKEM768 first (RFC 10024), where its client accepted TLS 1.2
  with the TLS library's default suites (#559). The client takes
  `ferrohealth-server`'s TLS client configuration and the platform's
  verifier. `[usage_report] min_version = "1.2"` lowers the minimum, and
  TLS 1.2 then offers only the four suites RFC 9325 §4.2 recommends.
  `UsageReportSection` gains the `min_version` field, so a product that
  writes the section as a struct literal adds it or takes
  `..UsageReportSection::default()`. A TLS configuration that cannot be
  built is `ReportError::Tls`.

## [0.7.0] - 2026-11-30

### Changed

- Breaking: the crate builds on jiff 1.0, so `START_INTERVAL` and the
  instant `State::claim_start` takes are jiff 1.0 types. A consumer moves
  to jiff 1.0 with it.

## [0.6.0] - 2026-11-28

### Changed

- Breaking: the `telemetry` feature builds on `ferrohealth-telemetry` 0.6,
  whose `[telemetry.otlp]` TLS table comes from `ferrohealth-config` 0.5
  (FerroHEALTH/FerroSYS#470).

## [0.5.0] - 2026-11-15

### Changed

- Breaking: the crate builds on ferrohealth-telemetry 0.5, whose `InitError`
  no longer has `AlreadyInstalled` and whose `Telemetry::install` installs
  its own `log` bridge beside the subscriber. A product moves to
  ferrohealth-telemetry 0.5 in the same change (#391).

## [0.4.1] - 2026-11-10

### Added

- Feature `schema`: `schemars::JsonSchema` on `section::UsageReportSection`
  and every type it holds, each key's doc comment its `description` and the
  section's defaults its `default`, for a product that generates its
  configuration reference from its types. `section::Endpoint` is a `uri`
  string whose description states the admission rule (#361).

## [0.4.0] - 2026-11-09

### Changed

- Breaking: the `telemetry` feature links `ferrohealth-telemetry` 0.4, so
  `window::Window` implements that release's `request_log::Recorder`. A
  product moves to `ferrohealth-telemetry` 0.4 in the same change (#329).

## [0.3.0] - 2026-11-09

### Added

- Feature `receive`: `received::read` reads a received report back into
  the closed `envelope::Report`, under every rule of the vendored envelope
  v2 schema. An unknown, repeated or missing member, a value outside its
  set, bound or pattern, and a `first_start` or `metrics` on the other
  event are refused as `received::Refusal`, which names the member as a
  JSON Pointer and the rule (`received::Rule`). The product's `status` is
  checked against the generic `status` rules and kept as raw JSON
  (`received::Status`). Every report the reporter writes reads back equal
  (#294).
- `envelope` holds every bound and pattern of the envelope for a reader:
  `MAX_STATUS_MEMBERS`, `MAX_TOKENS`, `MAX_NAME_LEN`, `MAX_VERSION_LEN`,
  `is_git_sha`, `is_token`, `is_instance_id` and `is_version`, beside the
  bounds it held, so FerroPULSE's collector can drop its own copy (#294).

### Changed

- Breaking: the `telemetry` feature links `ferrohealth-telemetry` 0.3, so
  `window::Window` implements the 0.3 `request_log::Recorder`. A product on
  `ferrohealth-telemetry` 0.3 linked two copies of the crate beside 0.2.1,
  and its `Window` did not satisfy the request log's `Recorder` bound. A
  product moves to `ferrohealth-telemetry` 0.3 in the same change (#320).

## [0.2.1] - 2026-11-05

### Changed

- The reporter's tests move to their own file, with the public API
  and the behaviour unchanged (#219).

## [0.2.0] - 2026-10-27

### Changed

- Breaking: `window::Window::new` takes any
  `Fn(&Method, Option<&str>) -> Option<Key> + Send + Sync + 'static`, so a
  grouping may capture state, such as the configurable mount a product's
  routes sit under, and group by the part of the template below it. A
  product that passed a `fn` item or a non-capturing closure compiles
  unchanged; one that named `window::Grouping` names the closure bound
  instead. `Window` is no longer `UnwindSafe` or `RefUnwindSafe` (#124).

### Removed

- Breaking: `window::Grouping`, the function-pointer type of a grouping
  (#124).

## [0.1.2] - 2026-10-26

### Added

- The `telemetry` feature: `window::Window` implements
  `ferrohealth_telemetry::request_log::Recorder`, so a product hands its
  window to the shared request log with `RequestLog::with_recorder` and
  writes no adapter of its own (#117).

## [0.1.1] - 2026-10-26

### Added

- `state::Store`, the state the report keeps across restarts and
  processes: the installation id, the start claim, the daily claim and the
  counts of every process since the last daily report. `StateDir`
  implements it for one process; a product whose replicas share a database
  implements it there, so the replicas send one start report, one daily
  report a day and one installation id (#90).
- `reporter::Reporter::with_store` and `reporter::start_with_store`, the
  reporter over a `Store` (#90).
- `reporter::ReportError::SentElsewhere`, the answer of `send_daily` when
  another process of the installation sent the daily report, and
  `ReportError::Store` (#90).

### Changed

- `send_daily` hands the window's counts to the store before it sends, so
  over a shared store the daily report carries every process's counts; over
  `StateDir` nothing changes (#90).

## [0.1.0] - 2026-10-26

### Added

- `section::UsageReportSection`, the `[usage_report]` section with its off
  switch and a collector refused at load unless it is `https` or loopback
  `http` with no userinfo, and `section::ci_of`, the CI detection (#18).
- `state::StateDir`, the instance id created once under `state_dir` and
  the ten-minute bound between start reports (#18).
- `window::Window`, the latency histogram and server errors per request
  group and the product's counters; the quantiles never exceed the slowest
  request seen (#18).
- `envelope`, the closed types of FerroPULSE's report envelope v2, which
  every report the tests build validates against (#18).
- `reporter::Reporter` and `reporter::ProductSection`: the start and daily
  reports, a refusal logged with the collector's status, and a daily report
  that does not arrive keeping its counts for the next try (#18).

[Unreleased]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-usage-report-v0.10.0...HEAD
[0.10.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-usage-report-v0.9.1...ferrohealth-usage-report-v0.10.0
[0.9.1]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-usage-report-v0.9.0...ferrohealth-usage-report-v0.9.1
[0.9.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-usage-report-v0.8.0...ferrohealth-usage-report-v0.9.0
[0.8.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-usage-report-v0.7.0...ferrohealth-usage-report-v0.8.0
[0.7.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-usage-report-v0.6.0...ferrohealth-usage-report-v0.7.0
[0.6.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-usage-report-v0.5.0...ferrohealth-usage-report-v0.6.0
[0.5.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-usage-report-v0.4.1...ferrohealth-usage-report-v0.5.0
[0.4.1]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-usage-report-v0.4.0...ferrohealth-usage-report-v0.4.1
[0.4.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-usage-report-v0.3.0...ferrohealth-usage-report-v0.4.0
[0.3.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-usage-report-v0.2.1...ferrohealth-usage-report-v0.3.0
[0.2.1]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-usage-report-v0.2.0...ferrohealth-usage-report-v0.2.1
[0.2.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-usage-report-v0.1.2...ferrohealth-usage-report-v0.2.0
[0.1.2]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-usage-report-v0.1.1...ferrohealth-usage-report-v0.1.2
[0.1.1]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-usage-report-v0.1.0...ferrohealth-usage-report-v0.1.1
[0.1.0]: https://github.com/FerroHEALTH/FerroSYS/releases/tag/ferrohealth-usage-report-v0.1.0
