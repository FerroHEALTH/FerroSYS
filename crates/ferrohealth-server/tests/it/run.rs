// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The run path installs the family provider as the rustls process default,
//! so a `reqwest` client a job builds over the defaults offers
//! X25519MLKEM768 first, then X25519 ahead of P-384 (RFC 10024 with
//! RFC 8446 §4.2.7): it agrees on the hybrid group with a peer that has it,
//! and falls back to a classical group with a peer that lacks it.

use std::process::ExitCode;

use clap::Parser;
use ferrohealth_server::run::{Failure, Run};
use ferrohealth_server::test_peer::KxPeer;
use rustls::NamedGroup;
use rustls::crypto::SupportedKxGroup;
use rustls::crypto::aws_lc_rs::kx_group;

/// A binary with no argument of its own.
#[derive(Debug, Parser)]
struct Cli {}

/// The groups the family provider offers, in its order.
const FAMILY: [NamedGroup; 4] = [
    NamedGroup::X25519MLKEM768,
    NamedGroup::X25519,
    NamedGroup::secp256r1,
    NamedGroup::secp384r1,
];

/// A peer offering `groups`, once a job has sent it one request through a
/// `reqwest` client over the defaults.
fn default_client_against(groups: Vec<&'static dyn SupportedKxGroup>) -> KxPeer {
    let peer = KxPeer::start_trusted(groups).expect("the peer starts");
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
    peer
}

#[test]
fn a_job_s_default_client_agrees_on_x25519mlkem768_with_a_hybrid_peer() {
    let peer = default_client_against(vec![kx_group::X25519, kx_group::X25519MLKEM768]);
    assert_eq!(Ok(FAMILY.to_vec()), peer.offered(0));
    assert_eq!(Ok(Some(NamedGroup::X25519MLKEM768)), peer.first());
}

// NOTE: rustls 0.23.49 `NamedGroup::rank`; the peer picks the group it ranks highest,
// P-384 ahead of X25519, so the client's order shows in what it offered.
#[test]
fn a_job_s_default_client_falls_back_to_a_classical_group() {
    let peer = default_client_against(vec![
        kx_group::SECP384R1,
        kx_group::X25519,
        kx_group::SECP256R1,
    ]);
    assert_eq!(Ok(FAMILY.to_vec()), peer.offered(0));
    assert_eq!(Ok(Some(NamedGroup::secp384r1)), peer.first());
}
