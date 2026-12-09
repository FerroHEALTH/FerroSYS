// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

use std::path::PathBuf;
use std::sync::Arc;

use ferrohealth_config::libpq::{SslMode, TransportError};
use ferrohealth_secret::secret_url::SecretUrl;
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::{ProtocolVersion, ServerConfig};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::{TlsAcceptor, TlsConnector};

use super::{Reach, Roots, Split, client_config, reach};
use crate::database::DatabaseError;

fn split(text: &str) -> Split {
    Split::of(text).unwrap()
}

#[test]
fn a_network_host_short_of_verify_full_is_refused() {
    for (url, mode) in [
        ("postgres://app@db.example.org/records", None),
        (
            "postgres://app@db.example.org/records?sslmode=require",
            Some(SslMode::Require),
        ),
        (
            "postgres://app@db.example.org/records?sslmode=verify-ca&sslrootcert=/ca.pem",
            Some(SslMode::VerifyCa),
        ),
        (
            "host=db.example.org sslmode=disable",
            Some(SslMode::Disable),
        ),
    ] {
        let refused = reach(&SecretUrl::new(url));
        assert!(
            matches!(
                &refused,
                Err(DatabaseError::Transport(TransportError::NotVerifyFull { mode: m, .. })) if *m == mode
            ),
            "{url}"
        );
    }
}

#[test]
fn loopback_hosts_and_sockets_short_of_verify_full_are_refused() {
    for (url, mode) in [
        (
            "postgres://postgres@127.0.0.1:5432/postgres?sslmode=disable",
            Some(SslMode::Disable),
        ),
        ("postgres://postgres@localhost/postgres", None),
        (
            "postgres://postgres@[::1]:5432/postgres?sslmode=prefer",
            Some(SslMode::Prefer),
        ),
        (
            "postgres://postgres@localhost/postgres?sslmode=require",
            Some(SslMode::Require),
        ),
        ("postgresql://postgres@%2Frun%2Fpostgresql/postgres", None),
        (
            "host=/run/postgresql dbname=postgres sslmode=verify-ca",
            Some(SslMode::VerifyCa),
        ),
    ] {
        let refused = reach(&SecretUrl::new(url));
        assert!(
            matches!(
                &refused,
                Err(DatabaseError::Transport(TransportError::NotVerifyFull { mode: m, .. })) if *m == mode
            ),
            "{url}"
        );
    }
}

#[test]
fn a_loopback_host_with_verify_full_is_reached_over_required_tls() {
    let files = Files::new();
    let url = SecretUrl::new(format!(
        "postgres://postgres@localhost:5432/postgres?sslmode=verify-full&sslrootcert={}",
        files.path("ca.pem").display()
    ));
    let Ok(Reach { config, .. }) = reach(&url) else {
        panic!("a verify-full URL to a loopback host is reached over TLS");
    };
    assert_eq!(
        tokio_postgres::config::SslMode::Require,
        config.get_ssl_mode()
    );
}

#[test]
fn verify_full_in_a_keyword_value_string_asks_for_a_url() {
    let url = SecretUrl::new("host=db.example.org sslmode=verify-full sslrootcert=/ca.pem");
    assert!(matches!(reach(&url), Err(DatabaseError::KeywordForm)));
}

#[test]
fn an_unreadable_url_is_refused_before_any_connection() {
    let url = SecretUrl::new("postgres://db.example.org/records?sslmode=verify-everything");
    assert!(matches!(
        reach(&url),
        Err(DatabaseError::Transport(TransportError::Unreadable { .. }))
    ));
}

#[test]
fn the_tls_parameters_are_taken_out_and_the_rest_kept() {
    let parts = split(
        "postgres://app:pw@db.example.org:5433/records?application_name=perf&sslmode=verify-full&sslrootcert=%2Fetc%2Fpg%2Fca.pem&connect_timeout=5#ignored",
    );
    assert_eq!(
        "postgres://app:pw@db.example.org:5433/records?application_name=perf&connect_timeout=5",
        parts.rest
    );
    assert_eq!(Roots::File(PathBuf::from("/etc/pg/ca.pem")), parts.roots);
}

#[test]
fn a_later_sslrootcert_replaces_an_earlier_one() {
    let parts =
        split("postgres://db/x?sslrootcert=/a.pem&ssl=true&sslrootcert=system&sslmode=verify-full");
    assert_eq!("postgres://db/x", parts.rest);
    assert_eq!(Roots::System, parts.roots);
}

#[test]
fn without_sslrootcert_libpq_s_default_file_is_read() {
    let parts = split("postgresql://db/x?sslmode=verify-full");
    assert_eq!(Roots::Default, parts.roots);
}

