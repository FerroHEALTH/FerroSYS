<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Changelog of ferrohealth-health

Every change a product sees is recorded here, following
[Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/). The crate
follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html) and is
released by the tag `ferrohealth-health-vX.Y.Z`.

## [Unreleased]

### Changed

- The crate builds with Rust 1.100.1 and declares Rust 1.99 as its minimum
  supported version (`rust-version`), the toolchain minus one minor release
  as every FerroHEALTH crate does; it was 1.98. The manifest no longer sets
  `homepage`, which repeated the `repository` URL and which Cargo 1.100
  reports as redundant.

## [0.1.1] - 2026-10-26

### Added

- `registry::Outcome::state` and `registry::Outcome::detail`, which read
  what a check found (#92).
- `document::Readiness::without_detail`, the document with the names and
  states and no detail, for a route anyone can reach (#92).

## [0.1.0] - 2026-10-26

### Added

- `document::Readiness` and `document::Summary`, the readiness document
  every server writes and every console reads: the overall state, the phase
  and every indicator's state, ready only while the process serves and no
  indicator is down; the default build is serde alone and compiles for
  `wasm32-unknown-unknown` (#16).
- `registry::Registry` and `registry::HealthIndicator` (feature `registry`):
  every indicator runs at once under a timeout, and one that times out or
  panics counts as down (#16).
- `lifecycle::Lifecycle` (feature `registry`): booting, serving and
  draining, moving forward only (#16).

[Unreleased]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-health-v0.1.1...HEAD
[0.1.1]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-health-v0.1.0...ferrohealth-health-v0.1.1
[0.1.0]: https://github.com/FerroHEALTH/FerroSYS/releases/tag/ferrohealth-health-v0.1.0
