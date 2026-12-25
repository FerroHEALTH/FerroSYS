// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The tests of the listener's TLS: the files it reads, the reload, the
//! client authentication and the healthcheck pin.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::routing::get;
use ferrohealth_health::lifecycle::Lifecycle;
use ferrohealth_health::registry::Registry;
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, NamedGroup, ServerConfig, ServerConnection};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

use super::{HealthcheckTls, PeerCertificates, ReloadableTls, TlsError, TlsKeys, provider};
use crate::health::Health;
use crate::healthcheck::{Get, GetError, Outcome, check_tls, check_url};
use crate::section::{ClientAuth, ServerSection, TlsSection};
use crate::stack::{StackPolicy, app};

/// The files of one test: a server certificate, a client CA and a client
/// identity signed by it.
struct Files {
    dir: tempfile::TempDir,
}

impl Files {
    fn new() -> Self {
        Self::of(&rcgen::PKCS_ECDSA_P256_SHA256)
    }

    /// The files of one test, every key of them an `algorithm` key.
    fn of(algorithm: &'static rcgen::SignatureAlgorithm) -> Self {
        let dir = tempfile::tempdir().expect("a directory");
        let server_key = KeyPair::generate_for(algorithm).expect("a server key");
        let server = CertificateParams::new(vec!["localhost".to_owned()])
            .expect("server parameters")
            .self_signed(&server_key)
            .expect("a server certificate");
        write(dir.path(), "server.pem", &server.pem());
        write(dir.path(), "server.key", &server_key.serialize_pem());
        let ca_key = KeyPair::generate_for(algorithm).expect("a CA key");
        let mut ca_params = CertificateParams::new(Vec::<String>::new()).expect("CA parameters");
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let ca = ca_params.self_signed(&ca_key).expect("a CA certificate");
        write(dir.path(), "ca.pem", &ca.pem());
        let issuer = Issuer::new(ca_params, ca_key);
        let client_key = KeyPair::generate_for(algorithm).expect("a client key");
        let client = CertificateParams::new(vec!["client.example".to_owned()])
            .expect("client parameters")
            .signed_by(&client_key, &issuer)
            .expect("a client certificate");
        write(
            dir.path(),
            "client.pem",
            &format!("{}{}", client.pem(), client_key.serialize_pem()),
        );
        Self { dir }
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.dir.path().join(name)
    }

    fn section(&self, client_auth: ClientAuth, identity: bool) -> TlsSection {
        TlsSection {
            client_auth,
            client_ca_file: (client_auth != ClientAuth::None).then(|| self.path("ca.pem")),
            healthcheck_identity_file: identity.then(|| self.path("client.pem")),
            ..TlsSection::new(self.path("server.pem"), self.path("server.key"))
        }
    }
}

fn write(dir: &Path, name: &str, text: &str) {
    std::fs::write(dir.join(name), text).expect("the file is written");
}

/// Serves a `/peer` route that answers how many client certificates it
/// saw, over `section`'s TLS, until the test ends.
async fn start(section: &TlsSection) -> SocketAddr {
    let tls = Arc::new(ReloadableTls::new(section).expect("the files read"));
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let address = listener.local_addr().expect("the address");
    let lifecycle = Lifecycle::default();
    let product = Router::new().route(
        "/peer",
        get(
            |peers: Option<axum::Extension<PeerCertificates>>,
             client: Option<axum::Extension<crate::client_address::ClientAddress>>| async move {
                let seen = peers.map_or(0, |axum::Extension(peers)| peers.0.len());
                match client {
                    Some(axum::Extension(client)) if client.0.is_loopback() => seen.to_string(),
                    _ => "the connection's address did not reach the handler".to_owned(),
                }
            },
        ),
    );
    let app = app(
        product,
        Health::new(Registry::default(), lifecycle.clone()),
        &ServerSection::default(),
        StackPolicy::default(),
    );
    tokio::spawn(crate::serve::serve_tls(
        listener,
        app,
        tls,
        lifecycle,
        std::future::pending::<()>(),
        Duration::ZERO,
        Duration::from_secs(1),
    ));
    address
}

