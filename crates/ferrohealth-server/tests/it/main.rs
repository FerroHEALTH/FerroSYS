// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Integration tests over the public API of ferrohealth-server.

// NOTE: no specification governs this: our own design; the tests moved from the
// inline test module keep its context, so clippy reads them as tests.
#![cfg(test)]

#[cfg(feature = "revocation")]
mod revocation;
#[cfg(all(feature = "revocation", feature = "test-peer"))]
mod run;
mod stack;
#[cfg(feature = "test-peer")]
mod test_peer;
mod tls;
