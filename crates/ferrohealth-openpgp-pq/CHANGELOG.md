<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Changelog of ferrohealth-openpgp-pq

Every change a product sees is recorded here, following
[Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/). The crate
follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html) and is
released by the tag `ferrohealth-openpgp-pq-vX.Y.Z`.

## [Unreleased]

### Changed

- The crate builds with Rust 1.100.1 and declares Rust 1.99 as its minimum
  supported version (`rust-version`), the toolchain minus one minor release
  as every FerroHEALTH crate does; it was 1.98. The manifest no longer sets
  `homepage`, which repeated the `repository` URL and which Cargo 1.100
  reports as redundant.

### Security

Shipped with functional changes because: the change beside it moves the
toolchain and the minimum supported Rust version and changes no behaviour,
so a security-only release would carry the same code.

- RUSTSEC-2026-0620, the scalar multiplication bug in the AVX-512 backend
  of `curve25519-dalek`, is accepted for the 4.1.3 that rPGP 0.21 carries,
  with an OpenVEX statement (`security/vex/rust-advisories.openvex.json`):
  4.1.3 compiles that backend only on a nightly compiler, the crate builds
  on stable, and it runs no `curve25519-dalek` arithmetic. The fixed 5.1.0
  is out of reach until rPGP moves to it.

## [0.1.0] - 2026-11-25

### Added

- ML-DSA-65+Ed25519 OpenPGP signatures (RFC 9980 algorithm ID 30) on RFC
  9580 version 6 keys and signatures. rPGP 0.21 reads and writes the packets
  with its `pqc` feature off, and aws-lc-rs computes the Ed25519 half and
  the hedged ML-DSA-65 half over the same dataDigest. Verification requires
  both halves, and signing and verification refuse a hash under 256 bits.
  `key::Key` generates, reads, locks and unlocks a key;
  `certificate::Certificate` checks a certificate and verifies detached
  signatures; `composite` implements rPGP's `KeyDetails`, `SigningKey` and
  `VerifyingKey`. The RFC 9980 Appendix A.3 vectors are part of the tests
  (#438).
- The `ferrohealth-sop` binary (feature `cli`, on by default): `version`,
  `list-profiles`, `generate-key`, `extract-cert`, `sign` and `verify` of
  the Stateless OpenPGP command line, draft-dkg-openpgp-stateless-cli-16,
  with its `@ENV:` and `@FD:` inputs and its return codes (#438).

### Security

Shipped with functional changes because: this is the first release, and
the statements describe the dependencies it ships with.

- Two advisories in rPGP's dependencies that this crate never executes are
  accepted, each with an OpenVEX statement: RUSTSEC-2023-0071 in `rsa`
  (`security/vex/rust-advisories.openvex.json`) and RUSTSEC-2026-0387 in
  `crypto-bigint` (`security/vex/rust-advisories.openvex.json`). The crate
  signs and verifies only with ML-DSA-65+Ed25519 in aws-lc-rs and refuses
  every other algorithm before it is used.

[Unreleased]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-openpgp-pq-v0.1.0...HEAD
[0.1.0]: https://github.com/FerroHEALTH/FerroSYS/releases/tag/ferrohealth-openpgp-pq-v0.1.0