/// The body of `GET /peer` over `tls`, or `None` when no answer came: how
/// many client certificates the handler saw, which it answers only when
/// the connection's client address reached it too.
async fn peer(address: SocketAddr, tls: &HealthcheckTls) -> Option<String> {
    let stream = tokio::net::TcpStream::connect(address).await.ok()?;
    let name = ServerName::IpAddress(address.ip().into());
    let mut stream = tokio_rustls::TlsConnector::from(tls.config())
        .connect(name, stream)
        .await
        .ok()?;
    stream
        .write_all(b"GET /peer HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n")
        .await
        .ok()?;
    let mut answer = Vec::new();
    let _read = stream.read_to_end(&mut answer).await;
    let answer = String::from_utf8(answer).ok()?;
    answer
        .starts_with("HTTP/1.1 200")
        .then(|| answer.rsplit("\r\n").next().unwrap_or_default().to_owned())
}

#[tokio::test]
async fn a_required_client_certificate_is_verified_and_reaches_the_handler() {
    let files = Files::new();
    let address = start(&files.section(ClientAuth::Required, false)).await;
    let with = HealthcheckTls::read_of(&files.section(ClientAuth::Required, true), TlsKeys::SERVER)
        .expect("the identity reads");
    let without =
        HealthcheckTls::read_of(&files.section(ClientAuth::Required, false), TlsKeys::SERVER)
            .expect("the pin reads");
    assert_eq!(
        Some("1".to_owned()),
        peer(address, &with).await,
        "the chain reaches the handler"
    );
    assert_eq!(
        None,
        peer(address, &without).await,
        "no certificate, no answer"
    );
    assert_eq!(
        Outcome::Healthy,
        check_tls(address, "", Duration::from_secs(5), &with).await
    );
}

// NOTE: RFC 9881 §3 and §4 define ML-DSA certificates; rustls signs and verifies them in
// TLS 1.3 under the ML-DSA signature schemes of draft-ietf-tls-mldsa.
#[tokio::test]
async fn ml_dsa_certificates_authenticate_the_listener_and_the_client() {
    for algorithm in [
        &rcgen::PKCS_ML_DSA_44,
        &rcgen::PKCS_ML_DSA_65,
        &rcgen::PKCS_ML_DSA_87,
    ] {
        let files = Files::of(algorithm);
        let address = start(&files.section(ClientAuth::Required, false)).await;
        let with =
            HealthcheckTls::read_of(&files.section(ClientAuth::Required, true), TlsKeys::SERVER)
                .expect("the identity reads");
        assert_eq!(
            Some("1".to_owned()),
            peer(address, &with).await,
            "{algorithm:?}: both ML-DSA certificates verify"
        );
    }
}

#[tokio::test]
async fn an_optional_client_certificate_is_taken_when_presented() {
    let files = Files::new();
    let address = start(&files.section(ClientAuth::Optional, false)).await;
    let with = HealthcheckTls::read_of(&files.section(ClientAuth::Optional, true), TlsKeys::SERVER)
        .expect("the identity reads");
    let without =
        HealthcheckTls::read_of(&files.section(ClientAuth::Optional, false), TlsKeys::SERVER)
            .expect("the pin reads");
    assert_eq!(Some("1".to_owned()), peer(address, &with).await);
    assert_eq!(Some("0".to_owned()), peer(address, &without).await);
}

#[tokio::test]
async fn without_client_auth_no_certificate_is_asked() {
    let files = Files::new();
    let address = start(&files.section(ClientAuth::None, false)).await;
    let pin = HealthcheckTls::read_of(&files.section(ClientAuth::None, false), TlsKeys::SERVER)
        .expect("the pin reads");
    assert_eq!(Some("0".to_owned()), peer(address, &pin).await);
    let url = format!("https://127.0.0.1:{}/health/readiness", address.port());
    assert_eq!(
        Outcome::Healthy,
        check_url(&url, Duration::from_secs(5), Some(&pin)).await
    );
    assert!(
        matches!(
            check_url(&url, Duration::from_secs(5), None).await,
            Outcome::Failed(_)
        ),
        "https needs the pin"
    );
}

