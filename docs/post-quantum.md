<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Post-quantum inventory

This page lists every cryptographic use in the FerroSYS crates and their
release workflows, the algorithm each uses, and whether it resists a
cryptographically relevant quantum computer. The machine-readable copy is
`conformance/post-quantum.tsv`, one row per use, with five tab-separated
columns: `use`, `algorithm`, `safe` (`yes` or `no`), `pq_standard` (the
standard that defines the post-quantum form, or `no standard yet`) and
`location`, which ends with the reason in parentheses on a `no standard yet`
row. Every change that adds, removes or changes a cryptographic use
updates both in the same pull request. `scripts/checks/post-quantum.sh
--update` rewrites the table below and the README badge
(`conformance/badges/post-quantum.json`) from the file, and CI fails when
either disagrees with it or a location names a file the tree does not hold.

## The sources

- **NIST IR 8547 (final):** ECDSA, EdDSA and RSA signatures (§4.1.1) and
  ECDH, DH and RSA key establishment (§4.1.2) are deprecated after 2030 and
  disallowed after 2035. Symmetric primitives with at least 128 bits of
  classical security, AES-128 and up, SHA-256 and HMAC-SHA-256 among them,
  stay (§4.1.3); the 112-bit ones are disallowed in 2030. FIPS 203, 204 and
  205 define ML-KEM, ML-DSA and SLH-DSA.
- **The EU coordinated implementation roadmap (NIS Cooperation Group,
  v1.1):** a use case is high-risk when its confidentiality must hold for
  10 years or more, which health records need, and high-risk use cases
  complete the transition by 31.12.2030 (§4.2). After 2030 they use no
  quantum-vulnerable public-key mechanism stand-alone, and standardised
  hybrid solutions are recommended (§4.1).
- **RFC 10024:** the TLS 1.3 hybrid group X25519MLKEM768 (codepoint
  0x11EC), within the hybrid design of RFC 9954.
- **RFC 9980:** post-quantum cryptography in OpenPGP; ML-DSA-65+Ed25519
  (algorithm ID 30) is the signature every implementation must support.
- **RFC 9964:** ML-DSA for JOSE and COSE. **RFC 9881:** ML-DSA in X.509,
  CRLs and OCSP.

A row is `safe` when every key it depends on is established or verified by
a post-quantum or hybrid mechanism, or when it is a symmetric primitive at
128 bits or more. A row is `no standard yet` when no published standard
defines a post-quantum form of its mechanism, or when a third party runs the
mechanism and offers none FerroSYS could choose. Such a row counts as not
safe and stays out of the badge's fraction; every other row counts in it,
whether it is safe or not. A row whose keys the operator's certificates
hold counts as safe when FerroSYS presents and verifies their post-quantum
form under its standard, so TLS certificate authentication counts in every
product (RFC 9881).

## What FerroSYS does

The listener and every client this crate configures (the healthcheck,
`TlsClient::client_config`, `TlsClient::platform_config` and the revocation
link) offer X25519MLKEM768 first in the TLS 1.3 key exchange, then X25519,
P-256 and P-384 for a peer that lacks the hybrid group. `run::Run`
installs the same provider as the rustls process default before a
product's job runs, so every other rustls user in a product that starts
through it, the reqwest client `TlsClient::apply` configures and the
database drivers included, offers the same order.

A server picks the group. A rustls server from 0.23.49 on picks by
`NamedGroup::rank`, whatever order the client lists: a post-quantum group
first, then P-384, P-521 and X448, then X25519 and P-256, in TLS 1.2 as in
TLS 1.3. So the listener agrees on X25519MLKEM768 with every client that
offers it, and on P-384 with a classical client that offers P-384 beside
X25519. A client of these crates agrees on X25519MLKEM768 with every peer
that supports it; with a peer that lacks it, the classical group is the
peer's choice, P-384 from a rustls peer. P-384 is no weaker than X25519
classically, and neither resists a quantum computer. The tests assert both
halves: the groups each client offers in its ClientHello, recorded by the
test peer, and the group each handshake agrees on.

