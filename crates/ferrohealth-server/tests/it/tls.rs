// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The family provider and the version list a product builds its own rustls
//! configuration over.

use std::sync::Arc;

use ferrohealth_config::tls::TlsVersion;
use ferrohealth_server::tls::{protocol_versions, provider};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
use rustls::{
    CipherSuite, ClientConfig, ClientConnection, NamedGroup, ProtocolVersion, RootCertStore,
    ServerConfig, ServerConnection,
};

/// A self-signed certificate for `localhost` and its key.
fn identity() -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
    let generated = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()])
        .expect("a certificate is generated");
    let key = PrivatePkcs8KeyDer::from(generated.signing_key.serialize_der());
    (generated.cert.der().clone(), key.into())
}

/// A client a product builds over the public surface at `minimum`, trusting
/// `root`.
fn client(minimum: TlsVersion, root: &CertificateDer<'static>) -> ClientConfig {
    let mut roots = RootCertStore::empty();
    roots.add(root.clone()).expect("the root is taken");
    ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(protocol_versions(minimum))
        .expect("the family provider speaks the listed versions")
        .with_root_certificates(roots)
        .with_no_client_auth()
}

/// A server over the aws-lc-rs default provider that speaks only `versions`.
fn server(
    versions: &[&'static rustls::SupportedProtocolVersion],
    (chain, key): (CertificateDer<'static>, PrivateKeyDer<'static>),
) -> ServerConfig {
    ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_protocol_versions(versions)
        .expect("the default provider speaks the listed versions")
        .with_no_client_auth()
        .with_single_cert(vec![chain], key)
        .expect("the identity is taken")
}

/// What one in-memory handshake agreed on, or the client's error.
fn handshake(
    client: ClientConfig,
    server: ServerConfig,
) -> Result<(ProtocolVersion, NamedGroup, CipherSuite), rustls::Error> {
    let name = ServerName::try_from("localhost").expect("a server name");
    let mut client = ClientConnection::new(Arc::new(client), name).expect("a client connection");
    let mut server = ServerConnection::new(Arc::new(server)).expect("a server connection");
    while client.is_handshaking() || server.is_handshaking() {
        let mut wire = Vec::new();
        while client.wants_write() {
            client.write_tls(&mut wire).expect("the client writes");
        }
        server
            .read_tls(&mut wire.as_slice())
            .expect("the server reads");
        let processed = server.process_new_packets();
        let mut answer = Vec::new();
        while server.wants_write() {
            server.write_tls(&mut answer).expect("the server writes");
        }
        client
            .read_tls(&mut answer.as_slice())
            .expect("the client reads");
        client.process_new_packets()?;
        if processed.is_err() {
            break;
        }
    }
    Ok((
        client.protocol_version().expect("a version"),
        client
            .negotiated_key_exchange_group()
            .expect("a group")
            .name(),
        client.negotiated_cipher_suite().expect("a suite").suite(),
    ))
}

#[test]
fn the_family_provider_leads_with_the_hybrid_group_and_four_tls_1_2_suites() {
    let provider = provider();
    let groups: Vec<NamedGroup> = provider
        .kx_groups
        .iter()
        .map(|group| group.name())
        .collect();
    assert_eq!(
        vec![
            NamedGroup::X25519MLKEM768,
            NamedGroup::X25519,
            NamedGroup::secp256r1,
            NamedGroup::secp384r1,
        ],
        groups
    );
    let tls12: Vec<CipherSuite> = provider
        .cipher_suites
        .iter()
        .filter(|suite| suite.tls13().is_none())
        .map(rustls::SupportedCipherSuite::suite)
        .collect();
    assert_eq!(
        vec![
            CipherSuite::TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256,
            CipherSuite::TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256,
            CipherSuite::TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384,
            CipherSuite::TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384,
        ],
        tls12
    );
}

#[test]
fn the_version_list_holds_tls_1_2_only_where_the_minimum_is_lowered() {
    let versions = |minimum| -> Vec<ProtocolVersion> {
        protocol_versions(minimum)
            .iter()
            .map(|supported| supported.version)
            .collect()
    };
    assert_eq!(
        vec![ProtocolVersion::TLSv1_3],
        versions(TlsVersion::default())
    );
    assert_eq!(
        vec![ProtocolVersion::TLSv1_3, ProtocolVersion::TLSv1_2],
        versions(TlsVersion::Tls12)
    );
}

#[test]
fn a_client_built_over_the_defaults_agrees_on_tls_1_3_with_the_hybrid_group() {
    let identity = identity();
    let client = client(TlsVersion::default(), &identity.0);
    let agreed =
        handshake(client, server(rustls::ALL_VERSIONS, identity)).expect("the handshake completes");
    assert_eq!(ProtocolVersion::TLSv1_3, agreed.0);
    assert_eq!(NamedGroup::X25519MLKEM768, agreed.1);
}

#[test]
fn a_client_built_over_the_defaults_refuses_a_tls_1_2_only_peer() {
    let identity = identity();
    let client = client(TlsVersion::default(), &identity.0);
    let refused = handshake(client, server(&[&rustls::version::TLS12], identity));
    assert!(
        matches!(refused, Err(rustls::Error::AlertReceived(_))),
        "the peer refuses the hello: {refused:?}"
    );
}

#[test]
fn a_lowered_minimum_speaks_tls_1_2_with_an_rfc_9325_suite() {
    let identity = identity();
    let client = client(TlsVersion::Tls12, &identity.0);
    let (version, _, suite) = handshake(client, server(&[&rustls::version::TLS12], identity))
        .expect("the handshake completes");
    assert_eq!(ProtocolVersion::TLSv1_2, version);
    assert_eq!(CipherSuite::TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256, suite);
}