#[tokio::test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
async fn a_get_over_the_pinned_tls_reads_the_status_and_the_body() {
    let files = Files::new();
    let address = start(&files.section(ClientAuth::Required, false)).await;
    let with = HealthcheckTls::read_of(&files.section(ClientAuth::Required, true), TlsKeys::SERVER)
        .expect("the identity reads");
    let answer = Get::new(address, "/peer", Duration::from_secs(5), 64)
        .with_tls(with.clone())
        .send()
        .await
        .expect("an answer");
    assert_eq!(http::StatusCode::OK, answer.status());
    assert_eq!(b"1", answer.body(), "the identity reached the handler");
    let readiness = Get::new(address, "/health/readiness", Duration::from_secs(5), 65_536)
        .with_tls(with)
        .send()
        .await
        .expect("an answer");
    assert_eq!(http::StatusCode::OK, readiness.status());
    assert!(
        serde_json::from_slice::<serde_json::Value>(readiness.body()).is_ok(),
        "the readiness document is read whole"
    );
}

#[tokio::test]
async fn a_get_over_the_pinned_tls_refuses_a_listener_with_another_certificate() {
    let served = Files::new();
    let address = start(&served.section(ClientAuth::None, false)).await;
    let other = Files::new();
    let pin = HealthcheckTls::read_of(&other.section(ClientAuth::None, false), TlsKeys::SERVER)
        .expect("the pin reads");
    let error = Get::new(address, "/peer", Duration::from_secs(5), 64)
        .with_tls(pin.clone())
        .send()
        .await
        .expect_err("the listener presents a certificate the pin does not hold");
    assert!(matches!(error, GetError::Handshake(_)), "{error:?}");
    assert!(
        matches!(
            check_tls(address, "", Duration::from_secs(5), &pin).await,
            Outcome::Failed(reason) if reason.starts_with("the TLS handshake failed")
        ),
        "the check refuses it too"
    );
}

#[tokio::test]
async fn a_get_over_the_pinned_tls_refuses_a_body_past_its_bound() {
    let files = Files::new();
    let address = start(&files.section(ClientAuth::None, false)).await;
    let pin = HealthcheckTls::read_of(&files.section(ClientAuth::None, false), TlsKeys::SERVER)
        .expect("the pin reads");
    let error = Get::new(address, "/health/readiness", Duration::from_secs(5), 4)
        .with_tls(pin.clone())
        .send()
        .await
        .expect_err("the readiness document is longer than four bytes");
    assert!(
        matches!(
            error,
            GetError::TooLong {
                status: http::StatusCode::OK,
                limit: 4
            }
        ),
        "{error:?}"
    );
    assert_eq!(
        Outcome::Healthy,
        check_tls(address, "", Duration::from_secs(5), &pin).await,
        "the check reads no body, so no bound refuses it"
    );
}

#[tokio::test]
async fn a_get_over_the_pinned_tls_gives_up_at_its_timeout() {
    let files = Files::new();
    let pin = HealthcheckTls::read_of(&files.section(ClientAuth::None, false), TlsKeys::SERVER)
        .expect("the pin reads");
    let silent = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let address = silent.local_addr().expect("the address");
    let held = tokio::spawn(async move {
        let (stream, _peer) = silent.accept().await.expect("a connection");
        std::future::pending::<()>().await;
        drop(stream);
    });
    let timeout = Duration::from_millis(300);
    let started = std::time::Instant::now();
    let error = Get::new(address, "/peer", timeout, 64)
        .with_tls(pin.clone())
        .send()
        .await
        .expect_err("the listener never answers the handshake");
    assert!(
        matches!(error, GetError::Timeout(t) if t == timeout),
        "{error:?}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "it gave up in time"
    );
    assert_eq!(
        Outcome::Timeout,
        check_tls(address, "", timeout, &pin).await
    );
    held.abort();
}

#[test]
fn the_minimum_version_decides_whether_tls_1_2_is_spoken() {
    let versions = |minimum| -> Vec<rustls::ProtocolVersion> {
        super::protocol_versions(minimum)
            .iter()
            .map(|supported| supported.version)
            .collect()
    };
    assert_eq!(
        vec![
            rustls::ProtocolVersion::TLSv1_3,
            rustls::ProtocolVersion::TLSv1_2
        ],
        versions(ferrohealth_config::tls::TlsVersion::Tls12)
    );
    assert_eq!(
        vec![rustls::ProtocolVersion::TLSv1_3],
        versions(ferrohealth_config::tls::TlsVersion::Tls13)
    );
    let files = Files::new();
    let strict = TlsSection {
        min_version: ferrohealth_config::tls::TlsVersion::Tls13,
        ..files.section(ClientAuth::None, false)
    };
    assert!(
        super::server_config_of(&strict, TlsKeys::SERVER).is_ok(),
        "a 1.3-only listener builds"
    );
}