The key exchange protects what a session carries against an attacker who
records it now and decrypts it later, the risk the roadmap gives first
place. A peer is authenticated by the certificates the operator issues.
The listener, the healthcheck and `TlsClient::client_config` present and
verify ML-DSA-44, ML-DSA-65 and ML-DSA-87 certificates (RFC 9881) in TLS
1.3, under the signature schemes IANA assigned at 0x0904 to 0x0906 for
draft-ietf-tls-mldsa-06. The revocation check verifies CRLs and OCSP
answers that an ML-DSA CA signs. The operator's PKI decides the algorithm,
so these two rows count as safe: an ML-DSA PKI is verified end to end, and
a classical PKI is the operator's choice. `TlsClient::platform_config`
splits by root (#470). A chain to a root the table names is verified by
webpki over the provider's algorithms, so an ML-DSA chain verifies on every
operating system, the platform verifiers of macOS and Windows refusing
one; a chain to a root of `trust_roots_file` must also clear the revocation
check, which fails closed when no source answers, and a chain to a root of
`trust_roots_without_revocation_file` is trusted with no check and logged
at each connection. A chain to any other root is the platform verifier's,
under the operating system's policy, and that use is its own row, which is
`no`. rustls-platform-verifier 0.7.1 verifies on Linux with webpki over the
provider's algorithms, ML-DSA among them; on macOS it evaluates the chain
with SecTrust, which refuses an ML-DSA certificate (#470), and on Windows
with CryptoAPI (`CertGetCertificateChain`), which no test shows taking
ML-DSA. These crates run inside products on every operating system, so the
row stays `no` until the macOS and Windows verifiers accept ML-DSA
certificates (RFC 9881). TLS 1.2 defines no ML-DSA signature, so a
connection that falls back to TLS 1.2 authenticates classically.

## The rows with no post-quantum form to choose

Three rows stay classical and are `no standard yet`. The TLS 1.2 key
exchange has no post-quantum standard, and a third party runs the other
two and offers none FerroSYS could choose:

- **The TLS 1.2 key exchange:** X25519MLKEM768 is a TLS 1.3 group
  (RFC 10024), and no post-quantum key exchange will be specified for
  TLS 1.2: the TLS working group's work is "focused exclusively on TLS 1.3
  or later" (RFC 9851 §2). The listener and the clients speak TLS 1.3
  unless the operator lowers `min_version`. The option stays because "in the
  eHDSI Trust Model, at least TLS 1.2 SHALL be used" (eHDSI Cryptographic
  Algorithms 9.0.0 §3), so a product facing an eHDSI peer may need it.
- **crates.io publishing:** Trusted Publishing exchanges an OIDC token
  that GitHub issues, and GitHub's issuer lists RS256 as its only signing
  algorithm (`id_token_signing_alg_values_supported` at
  <https://token.actions.githubusercontent.com/.well-known/openid-configuration>).
- **Release build provenance:** `actions/attest-build-provenance` signs
  through Sigstore, and Sigstore's algorithm registry marks ML-DSA-44,
  ML-DSA-65 and ML-DSA-87 as not yet operational
  (<https://github.com/sigstore/architecture-docs/blob/60730f3251c28a96920c718bc65a59ad69ef2dc4/algorithm-registry.md>).

## The inventory

| Use | Algorithm | Safe | Post-quantum standard | Location |
|---|---|---|---|---|
| TLS 1.3 key exchange of the listener | X25519MLKEM768 with a client that offers it; with one that does not, the classical group rustls 0.23.49 ranks highest of those both sides support: P-384, then X25519 or P-256 | yes | RFC 10024 | `crates/ferrohealth-server/src/tls.rs` |
| TLS 1.3 key exchange of the healthcheck, TlsClient and revocation clients | X25519MLKEM768 offered first, then X25519, P-256 and P-384; a peer without the hybrid chooses among those (a rustls 0.23.49 server by its rank, P-384 first) | yes | RFC 10024 | `crates/ferrohealth-server/src/tls.rs, crates/ferrohealth-server/src/tls_client.rs, crates/ferrohealth-server/src/revocation.rs` |
| TLS 1.3 key exchange of reqwest clients and other default-provider rustls users | X25519MLKEM768 offered first, then X25519, P-256 and P-384; a peer without the hybrid chooses among those, a rustls 0.23.49 server by its rank, P-384 first (tls::provider, installed as the process default by run::Run) | yes | RFC 10024 | `crates/ferrohealth-server/src/run.rs, crates/ferrohealth-server/src/tls_client.rs (TlsClient::apply)` |
| TLS 1.3 key exchange of the OTLP export | X25519MLKEM768 offered first, through the TlsClient configuration | yes | RFC 10024 | `crates/ferrohealth-telemetry/src/telemetry/otlp.rs` |
| TLS 1.3 key exchange of the performance gate's database client | X25519MLKEM768 offered first, then X25519, P-256 and P-384; a peer without the hybrid chooses among those (a rustls 0.23.49 server by its rank, P-384 first) | yes | RFC 10024 | `crates/ferrohealth-perf/src/database/transport.rs` |
| TLS 1.2 key exchange where min_version lowers the minimum | ECDHE over X25519, P-256 or P-384, the listener choosing by the rustls 0.23.49 rank, P-384 first | no | no standard yet | `crates/ferrohealth-server/src/tls.rs (protocol_versions; RFC 9851 §2: TLS 1.2 gets no post-quantum key exchange)` |
| TLS certificate authentication of the listener, the healthcheck and TlsClient::client_config | ML-DSA-44, ML-DSA-65 or ML-DSA-87 in TLS 1.3, or ECDSA, RSA or Ed25519, as the operator's certificates hold | yes | RFC 9881; draft-ietf-tls-mldsa-06 (IANA TLS SignatureScheme 0x0904 to 0x0906) | `crates/ferrohealth-server/src/tls.rs, crates/ferrohealth-server/src/tls_client.rs` |
| TLS server certificate verification of TlsClient::platform_config, a chain to a root of the table | ML-DSA-44, ML-DSA-65 or ML-DSA-87 in TLS 1.3, verified by webpki over the provider's algorithms on every operating system with the revocation check of trust_roots_file mandatory, or ECDSA, RSA or Ed25519, as the operator's certificates hold | yes | RFC 9881; draft-ietf-tls-mldsa-06 (IANA TLS SignatureScheme 0x0904 to 0x0906) | `crates/ferrohealth-server/src/tls_client/platform.rs, crates/ferrohealth-server/src/revocation.rs` |
| TLS server certificate verification of TlsClient::platform_config, a chain to a platform (operating system) root | the platform verifier of rustls-platform-verifier 0.7.1: on Linux webpki over the provider's algorithms, ML-DSA in TLS 1.3 among them; on macOS SecTrust, which refuses an ML-DSA certificate (#470); on Windows CryptoAPI, which no test shows taking ML-DSA; ECDSA, RSA or Ed25519 on each | no | RFC 9881; draft-ietf-tls-mldsa-06 (IANA TLS SignatureScheme 0x0904 to 0x0906) | `crates/ferrohealth-server/src/tls_client/platform.rs (a library crate runs on every operating system, so the row is no until the macOS and Windows verifiers take ML-DSA: rustls-platform-verifier 0.7.1 apple.rs evaluates with SecTrust, windows.rs with CertGetCertificateChain, others.rs with webpki)` |
| TLS server certificate verification of the performance gate's database client, a chain to an sslrootcert root | ML-DSA-44, ML-DSA-65 or ML-DSA-87 in TLS 1.3, verified by webpki over the provider's algorithms on every operating system, or ECDSA, RSA or Ed25519, as the sslrootcert certificates hold | yes | RFC 9881; draft-ietf-tls-mldsa-06 (IANA TLS SignatureScheme 0x0904 to 0x0906) | `crates/ferrohealth-perf/src/database/transport.rs` |
| TLS server certificate verification of the performance gate's database client with sslrootcert=system, a chain to a platform (operating system) root | the platform verifier of rustls-platform-verifier 0.7.1: on Linux webpki over the provider's algorithms, ML-DSA in TLS 1.3 among them; on macOS SecTrust, which refuses an ML-DSA certificate (#470); on Windows CryptoAPI, which no test shows taking ML-DSA; ECDSA, RSA or Ed25519 on each | no | RFC 9881; draft-ietf-tls-mldsa-06 (IANA TLS SignatureScheme 0x0904 to 0x0906) | `crates/ferrohealth-perf/src/database/transport.rs (the platform verifier of rustls-platform-verifier 0.7.1, as the TlsClient::platform_config row: apple.rs evaluates with SecTrust, windows.rs with CertGetCertificateChain, others.rs with webpki)` |
| TLS record protection | AES-128-GCM, AES-256-GCM, ChaCha20-Poly1305 | yes | NIST IR 8547 4.1.3 | `crates/ferrohealth-server/src/tls.rs` |
| CRL and OCSP response signature verification | ML-DSA-44, ML-DSA-65 or ML-DSA-87, or RSA PKCS#1 v1.5 or ECDSA, as the issuing CA's key holds | yes | RFC 9881 | `crates/ferrohealth-server/src/revocation/signature.rs` |
| OCSP CertID and certificate digests | SHA-1 (RFC 6960 CertID), SHA-256 | yes | NIST IR 8547 4.1.3 | `crates/ferrohealth-server/src/revocation/ocsp.rs, crates/ferrohealth-server/src/revocation/chain.rs` |
| OpenPGP signatures of ferrohealth-openpgp-pq | ML-DSA-65+Ed25519 (RFC 9980 algorithm ID 30) over SHA2-512, v6 keys and signatures | yes | RFC 9980 | `crates/ferrohealth-openpgp-pq/src/composite.rs` |
| Password protection of a ferrohealth-openpgp-pq secret key | AEAD with an Argon2 derived key (RFC 9580 v6 S2K) | yes | NIST IR 8547 4.1.3 | `crates/ferrohealth-openpgp-pq/src/key.rs` |
| DPoP proofs the performance gate signs | ML-DSA-44, ML-DSA-65 or ML-DSA-87 with an ML-DSA plan key, or ES256 or ES384 with an EC key, as the plan's key holds | yes | RFC 9964 | `crates/ferrohealth-perf/src/credentials.rs` |
| Client assertions the performance gate signs | ML-DSA-44, ML-DSA-65 or ML-DSA-87 with an ML-DSA plan key, or ES256, ES384, RS256 to PS512 or EdDSA with a classical key, as the plan's key holds | yes | RFC 9964 | `crates/ferrohealth-perf/src/credentials.rs` |
| crates.io publishing | Trusted Publishing (OIDC token from GitHub, RS256) | no | no standard yet | `.github/workflows/release.yml, .github/workflows/publish-crates.yml (GitHub runs the OIDC issuer and lists only RS256 in its id_token_signing_alg_values_supported)` |
| Release build provenance | Sigstore attestation (ECDSA P-256) | no | no standard yet | `.github/workflows/release-crate.yml (Sigstore runs the signing and its algorithm registry marks ML-DSA not yet operational)` |
