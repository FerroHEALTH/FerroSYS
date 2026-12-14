// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Integration tests over the public API and the binary of ferrohealth-perf.

// NOTE: no specification governs this: our own design; the helpers beside the
// tests share their context, so clippy reads them as tests.
#![cfg(test)]

mod ab;
mod assertion;
mod base;
mod bindings;
mod cli;
mod database_tls;
mod gate;
mod load;
mod mllp;
mod plant;
mod support;