#[test]
fn a_reload_installs_valid_files_and_keeps_the_running_ones_otherwise() {
    let files = Files::new();
    let tls = ReloadableTls::new(&files.section(ClientAuth::None, false)).expect("the files read");
    let before = tls.current();
    let fresh =
        rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).expect("a certificate");
    write(files.dir.path(), "server.pem", &fresh.cert.pem());
    write(
        files.dir.path(),
        "server.key",
        &fresh.signing_key.serialize_pem(),
    );
    tls.reload().expect("valid files reload");
    assert!(
        !Arc::ptr_eq(&before, &tls.current()),
        "the next handshake takes the new files"
    );
    let installed = tls.current();
    write(files.dir.path(), "server.key", "no key here");
    assert!(
        matches!(tls.reload(), Err(TlsError::Pem { .. })),
        "a key that does not read is refused"
    );
    assert!(
        Arc::ptr_eq(&installed, &tls.current()),
        "the running configuration stays"
    );
}

#[test]
fn tls12_offers_only_the_rfc_9325_suites() {
    use rustls::CipherSuite;
    let suites: Vec<CipherSuite> = provider()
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
        suites
    );
    assert!(
        provider()
            .cipher_suites
            .iter()
            .any(|suite| suite.tls13().is_some()),
        "TLS 1.3 stays"
    );
}

#[test]
fn client_auth_without_a_ca_is_refused_at_load() {
    let error = toml::from_str::<TlsSection>(
        "certificate_file = \"a\"\nkey_file = \"b\"\nclient_auth = \"required\"\n",
    )
    .expect_err("a required client certificate needs a CA");
    assert!(error.message().contains("client_ca_file"), "{error}");
    let section: TlsSection = toml::from_str("certificate_file = \"a\"\nkey_file = \"b\"\n")
        .expect("the plain table loads");
    assert_eq!(TlsSection::new("a".into(), "b".into()), section);
}

#[test]
fn a_ca_under_no_client_auth_is_refused_at_load() {
    for table in [
        "certificate_file = \"a\"\nkey_file = \"b\"\nclient_ca_file = \"ca.pem\"\n",
        "certificate_file = \"a\"\nkey_file = \"b\"\nclient_auth = \"none\"\nclient_ca_file = \"ca.pem\"\n",
    ] {
        let error = toml::from_str::<TlsSection>(table)
            .expect_err("a CA under client_auth none would ask no certificate");
        let message = error.message();
        assert!(message.contains("client_ca_file"), "{error}");
        assert!(
            message.contains("required") && message.contains("optional"),
            "the refusal says what to set: {error}"
        );
    }
}

#[test]
fn a_section_built_in_code_with_a_ca_under_no_client_auth_is_refused() {
    let files = Files::new();
    let section = TlsSection {
        client_ca_file: Some(files.path("ca.pem")),
        ..files.section(ClientAuth::None, false)
    };
    assert!(matches!(
        super::server_config_of(&section, TlsKeys::SERVER),
        Err(TlsError::ClientAuth(
            crate::section::ClientAuthError::UnusedClientCa
        ))
    ));
    let section = TlsSection {
        client_ca_file: None,
        ..files.section(ClientAuth::Required, false)
    };
    assert!(matches!(
        super::server_config_of(&section, TlsKeys::SERVER),
        Err(TlsError::ClientAuth(
            crate::section::ClientAuthError::NoClientCa(_)
        ))
    ));
}

/// The provider of a peer that offers only `groups`.
fn offering(groups: Vec<&'static dyn rustls::crypto::SupportedKxGroup>) -> Arc<CryptoProvider> {
    Arc::new(CryptoProvider {
        kx_groups: groups,
        ..rustls::crypto::aws_lc_rs::default_provider()
    })
}

/// A client that accepts exactly the leaf of `files`, over `provider`.
fn pinned_client(files: &Files, provider: Arc<CryptoProvider>) -> Arc<ClientConfig> {
    let leaf = super::chain("leaf", &files.path("server.pem"))
        .expect("the leaf reads")
        .remove(0);
    let pinned = super::Pinned {
        leaf,
        algorithms: provider.signature_verification_algorithms,
    };
    Arc::new(
        ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("the versions")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(pinned))
            .with_no_client_auth(),
    )
}

