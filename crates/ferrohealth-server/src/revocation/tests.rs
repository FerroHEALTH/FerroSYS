// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The TLS a revocation source is asked over: TLS 1.3 alone by default,
//! X25519MLKEM768 first, and TLS 1.2 only where `min_version` lowers it.

use std::net::{SocketAddr, TcpListener};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use ferrohealth_config::tls::TlsVersion;
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{NamedGroup, ProtocolVersion, ServerConfig, ServerConnection};
use url::Url;

use super::{RevocationCheck, StatusError, fetch};

/// What the source saw of one handshake: the version and the group it
/// agreed on, and the error that ended it.
#[derive(Debug)]
struct Seen {
    version: Option<ProtocolVersion>,
    group: Option<NamedGroup>,
    error: Option<rustls::Error>,
}

/// An `https` source on loopback that speaks only `versions` over the
/// aws-lc-rs provider, and the handshake it sees from its first client.
fn source(
    versions: &[&'static rustls::SupportedProtocolVersion],
) -> (SocketAddr, JoinHandle<Seen>) {
    let generated = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()])
        .expect("a certificate is generated");
    let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(
        generated.signing_key.serialize_der(),
    ));
    let config = ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_protocol_versions(versions)
    .expect("the provider speaks the listed versions")
    .with_no_client_auth()
    .with_single_cert(vec![generated.cert.der().clone()], key)
    .expect("the identity is taken");
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let address = listener.local_addr().expect("the bound address");
    let seen = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("the check connects");
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("a read timeout");
        let mut connection = ServerConnection::new(Arc::new(config)).expect("a connection");
        let mut seen = Seen {
            version: None,
            group: None,
            error: None,
        };
        while connection.is_handshaking() {
            match connection.read_tls(&mut stream) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            let processed = connection.process_new_packets();
            seen.version = connection.protocol_version();
            seen.group = connection
                .negotiated_key_exchange_group()
                .map(rustls::crypto::SupportedKxGroup::name);
            while connection.wants_write() {
                if connection.write_tls(&mut stream).is_err() {
                    break;
                }
            }
            if let Err(error) = processed {
                seen.error = Some(error);
                break;
            }
        }
        seen
    });
    (address, seen)
}

/// Asks the CRL at `address` through a check at `minimum`.
async fn ask(address: SocketAddr, minimum: TlsVersion) -> StatusError {
    let root = rcgen::generate_simple_self_signed(vec!["root.example".to_owned()])
        .expect("a root is generated");
    let check =
        RevocationCheck::from_pem(&root.cert.pem(), None, minimum).expect("the check builds");
    let url = Url::parse(&format!("https://{address}/root.crl")).expect("a URL");
    fetch::get(&check.inner.fetch, &url, Duration::from_secs(10))
        .await
        .expect_err("the source's certificate is trusted by no root")
}

#[tokio::test]
async fn a_source_is_asked_at_tls_1_3_with_the_hybrid_group_by_default() {
    let (address, seen) = source(rustls::ALL_VERSIONS);
    ask(address, TlsVersion::default()).await;
    let seen = seen.join().expect("the source ends");
    assert_eq!(Some(ProtocolVersion::TLSv1_3), seen.version, "{seen:?}");
    assert_eq!(Some(NamedGroup::X25519MLKEM768), seen.group, "{seen:?}");
}

#[tokio::test]
async fn a_tls_1_2_only_source_is_refused_by_default() {
    let (address, seen) = source(&[&rustls::version::TLS12]);
    let error = ask(address, TlsVersion::default()).await;
    assert!(matches!(error, StatusError::Fetch(_)), "{error:?}");
    let seen = seen.join().expect("the source ends");
    assert!(
        matches!(seen.error, Some(rustls::Error::PeerIncompatible(_))),
        "the hello offers no version the source speaks: {seen:?}"
    );
    assert_eq!(None, seen.version);
}

#[tokio::test]
async fn a_lowered_minimum_asks_a_tls_1_2_only_source_at_tls_1_2() {
    let (address, seen) = source(&[&rustls::version::TLS12]);
    ask(address, TlsVersion::Tls12).await;
    let seen = seen.join().expect("the source ends");
    assert_eq!(Some(ProtocolVersion::TLSv1_2), seen.version, "{seen:?}");
}
