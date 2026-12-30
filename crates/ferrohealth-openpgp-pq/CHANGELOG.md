<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Changelog of ferrohealth-openpgp-pq

Every change a product sees is recorded here, following
[Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/). The crate
follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html) and is
released by the tag `ferrohealth-openpgp-pq-vX.Y.Z`.

## [Unreleased]

## [0.3.0] - 2026-12-30

### Changed

- Breaking: the crate requires `pgp` (rPGP) 0.23 in place of 0.22. rPGP
  types are part of the public API, so a product that names one moves to
  `pgp` 0.23 in the same change as this release. rPGP 0.23 takes its random
  numbers from `rand` 0.10, so a product that calls an rPGP function with a
  generator of `rand` 0.8 moves that too (#593).

### Security

Shipped with functional changes because: rPGP reaches the fixed versions
only in 0.23, which is a breaking release of a public dependency.

- `rsa` moves to 0.10, which fixes the timing side channel of RSA private-key
  operations (GHSA-c38w-74pg-36hr, RUSTSEC-2023-0071). `crypto-bigint` 0.5
  (RUSTSEC-2026-0387) and `curve25519-dalek` 4.1 (RUSTSEC-2026-0620) leave
  the dependencies with it. This crate never ran the affected code of the
  three, and their OpenVEX statements are deleted (#593).

## [0.2.0] - 2026-12-15

### Changed

- Breaking: the crate requires `pgp` (rPGP) 0.22 in place of 0.21. rPGP
  types are part of the public API (`Certificate::from_signed` takes a
  `SignedPublicKey`, `Key::from_signed` a `SignedSecretKey`, the composite
  keys implement rPGP's `KeyDetails`, `SigningKey` and `VerifyingKey`, and
  times and fingerprints are rPGP's `Timestamp` and `Fingerprint`), so a
  product that names one moves to `pgp` 0.22 in the same change as this
  release. A Key Expiration Time of zero still means the key never expires
  (RFC 9580 §5.2.3.13), and when a self-signature carries more than one,
  the last one counts, as rPGP 0.22 reads it (#677).
- The crate builds with Rust 1.100.1 and declares Rust 1.99 as its minimum
  supported version (`rust-version`), the toolchain minus one minor release
  as every FerroHEALTH crate does; it was 1.98. The manifest no longer sets
  `homepage`, which repeated the `repository` URL and which Cargo 1.100
  reports as redundant.

### Security

Shipped with functional changes because: the entry accepts an advisory
whose fix no rPGP release reaches yet, so a security-only release would
change no code.

- RUSTSEC-2026-0620, the scalar multiplication bug in the AVX-512 backend
  of `curve25519-dalek`, is accepted for the 4.1.3 that rPGP 0.22 carries,
  with an OpenVEX statement (`security/vex/rust-advisories.openvex.json`):
  4.1.3 compiles that backend only on a nightly compiler, the crate builds
  on stable, and it runs no `curve25519-dalek` arithmetic. The fixed 5.1.0
  is out of reach until rPGP releases on it.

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

[Unreleased]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-openpgp-pq-v0.2.0...HEAD
[0.2.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-openpgp-pq-v0.1.0...ferrohealth-openpgp-pq-v0.2.0
[0.1.0]: https://github.com/FerroHEALTH/FerroSYS/releases/tag/ferrohealth-openpgp-pq-v0.1.0