/// The group each side of an in-memory handshake between `client` and
/// `server` agreed on.
fn negotiated(client: Arc<ClientConfig>, server: Arc<ServerConfig>) -> (NamedGroup, NamedGroup) {
    let name = ServerName::try_from("localhost").expect("a name");
    let mut client = ClientConnection::new(client, name).expect("the client starts");
    let mut server = ServerConnection::new(server).expect("the server starts");
    let mut flights = 0;
    while client.is_handshaking() || server.is_handshaking() {
        flights += 1;
        assert!(flights < 10, "the handshake ends");
        let mut wire = Vec::new();
        client.write_tls(&mut wire).expect("the client writes");
        let mut unread = wire.as_slice();
        while !unread.is_empty() {
            server.read_tls(&mut unread).expect("the server reads");
            server.process_new_packets().expect("the server accepts");
        }
        wire.clear();
        server.write_tls(&mut wire).expect("the server writes");
        let mut unread = wire.as_slice();
        while !unread.is_empty() {
            client.read_tls(&mut unread).expect("the client reads");
            client.process_new_packets().expect("the client accepts");
        }
    }
    let group = |found: Option<&'static dyn rustls::crypto::SupportedKxGroup>| {
        found.expect("a group is agreed").name()
    };
    (
        group(client.negotiated_key_exchange_group()),
        group(server.negotiated_key_exchange_group()),
    )
}

#[test]
fn the_provider_offers_the_hybrid_group_first() {
    let groups: Vec<NamedGroup> = provider()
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
}

#[test]
fn the_listener_and_its_healthcheck_agree_on_x25519mlkem768() {
    let files = Files::new();
    let section = files.section(ClientAuth::None, false);
    let server = super::server_config_of(&section, TlsKeys::SERVER).expect("the files read");
    let client = HealthcheckTls::read_of(&section, TlsKeys::SERVER)
        .expect("the leaf reads")
        .config();
    assert_eq!(
        (NamedGroup::X25519MLKEM768, NamedGroup::X25519MLKEM768),
        negotiated(client, server)
    );
}

#[test]
fn a_classical_only_client_still_connects_to_the_listener() {
    let files = Files::new();
    let server = super::server_config_of(&files.section(ClientAuth::None, false), TlsKeys::SERVER)
        .expect("the files read");
    for (offered, agreed) in [
        (
            rustls::crypto::aws_lc_rs::kx_group::X25519,
            NamedGroup::X25519,
        ),
        (
            rustls::crypto::aws_lc_rs::kx_group::SECP256R1,
            NamedGroup::secp256r1,
        ),
        (
            rustls::crypto::aws_lc_rs::kx_group::SECP384R1,
            NamedGroup::secp384r1,
        ),
    ] {
        let client = pinned_client(&files, offering(vec![offered]));
        assert_eq!((agreed, agreed), negotiated(client, Arc::clone(&server)));
    }
}

// NOTE: rustls 0.23.49 `NamedGroup::rank`; a server picks the group it ranks highest of
// the two lists, P-384 ahead of X25519 and P-256, whatever order the client gives.
#[test]
fn a_classical_client_gets_the_classical_group_rustls_ranks_highest() {
    let files = Files::new();
    let server = super::server_config_of(&files.section(ClientAuth::None, false), TlsKeys::SERVER)
        .expect("the files read");
    let client = pinned_client(
        &files,
        offering(vec![
            rustls::crypto::aws_lc_rs::kx_group::X25519,
            rustls::crypto::aws_lc_rs::kx_group::SECP256R1,
            rustls::crypto::aws_lc_rs::kx_group::SECP384R1,
        ]),
    );
    assert_eq!(
        (NamedGroup::secp384r1, NamedGroup::secp384r1),
        negotiated(client, server)
    );
}

#[test]
fn a_client_of_this_crate_still_connects_to_a_classical_only_server() {
    let files = Files::new();
    let server = Arc::new(
        ServerConfig::builder_with_provider(offering(vec![
            rustls::crypto::aws_lc_rs::kx_group::X25519,
        ]))
        .with_safe_default_protocol_versions()
        .expect("the versions")
        .with_no_client_auth()
        .with_single_cert(
            super::chain("chain", &files.path("server.pem")).expect("the chain reads"),
            super::private_key("key_file", &files.path("server.key")).expect("the key reads"),
        )
        .expect("the server configuration"),
    );
    let client = pinned_client(&files, provider());
    assert_eq!(
        (NamedGroup::X25519, NamedGroup::X25519),
        negotiated(client, server)
    );
}

