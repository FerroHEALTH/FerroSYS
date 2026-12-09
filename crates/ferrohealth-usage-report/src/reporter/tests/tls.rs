// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The TLS the reporter speaks to the collector: TLS 1.3 alone by default,
//! X25519MLKEM768 first, and TLS 1.2 only where `min_version` lowers it.

use std::net::{SocketAddr, TcpListener};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use ferrohealth_config::tls::TlsVersion;
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{NamedGroup, ProtocolVersion, ServerConfig, ServerConnection};

use super::{Pix, ReportError, reporter_of};
use crate::section::{Endpoint, UsageReportSection};

/// What the peer saw of one handshake: the version and the group it agreed
/// on, and the error that ended it.
#[derive(Debug)]
struct Seen {
    version: Option<ProtocolVersion>,
    group: Option<NamedGroup>,
    error: Option<rustls::Error>,
}

/// A TLS peer on loopback that speaks only `versions` over the aws-lc-rs
/// provider, and the handshake it sees from its first client.
fn peer(versions: &[&'static rustls::SupportedProtocolVersion]) -> (SocketAddr, JoinHandle<Seen>) {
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
        let (mut stream, _) = listener.accept().expect("the reporter connects");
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

/// Sends a start report at `minimum` to `address` and returns how the send
/// ended.
async fn send(address: SocketAddr, minimum: TlsVersion) -> ReportError {
    let dir = tempfile::tempdir().expect("a state directory");
    let reporter = reporter_of(
        &UsageReportSection {
            endpoint: Endpoint::new(&format!("https://{address}/v1/report"))
                .expect("an https collector"),
            state_dir: Some(dir.path().to_path_buf()),
            min_version: minimum,
            ..UsageReportSection::default()
        },
        Pix,
    );
    reporter
        .send_start()
        .await
        .expect_err("the collector's certificate is trusted by no root")
}

#[tokio::test]
async fn the_default_refuses_a_tls_1_2_only_peer() {
    let (address, seen) = peer(&[&rustls::version::TLS12]);
    let error = send(address, TlsVersion::default()).await;
    assert!(matches!(error, ReportError::Request(_)), "{error:?}");
    let seen = seen.join().expect("the peer ends");
    assert!(
        matches!(seen.error, Some(rustls::Error::PeerIncompatible(_))),
        "the hello offers no version the peer speaks: {seen:?}"
    );
    assert_eq!(None, seen.version);
}

#[tokio::test]
async fn the_default_agrees_on_tls_1_3_with_the_hybrid_group() {
    let (address, seen) = peer(rustls::ALL_VERSIONS);
    send(address, TlsVersion::default()).await;
    let seen = seen.join().expect("the peer ends");
    assert_eq!(Some(ProtocolVersion::TLSv1_3), seen.version, "{seen:?}");
    assert_eq!(Some(NamedGroup::X25519MLKEM768), seen.group, "{seen:?}");
}

#[tokio::test]
async fn a_lowered_minimum_speaks_tls_1_2_to_a_tls_1_2_only_peer() {
    let (address, seen) = peer(&[&rustls::version::TLS12]);
    send(address, TlsVersion::Tls12).await;
    let seen = seen.join().expect("the peer ends");
    assert_eq!(Some(ProtocolVersion::TLSv1_2), seen.version, "{seen:?}");
}
