// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The run path installs the family provider as the rustls process default,
//! so a `reqwest` client a job builds over the defaults falls back to X25519
//! (RFC 10024 with RFC 8446 §4.2.7) with a peer that lacks the hybrid group.

use std::process::ExitCode;

use clap::Parser;
use ferrohealth_server::run::{Failure, Run};
use ferrohealth_server::test_peer::KxPeer;
use rustls::NamedGroup;
use rustls::crypto::aws_lc_rs::kx_group;

/// A binary with no argument of its own.
#[derive(Debug, Parser)]
struct Cli {}

// NOTE: rustls `server/hs.rs`; the peer takes the first group of the client's list it
// supports, so a client that names P-384 before X25519 would agree on P-384 here.
#[test]
fn a_job_s_default_client_falls_back_to_x25519() {
    let peer = KxPeer::start_trusted(vec![
        kx_group::SECP384R1,
        kx_group::X25519,
        kx_group::SECP256R1,
    ])
    .expect("the peer starts");
    let trust =
        reqwest::Certificate::from_pem(peer.trust_pem().as_bytes()).expect("the root reads");
    let url = format!("https://localhost:{}/", peer.address().port());
    let code = Run::new("ferrosys").run(["ferrosys"], |_: Cli| async move {
        let client = reqwest::Client::builder()
            .tls_certs_only([trust])
            .build()
            .map_err(Failure::boxed)?;
        client.get(url).send().await.map_err(Failure::boxed)?;
        Ok(ExitCode::SUCCESS)
    });
    assert_eq!(ExitCode::SUCCESS, code);
    assert_eq!(Ok(Some(NamedGroup::X25519)), peer.first());
}