/// What an in-memory handshake between `client` and `server` agreed on, or
/// the error either side ended it with.
fn agreed_version(
    client: Arc<ClientConfig>,
    server: Arc<ServerConfig>,
) -> Result<rustls::ProtocolVersion, rustls::Error> {
    let name = ServerName::try_from("localhost").expect("a name");
    let mut client = ClientConnection::new(client, name).expect("the client starts");
    let mut server = ServerConnection::new(server).expect("the server starts");
    while client.is_handshaking() || server.is_handshaking() {
        let mut wire = Vec::new();
        client.write_tls(&mut wire).expect("the client writes");
        server
            .read_tls(&mut wire.as_slice())
            .expect("the server reads");
        let processed = server.process_new_packets();
        wire.clear();
        server.write_tls(&mut wire).expect("the server writes");
        client
            .read_tls(&mut wire.as_slice())
            .expect("the client reads");
        client.process_new_packets()?;
        processed?;
    }
    Ok(client.protocol_version().expect("a version"))
}

#[test]
fn the_healthcheck_speaks_the_versions_its_listener_speaks() {
    let files = Files::new();
    let tls12_only = Arc::new(
        ServerConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&rustls::version::TLS12])
            .expect("the versions")
            .with_no_client_auth()
            .with_single_cert(
                super::chain("leaf", &files.path("server.pem")).expect("the chain reads"),
                super::private_key("key", &files.path("server.key")).expect("the key reads"),
            )
            .expect("the identity"),
    );
    let healthcheck = |min_version| {
        let section = TlsSection {
            min_version,
            ..files.section(ClientAuth::None, false)
        };
        HealthcheckTls::read_of(&section, TlsKeys::SERVER)
            .expect("the leaf reads")
            .config()
    };
    let refused = agreed_version(
        healthcheck(ferrohealth_config::tls::TlsVersion::Tls13),
        Arc::clone(&tls12_only),
    );
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(
        Ok(rustls::ProtocolVersion::TLSv1_2),
        agreed_version(
            healthcheck(ferrohealth_config::tls::TlsVersion::Tls12),
            tls12_only
        )
    );
}

#[cfg(feature = "revocation")]
#[test]
fn the_platform_verifier_is_built_once_and_shared() {
    let first = super::platform_verifier(provider()).expect("a verifier");
    let again = super::platform_verifier(provider()).expect("a verifier");
    assert!(Arc::ptr_eq(&first, &again), "the system store is read once");
}

#[tokio::test(start_paused = true)]
async fn a_kept_listener_takes_a_renewed_certificate_at_its_interval() {
    let files = Files::new();
    let mut section = files.section(ClientAuth::Required, false);
    section.reload_interval = Some(ferrohealth_config::units::Duration::from_secs(60));
    let tls = Arc::new(ReloadableTls::new(&section).expect("the files read"));
    let before = tls.current();
    let kept = tokio::spawn(Arc::clone(&tls).keep());
    // The clock is paused, so it moves only while every task waits.
    tokio::time::sleep(Duration::from_secs(59)).await;
    assert!(Arc::ptr_eq(&before, &tls.current()), "the interval is open");
    tokio::time::sleep(Duration::from_secs(2)).await;
    let read = tls.current();
    assert!(!Arc::ptr_eq(&before, &read), "the files were read again");
    write(files.dir.path(), "server.key", "no key here");
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert!(Arc::ptr_eq(&read, &tls.current()), "what ran before stays");
    kept.abort();
}

#[test]
fn a_listener_without_http_offers_no_protocol_before_and_after_a_reload() {
    let files = Files::new();
    let section = files.section(ClientAuth::Required, false);
    let http = ReloadableTls::new(&section).expect("the files read");
    assert_eq!(2, http.current().alpn_protocols.len());
    let other = http.without_http();
    assert_eq!(0, other.current().alpn_protocols.len());
    other.reload().expect("the files read again");
    assert_eq!(0, other.current().alpn_protocols.len());
}