#[test]
fn a_verify_full_url_is_reached_over_required_tls() {
    let files = Files::new();
    let url = SecretUrl::new(format!(
        "postgres://app@db.example.org/records?sslmode=verify-full&sslrootcert={}",
        files.path("ca.pem").display()
    ));
    let Ok(Reach { config, .. }) = reach(&url) else {
        panic!("a verify-full URL is reached over TLS");
    };
    assert_eq!(
        tokio_postgres::config::SslMode::Require,
        config.get_ssl_mode()
    );
    assert_eq!(Some("records"), config.get_dbname());
}

#[test]
fn a_roots_file_without_a_certificate_is_refused() {
    let files = Files::new();
    let empty = files.write("empty.pem", "not a certificate\n");
    assert!(matches!(
        client_config(&Roots::File(empty)),
        Err(DatabaseError::NoCertificate(_))
    ));
    let missing = files.path("missing.pem");
    assert!(matches!(
        client_config(&Roots::File(missing)),
        Err(DatabaseError::Pem { .. })
    ));
}

#[tokio::test]
async fn the_server_is_verified_over_tls_1_3_with_postgresql_alpn() {
    let files = Files::new();
    let roots = Roots::File(files.path("ca.pem"));
    let (version, alpn) = handshake(&files, &roots, "localhost", ServerVersions::Any)
        .await
        .unwrap();
    assert_eq!(Some(ProtocolVersion::TLSv1_3), version);
    assert_eq!(Some(b"postgresql".to_vec()), alpn);
}

#[tokio::test]
async fn a_certificate_for_another_host_is_refused() {
    let files = Files::new();
    let roots = Roots::File(files.path("ca.pem"));
    let refused = handshake(&files, &roots, "db.example.org", ServerVersions::Any).await;
    assert!(refused.is_err());
}

#[tokio::test]
async fn a_certificate_of_another_ca_is_refused() {
    let files = Files::new();
    let other = Files::new();
    let roots = Roots::File(other.path("ca.pem"));
    let refused = handshake(&files, &roots, "localhost", ServerVersions::Any).await;
    assert!(refused.is_err());
}

#[tokio::test]
async fn a_server_that_speaks_only_tls_1_2_is_refused() {
    let files = Files::new();
    let roots = Roots::File(files.path("ca.pem"));
    let refused = handshake(&files, &roots, "localhost", ServerVersions::Tls12).await;
    assert!(refused.is_err());
}

enum ServerVersions {
    Any,
    Tls12,
}

/// Connects the client configuration of `roots` to a server presenting the
/// `localhost` certificate of `files`, verified as `name`, and returns the
/// version and the ALPN protocol it negotiated.
async fn handshake(
    files: &Files,
    roots: &Roots,
    name: &str,
    versions: ServerVersions,
) -> std::io::Result<(Option<ProtocolVersion>, Option<Vec<u8>>)> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = ServerConfig::builder_with_provider(provider);
    let builder = match versions {
        ServerVersions::Any => builder.with_protocol_versions(rustls::ALL_VERSIONS),
        ServerVersions::Tls12 => builder.with_protocol_versions(&[&rustls::version::TLS12]),
    }
    .unwrap();
    let chain = CertificateDer::pem_file_iter(files.path("server.pem"))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let key = PrivateKeyDer::from_pem_file(files.path("server.key")).unwrap();
    let mut server = builder
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .unwrap();
    server.alpn_protocols = vec![b"postgresql".to_vec()];
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(server));
    let accepted = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        drop(acceptor.accept(stream).await);
    });
    let connector = TlsConnector::from(Arc::new(client_config(roots).unwrap()));
    let stream = TcpStream::connect(address).await.unwrap();
    let name = ServerName::try_from(name.to_owned()).unwrap();
    let outcome = connector.connect(name, stream).await.map(|tls| {
        let (_, connection) = tls.get_ref();
        (
            connection.protocol_version(),
            connection.alpn_protocol().map(<[u8]>::to_vec),
        )
    });
    accepted.await.unwrap();
    outcome
}

/// A CA and a `localhost` server certificate it signed, in a directory of
/// their own.
struct Files {
    dir: tempfile::TempDir,
}

impl Files {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let ca_key = KeyPair::generate().unwrap();
        let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let ca = ca_params.self_signed(&ca_key).unwrap();
        let issuer = Issuer::new(ca_params, ca_key);
        let server_key = KeyPair::generate().unwrap();
        let server = CertificateParams::new(vec!["localhost".to_owned()])
            .unwrap()
            .signed_by(&server_key, &issuer)
            .unwrap();
        let files = Self { dir };
        files.write("ca.pem", &ca.pem());
        files.write("server.pem", &server.pem());
        files.write("server.key", &server_key.serialize_pem());
        files
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.path(name);
        std::fs::write(&path, text).unwrap();
        path
    }
}
