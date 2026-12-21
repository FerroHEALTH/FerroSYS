// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The key exchange test peer and probe: a hybrid side and a hybrid side
//! agree on X25519MLKEM768 (RFC 10024), a classical-only side on X25519
//! (RFC 8446 §4.2.7), and the peer records the groups each client offered.

use std::sync::Arc;
use std::time::{Duration, Instant};

use ferrohealth_server::test_peer::{KxPeer, NotRecorded, ProbeError, kx_probe};
use rustls::crypto::SupportedKxGroup;
use rustls::crypto::aws_lc_rs::{self, kx_group};
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::{NamedGroup, RootCertStore, ServerConfig};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

/// The groups of a hybrid side, the hybrid first.
fn hybrid() -> Vec<&'static dyn SupportedKxGroup> {
    vec![kx_group::X25519MLKEM768, kx_group::X25519]
}

/// The groups of a classical-only side.
fn classical() -> Vec<&'static dyn SupportedKxGroup> {
    vec![kx_group::X25519]
}

/// The name both peers' certificates carry.
fn localhost() -> ServerName<'static> {
    ServerName::try_from("localhost").expect("a name")
}

#[tokio::test]
async fn a_hybrid_probe_and_a_hybrid_peer_agree_on_x25519mlkem768() {
    // NOTE: rustls 0.23.49 `NamedGroup::rank`; the peer ranks the hybrid first whatever
    // order either side lists, so its own classical-first list does not decide.
    let peer = KxPeer::start_trusted(vec![kx_group::X25519, kx_group::X25519MLKEM768])
        .expect("the peer starts");
    let agreed = kx_probe(peer.address(), localhost(), peer.roots(), hybrid()).await;
    assert_eq!(
        NamedGroup::X25519MLKEM768,
        agreed.expect("the handshake completes")
    );
    let seen = peer.handshake(0).expect("the connection is recorded");
    assert_eq!(Some(NamedGroup::X25519MLKEM768), seen.group, "{seen:?}");
    assert_eq!(
        Ok(vec![NamedGroup::X25519MLKEM768, NamedGroup::X25519]),
        peer.offered(0)
    );
    assert!(seen.completed, "{seen:?}");
    assert_eq!(0, seen.client_certificates, "{seen:?}");
}

#[tokio::test]
async fn a_classical_only_side_agrees_on_x25519() {
    let peer = KxPeer::start_trusted(classical()).expect("the peer starts");
    let agreed = kx_probe(peer.address(), localhost(), peer.roots(), hybrid()).await;
    assert_eq!(NamedGroup::X25519, agreed.expect("the handshake completes"));
    assert_eq!(Ok(Some(NamedGroup::X25519)), peer.first());
    assert_eq!(
        Ok(vec![NamedGroup::X25519MLKEM768, NamedGroup::X25519]),
        peer.offered(0)
    );

    let peer = KxPeer::start_trusted(hybrid()).expect("the peer starts");
    let agreed = kx_probe(peer.address(), localhost(), peer.roots(), classical()).await;
    assert_eq!(NamedGroup::X25519, agreed.expect("the handshake completes"));
    assert_eq!(Ok(Some(NamedGroup::X25519)), peer.first());
    assert_eq!(Ok(vec![NamedGroup::X25519]), peer.offered(0));
}

#[tokio::test]
async fn a_client_that_refuses_the_certificate_still_shows_its_group() {
    for (groups, want) in [
        (hybrid(), NamedGroup::X25519MLKEM768),
        (classical(), NamedGroup::X25519),
    ] {
        let peer = KxPeer::start(groups).expect("the peer starts");
        let refused = kx_probe(
            peer.address(),
            localhost(),
            RootCertStore::empty(),
            hybrid(),
        )
        .await;
        assert!(
            matches!(refused, Err(ProbeError::Handshake(_))),
            "{refused:?}"
        );
        let seen = peer.handshake(0).expect("the connection is recorded");
        assert_eq!(Some(want), seen.group, "{seen:?}");
        assert!(!seen.completed, "{seen:?}");
        assert_eq!(
            Ok(vec![NamedGroup::X25519MLKEM768, NamedGroup::X25519]),
            peer.offered(0)
        );
    }
}

#[tokio::test]
async fn the_self_signed_peer_is_trusted_by_its_own_certificate() {
    let peer = KxPeer::start(hybrid()).expect("the peer starts");
    let agreed = kx_probe(peer.address(), localhost(), peer.roots(), hybrid()).await;
    assert_eq!(
        NamedGroup::X25519MLKEM768,
        agreed.expect("the handshake completes")
    );
    let parsed = CertificateDer::from_pem_slice(peer.trust_pem().as_bytes()).expect("PEM");
    assert_eq!(peer.trust(), &parsed);
}

#[tokio::test]
async fn the_trusted_peer_answers_a_request_with_204() {
    let peer = KxPeer::start_trusted(hybrid()).expect("the peer starts");
    assert_eq!(format!("https://{}/", peer.address()), peer.url());
    let config =
        rustls::ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .expect("TLS 1.3")
            .with_root_certificates(peer.roots())
            .with_no_client_auth();
    let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
    let stream = tokio::net::TcpStream::connect(peer.address())
        .await
        .expect("the peer answers");
    let name = ServerName::try_from("127.0.0.1").expect("an address name");
    let mut tls = connector
        .connect(name, stream)
        .await
        .expect("the certificate names 127.0.0.1");
    tls.write_all(b"GET / HTTP/1.1\r\nhost: 127.0.0.1\r\n\r\n")
        .await
        .expect("the request is sent");
    let mut answer = Vec::new();
    tls.read_to_end(&mut answer)
        .await
        .expect("the answer reads");
    assert!(
        answer.starts_with(b"HTTP/1.1 204 No Content\r\n"),
        "{}",
        String::from_utf8_lossy(&answer)
    );
    assert_eq!(Ok(Some(NamedGroup::X25519MLKEM768)), peer.first());
}

