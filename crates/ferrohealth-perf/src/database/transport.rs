// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! How the tool reaches a database: in the clear to a loopback host or a
//! Unix socket, and over verified TLS to a host on the network.
//!
//! `ferrohealth_config::libpq::judge_transport` judges the URL under the
//! production profile with no escape hatch, so a host on the network is
//! reached only with `sslmode=verify-full`. That mode is spoken over rustls
//! with the family provider and TLS 1.3 alone, the chain verified against
//! the roots of `sslrootcert` and the certificate against the host. A local
//! URL goes to `tokio-postgres` as written.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ferrohealth_config::libpq::{Profile, Transport, TransportError, judge_transport};
use ferrohealth_config::tls::TlsVersion;
use ferrohealth_secret::secret_url::SecretUrl;
use ferrohealth_server::tls::{protocol_versions, provider};
use percent_encoding::percent_decode_str;
use rustls::client::WebPkiServerVerifier;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use rustls::{ClientConfig, ConfigBuilder, RootCertStore, WantsVerifier};
use tokio_postgres::config::SslMode;
use tokio_postgres_rustls::MakeRustlsConnect;

use super::DatabaseError;

/// The name the transport rule gives the URL in a refusal.
const KEY: &str = "the database URL";

/// The URI scheme designators libpq reads.
const SCHEMES: [&str; 2] = ["postgresql://", "postgres://"];

/// The ALPN protocol PostgreSQL names for its connections.
// NOTE: PostgreSQL 18 documentation, section 54.2.10; "postgresql" is the protocol's ALPN id, which direct SSL must send.
const ALPN: &[u8] = b"postgresql";

/// How one database is reached.
pub(super) enum Reach {
    /// A loopback host or a Unix socket, connected to as the URL is written.
    Local,
    /// A host reached over verified TLS, with the URL's libpq TLS parameters
    /// taken out of the client configuration.
    Verified {
        /// The client configuration, TLS required.
        config: Box<tokio_postgres::Config>,
        /// The TLS connector.
        tls: MakeRustlsConnect,
    },
}

/// Judges `url` and builds the way to reach it.
///
/// # Errors
///
/// [`DatabaseError::Transport`] when the transport rule refuses the URL,
/// [`DatabaseError::KeywordForm`] for `verify-full` in a keyword/value
/// string, [`DatabaseError::Connect`] when `tokio-postgres` does not read
/// the URL, and the errors of [`client_config`].
pub(super) fn reach(url: &SecretUrl) -> Result<Reach, DatabaseError> {
    let verdict =
        judge_transport(KEY, url, Profile::Production, false).map_err(DatabaseError::Transport)?;
    match verdict {
        Transport::Local => Ok(Reach::Local),
        Transport::Verified => verified(url),
        // NOTE: no specification governs this: our own design; the production
        // profile with no escape hatch gives neither, and either is refused.
        Transport::Accepted { mode, .. } => Err(unverified(mode)),
        Transport::Unjudged => Err(unverified(None)),
    }
}

fn unverified(mode: Option<ferrohealth_config::libpq::SslMode>) -> DatabaseError {
    DatabaseError::Transport(TransportError::Unverified {
        key: KEY.to_owned(),
        mode,
    })
}

/// The client configuration and the TLS connector of a `verify-full` URL.
fn verified(url: &SecretUrl) -> Result<Reach, DatabaseError> {
    let parts = Split::of(url.expose())?;
    let mut config: tokio_postgres::Config =
        parts
            .rest
            .parse()
            .map_err(|source| DatabaseError::Connect {
                url: url.redacted(),
                source,
            })?;
    config.ssl_mode(SslMode::Require);
    let tls = client_config(&parts.roots)?;
    Ok(Reach::Verified {
        config: Box::new(config),
        tls: MakeRustlsConnect::new(tls),
    })
}

/// Where the trust roots of a `verify-full` connection come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Roots {
    /// `sslrootcert=system`: the platform's verifier.
    System,
    /// A PEM file of CA certificates, the only roots trusted.
    File(PathBuf),
    /// No `sslrootcert`: libpq's default file under the home directory.
    Default,
}

impl Roots {
    /// The file libpq reads when the URL names none.
    fn default_file() -> Result<PathBuf, DatabaseError> {
        // NOTE: PostgreSQL 18 documentation, section 32.1.2, sslrootcert; the default is ~/.postgresql/root.crt.
        std::env::home_dir()
            .map(|home| home.join(".postgresql").join("root.crt"))
            .ok_or(DatabaseError::Home)
    }
}