#[tokio::test]
async fn a_peer_over_a_caller_configuration_records_its_connections() {
    let generated =
        rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).expect("a certificate");
    let key = PrivateKeyDer::from_pem_slice(generated.signing_key.serialize_pem().as_bytes())
        .expect("the key");
    let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .expect("TLS 1.3")
        .with_no_client_auth()
        .with_single_cert(vec![generated.cert.der().clone()], key)
        .expect("the certificate serves");
    let peer = KxPeer::serving(config, generated.cert.pem()).expect("the peer starts");
    for (groups, want) in [
        (classical(), NamedGroup::X25519),
        (hybrid(), NamedGroup::X25519MLKEM768),
    ] {
        let agreed = kx_probe(peer.address(), localhost(), peer.roots(), groups).await;
        assert_eq!(want, agreed.expect("the handshake completes"));
    }
    assert_eq!(Ok(Some(NamedGroup::X25519)), peer.agreed(0));
    assert_eq!(Ok(Some(NamedGroup::X25519MLKEM768)), peer.agreed(1));
    assert!(
        KxPeer::serving(
            ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
                .with_protocol_versions(&[&rustls::version::TLS13])
                .expect("TLS 1.3")
                .with_no_client_auth()
                .with_single_cert(
                    vec![generated.cert.der().clone()],
                    PrivateKeyDer::from_pem_slice(generated.signing_key.serialize_pem().as_bytes())
                        .expect("the key"),
                )
                .expect("the certificate serves"),
            String::from("no certificate"),
        )
        .is_err()
    );
}

#[tokio::test]
async fn a_connection_that_never_came_is_named_with_the_count() {
    let peer = KxPeer::start_trusted(hybrid()).expect("the peer starts");
    let agreed = kx_probe(peer.address(), localhost(), peer.roots(), hybrid()).await;
    agreed.expect("the handshake completes");
    let missing = tokio::task::spawn_blocking(move || peer.agreed(1))
        .await
        .expect("the wait ends");
    assert_eq!(
        Err(NotRecorded {
            index: 1,
            recorded: 1
        }),
        missing
    );
}

#[tokio::test]
async fn the_probe_names_a_listener_it_cannot_reach() {
    let address = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a loopback port");
        listener.local_addr().expect("an address")
    };
    let refused = kx_probe(address, localhost(), RootCertStore::empty(), hybrid()).await;
    assert!(
        matches!(refused, Err(ProbeError::Connect(_))),
        "{refused:?}"
    );
}

#[tokio::test]
async fn the_family_listener_agrees_on_x25519mlkem768_and_still_on_x25519() {
    let dir = tempfile::tempdir().expect("a directory");
    let generated =
        rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).expect("a certificate");
    let certificate_file = dir.path().join("server.pem");
    let key_file = dir.path().join("server.key");
    std::fs::write(&certificate_file, generated.cert.pem()).expect("written");
    std::fs::write(&key_file, generated.signing_key.serialize_pem()).expect("written");
    let section: ferrohealth_server::section::TlsSection = toml::from_str(&format!(
        "certificate_file = {:?}\nkey_file = {:?}",
        certificate_file.display().to_string(),
        key_file.display().to_string()
    ))
    .expect("a TLS section");
    let served = ferrohealth_server::tls::ReloadableTls::new(&section)
        .expect("the listener's TLS")
        .current();
    let acceptor = tokio_rustls::TlsAcceptor::from(served);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a loopback port");
    let address = listener.local_addr().expect("an address");
    let accepting = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            drop(acceptor.accept(stream).await);
        }
    });
    let mut roots = RootCertStore::empty();
    roots
        .add(generated.cert.der().clone())
        .expect("the root is taken");
    let roots = Arc::new(roots);
    for (groups, want) in [
        (hybrid(), NamedGroup::X25519MLKEM768),
        (classical(), NamedGroup::X25519),
    ] {
        let agreed = kx_probe(address, localhost(), Arc::clone(&roots), groups).await;
        assert_eq!(want, agreed.expect("the handshake completes"));
    }
    accepting.abort();
}

#[test]
fn a_dropped_peer_stops_listening() {
    let peer = KxPeer::start(hybrid()).expect("the peer starts");
    let address = peer.address();
    drop(peer);
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::net::TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_ok() {
        assert!(Instant::now() < deadline, "the listener still accepts");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_connection_that_sends_no_client_hello_is_recorded_as_failed() {
    use std::io::Write as _;
    let peer = KxPeer::start(hybrid()).expect("the peer starts");
    let mut stream = std::net::TcpStream::connect(peer.address()).expect("the peer answers");
    stream
        .write_all(b"GET / HTTP/1.1\r\n\r\n")
        .expect("the bytes are sent");
    stream
        .shutdown(std::net::Shutdown::Write)
        .expect("the write side closes");
    let seen = peer.handshake(0).expect("the connection is recorded");
    assert_eq!(Ok(Vec::new()), peer.offered(0));
    assert_eq!(None, seen.group, "{seen:?}");
    assert!(!seen.completed, "{seen:?}");
}