/// A `verify-full` URL with its libpq TLS parameters taken out: the rest,
/// which `tokio-postgres` reads, and the roots `sslrootcert` names.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Split {
    rest: String,
    roots: Roots,
}

impl Split {
    /// Takes `sslmode`, `ssl` and `sslrootcert` out of the query of the URI
    /// `text`; a later `sslrootcert` replaces an earlier one, as libpq reads
    /// it. Every other parameter stays for `tokio-postgres` to read or
    /// refuse.
    pub(super) fn of(text: &str) -> Result<Self, DatabaseError> {
        if !SCHEMES.iter().any(|scheme| text.starts_with(scheme)) {
            return Err(DatabaseError::KeywordForm);
        }
        let text = text.split_once('#').map_or(text, |(before, _)| before);
        let Some((address, query)) = text.split_once('?') else {
            return Ok(Self {
                rest: text.to_owned(),
                roots: Roots::Default,
            });
        };
        let mut roots = Roots::Default;
        let mut kept = Vec::new();
        for pair in query.split('&').filter(|pair| !pair.is_empty()) {
            let (keyword, value) = pair.split_once('=').unwrap_or((pair, ""));
            match decode(keyword)?.as_str() {
                "sslmode" | "ssl" => {}
                "sslrootcert" => {
                    roots = match decode(value)?.as_str() {
                        "system" => Roots::System,
                        path => Roots::File(PathBuf::from(path)),
                    };
                }
                _ => kept.push(pair),
            }
        }
        let rest = if kept.is_empty() {
            address.to_owned()
        } else {
            format!("{address}?{}", kept.join("&"))
        };
        Ok(Self { rest, roots })
    }
}

fn decode(text: &str) -> Result<String, DatabaseError> {
    percent_decode_str(text)
        .decode_utf8()
        .map(std::borrow::Cow::into_owned)
        .map_err(|_not_utf8| {
            DatabaseError::Transport(TransportError::Unreadable {
                key: KEY.to_owned(),
                reason: "a percent-encoded part that is not UTF-8",
            })
        })
}

/// The TLS configuration of a `verify-full` connection: the family
/// provider, TLS 1.3 alone, PostgreSQL's ALPN, and the verifier `roots`
/// names.
///
/// # Errors
///
/// [`DatabaseError::Home`] when no home directory holds the default file,
/// the errors of the roots file, [`DatabaseError::Verifier`] when the
/// verifier cannot be built over them, and [`DatabaseError::Tls`] when
/// the provider does not speak TLS 1.3 or the platform verifier cannot be
/// built.
pub(super) fn client_config(roots: &Roots) -> Result<ClientConfig, DatabaseError> {
    let provider = provider();
    let builder = ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_protocol_versions(protocol_versions(TlsVersion::Tls13))
        .map_err(DatabaseError::Tls)?;
    let mut config = match roots {
        Roots::System => {
            let verifier =
                rustls_platform_verifier::Verifier::new(provider).map_err(DatabaseError::Tls)?;
            builder
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(verifier))
                .with_no_client_auth()
        }
        Roots::File(path) => webpki(builder, path, provider)?,
        Roots::Default => webpki(builder, &Roots::default_file()?, provider)?,
    };
    config.alpn_protocols = vec![ALPN.to_vec()];
    Ok(config)
}

/// The configuration that trusts only the CA certificates in the PEM file
/// `path`, checking the host name as well as the chain.
fn webpki(
    builder: ConfigBuilder<ClientConfig, WantsVerifier>,
    path: &Path,
    provider: Arc<CryptoProvider>,
) -> Result<ClientConfig, DatabaseError> {
    let roots = Arc::new(roots_of(path)?);
    let verifier = WebPkiServerVerifier::builder_with_provider(roots, provider)
        .build()
        .map_err(DatabaseError::Verifier)?;
    Ok(builder.with_webpki_verifier(verifier).with_no_client_auth())
}

/// The trust anchors of the PEM file `path`.
fn roots_of(path: &Path) -> Result<RootCertStore, DatabaseError> {
    let pem = |source| DatabaseError::Pem {
        path: path.to_owned(),
        source,
    };
    let mut roots = RootCertStore::empty();
    for certificate in CertificateDer::pem_file_iter(path).map_err(pem)? {
        roots
            .add(certificate.map_err(pem)?)
            .map_err(|source| DatabaseError::Anchor {
                path: path.to_owned(),
                source,
            })?;
    }
    if roots.is_empty() {
        return Err(DatabaseError::NoCertificate(path.to_owned()));
    }
    Ok(roots)
}

#[cfg(test)]
mod tests;
