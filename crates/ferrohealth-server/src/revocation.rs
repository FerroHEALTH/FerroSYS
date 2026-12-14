// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The TLS of an outbound link that checks every certificate the peer
//! presents for revocation before any data is sent.
//!
//! [`RevocationCheck::clear`] opens a TLS connection to the endpoint and
//! sends nothing over it. It reads the chain the peer presents, verified
//! against the trust roots alone, and checks every certificate in it but
//! the root against the sources the certificate names: first the CRLs of
//! its CRL distribution points (RFC 5280 §4.2.1.13, processed as §6.3
//! describes), then the OCSP responders of its Authority Information Access
//! extension (RFC 5280 §4.2.2.1, RFC 6960). The first source that answers
//! decides. A revoked certificate fails the check. So does a certificate
//! that no source answers for: a source that cannot be reached, a CRL that
//! is stale or carries a critical extension the check does not process, or
//! an OCSP status of `unknown`. The configuration [`RevocationCheck::config`]
//! returns, and the client [`RevocationCheck::http_client`] builds on it,
//! admit only a chain a check cleared in the last five minutes, so a
//! request sent after a failed check, or with no check at all, ends at the
//! handshake and sends nothing.
//!
//! No specification governs the order of the sources, the five-minute
//! window, the hour a good status is kept, or failing closed when no source
//! answers: our own design.

mod chain;
mod crl;
mod fetch;
mod gate;
mod ocsp;
mod signature;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use der::Decode;
use ferrohealth_secret::secret::Secret;
use rustls::client::{VerifierBuilderError, WebPkiServerVerifier};
use rustls::pki_types::pem::{self, PemObject};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::{ClientConfig, RootCertStore};
use thiserror::Error;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use url::{Host, Url};
use x509_cert::Certificate;

use self::chain::Link;
use self::gate::{Cleared, Gate};
use ferrohealth_config::tls::TlsVersion;

/// How long a cleared chain admits a connection, in seconds.
const CLEARED_FOR: u64 = 300;

/// How long a good status is kept before it is asked again, at most, in
/// seconds.
const KEPT_FOR: u64 = 3_600;

/// How often a [`Clearing`] clears its endpoints again: a minute inside the
/// window a cleared chain admits, so a source that answers keeps the chain
/// admitted.
const CLEAR_EVERY: Duration = Duration::from_secs(CLEARED_FOR - 60);

/// The TLS of an outbound link: the trust roots, the client identity, and
/// the chains a check cleared.
///
/// `Debug` shows how many roots it trusts and never the key.
#[derive(Clone)]
pub struct RevocationCheck {
    inner: Arc<Inner>,
}

struct Inner {
    anchors: Vec<Certificate>,
    probe: Arc<ClientConfig>,
    gated: Arc<ClientConfig>,
    #[cfg_attr(
        not(feature = "platform-verifier"),
        expect(dead_code, reason = "read by the platform configuration alone")
    )]
    gate: Arc<Gate>,
    certificate: Option<CertificateDer<'static>>,
    fetch: reqwest::Client,
    cleared: Arc<Cleared>,
    kept: Mutex<BTreeMap<[u8; 32], u64>>,
}

impl fmt::Debug for RevocationCheck {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RevocationCheck")
            .field("roots", &self.inner.anchors.len())
            .finish_non_exhaustive()
    }
}

/// The material a check is built from, borrowed from PEM read here or from
/// a [`TlsClient`](crate::tls_client::TlsClient).
#[derive(Clone, Copy)]
pub(crate) struct Parts<'a> {
    /// The trust roots, the platform's left out.
    pub(crate) roots: &'a [CertificateDer<'static>],
    /// The client certificate chain and its private key.
    pub(crate) identity: Option<(&'a [CertificateDer<'static>], &'a PrivateKeyDer<'static>)>,
    /// The oldest TLS version the link speaks.
    pub(crate) min_version: TlsVersion,
}

/// TLS material a check cannot be built from.
///
/// No variant carries any part of a certificate or a key.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum RevocationSetupError {
    /// The trust roots hold no certificate.
    #[error("the trust roots hold no certificate")]
    NoRoots,
    /// The trust roots do not read as PEM.
    #[error("the trust roots do not read as PEM")]
    RootsPem(#[source] pem::Error),
    /// A trust root does not decode as an X.509 certificate.
    #[error("a trust root is not an X.509 certificate")]
    RootDer(#[source] der::Error),
    /// A trust root is refused as an anchor.
    #[error("a trust root is refused as a trust anchor")]
    Root(#[source] rustls::Error),
    /// The client identity holds no certificate.
    #[error("the client identity holds no certificate")]
    NoClientCertificate,
    /// The client identity does not read as PEM.
    #[error("the client identity does not read as PEM")]
    IdentityPem(#[source] pem::Error),
    /// The certificate verifier could not be built.
    #[error("the certificate verifier could not be built")]
    Verifier(#[source] VerifierBuilderError),
    /// The TLS configuration was refused.
    #[error("the TLS configuration was refused")]
    Tls(#[source] rustls::Error),
    /// An HTTP client could not be built.
    #[error("the HTTP client could not be built")]
    Client(#[source] reqwest::Error),
}

/// Why a check did not clear an endpoint. A depth counts from the peer's
/// own certificate, 0, towards the root.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum RevocationError {
    /// The endpoint is not an `https` URL with a host.
    #[error("the endpoint is not an https URL with a host")]
    Endpoint,
    /// The check did not finish within its budget.
    #[error("the revocation check did not finish in time")]
    Timeout,
    /// The connection to the endpoint failed.
    #[error("the connection to the endpoint failed")]
    Connect(#[source] io::Error),
    /// The TLS handshake failed, an untrusted certificate among the causes.
    #[error("the TLS handshake with the endpoint failed")]
    Handshake(#[source] io::Error),
    /// The peer presented no certificate.
    #[error("the endpoint presented no certificate")]
    NoChain,
    /// A presented certificate does not decode.
    #[error("a certificate the endpoint presented does not decode")]
    Certificate(#[source] der::Error),
    /// A certificate's issuer is neither presented nor a trust root.
    #[error("the certificate at depth {depth} has no issuer among the chain and the trust roots")]
    NoIssuer {
        /// The certificate's depth.
        depth: usize,
    },
    /// A certificate names no source to check it by.
    #[error(
        "the certificate at depth {depth} names no CRL distribution point and no OCSP responder"
    )]
    NoSource {
        /// The certificate's depth.
        depth: usize,
    },
    /// A certificate is revoked.
    #[error("the certificate at depth {depth} is revoked")]
    Revoked {
        /// The certificate's depth.
        depth: usize,
    },
    /// No source gave a certificate's status; the error is the last
    /// source's.
    #[error("no revocation source gave the status of the certificate at depth {depth}")]
    Unavailable {
        /// The certificate's depth.
        depth: usize,
        /// Why the last source gave none.
        #[source]
        source: StatusError,
    },
}

/// Why one source gave no status.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum StatusError {
    /// The source could not be asked.
    #[error("the revocation source could not be asked")]
    Fetch(#[source] reqwest::Error),
    /// The source answered with a status other than `200 OK`.
    #[error("the revocation source answered {0}")]
    Answered(http::StatusCode),
    /// The answer exceeds the size a source may send.
    #[error("the revocation source's answer is too large")]
    TooLarge,
    /// The answer does not decode.
    #[error("the revocation source's answer does not decode")]
    Decode(#[source] der::Error),
    /// The answer is not issued by the certificate's issuer.
    #[error("the revocation status is not issued by the certificate's issuer")]
    WrongIssuer,
    /// The answer's signature does not verify.
    #[error("the revocation status's signature does not verify")]
    Signature(#[source] SignatureError),
    /// The answer is not yet valid or no longer valid.
    #[error("the revocation status is outside its validity period")]
    Stale,
    /// The CRL carries a critical extension the check does not process
    /// (RFC 5280 §5.2 and §5.3).
    #[error("the CRL carries a critical extension the check does not process")]
    Unprocessable,
    /// The OCSP responder refused the request (RFC 6960 §4.2.1).
    #[error("the OCSP responder answered without a status")]
    Refused,
    /// The OCSP answer is not a basic response.
    #[error("the OCSP answer is not an id-pkix-ocsp-basic response")]
    Unsupported,
    /// No responder the issuer authorised signed the OCSP answer (RFC 6960
    /// §4.2.2.2).
    #[error("no authorised responder signed the OCSP answer")]
    NoResponder,
    /// The OCSP answer holds no status of the certificate asked about.
    #[error("the OCSP answer holds no status of the certificate")]
    NotAnswered,
    /// The OCSP responder does not know the certificate.
    #[error("the OCSP responder does not know the certificate")]
    UnknownStatus,
}

/// Why a signature on a certificate, a CRL or an OCSP response does not
/// verify.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum SignatureError {
    /// The key and algorithm pair is not one the check verifies.
    #[error("the signature algorithm or key type is not one the check verifies")]
    Unsupported,
    /// The signed data or the signature does not encode.
    #[error("the signed data does not encode")]
    Encoding(#[source] der::Error),
    /// The signature is not the key's over the data.
    #[error("the signature does not verify")]
    Invalid,
}

/// What a source says of one certificate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Standing {
    /// Not revoked, until the Unix second given.
    Good {
        /// When the status stops being valid.
        until: u64,
    },
    /// Revoked.
    Revoked,
}

/// One source a certificate names.
#[derive(Debug, Clone, PartialEq, Eq)]
enum StatusSource {
    /// A CRL distribution point.
    Crl(Url),
    /// An OCSP responder.
    Ocsp(Url),
}

impl RevocationCheck {
    /// Reads `roots`, the PEM trust roots the link trusts the peer by (the
    /// platform's left out), and `identity`, the client certificate chain
    /// and private key in one PEM that the link presents when one is set;
    /// the link speaks TLS from `min_version` on, with the listener's
    /// cipher suites. A CRL or OCSP source an `https` URL names is asked at
    /// the same versions and suites, its chain verified by the platform.
    ///
    /// # Errors
    ///
    /// A [`RevocationSetupError`] naming the part that does not read; it
    /// never carries the key.
    pub fn from_pem(
        roots: &str,
        identity: Option<&Secret>,
        min_version: TlsVersion,
    ) -> Result<Self, RevocationSetupError> {
        let roots = CertificateDer::pem_slice_iter(roots.as_bytes())
            .collect::<Result<Vec<_>, _>>()
            .map_err(RevocationSetupError::RootsPem)?;
        if roots.is_empty() {
            return Err(RevocationSetupError::NoRoots);
        }
        let identity = identity.map(client_identity).transpose()?;
        Self::build(Parts {
            roots: &roots,
            identity: identity
                .as_ref()
                .map(|(chain, key)| (chain.as_slice(), key)),
            min_version,
        })
    }

    /// The check over the material `client` read: its extra roots are the
    /// trust roots the link trusts the peer by (the platform's left out),
    /// its identity is presented when one is set, and the link speaks TLS
    /// from its `min_version` on.
    ///
    /// A product that reads a table through
    /// [`TlsClient`](crate::tls_client::TlsClient) builds the check from what
    /// it read, without reading the files a second time.
    ///
    /// # Errors
    ///
    /// [`RevocationSetupError::NoRoots`] when `client` holds no extra root,
    /// and another [`RevocationSetupError`] for a root or an identity rustls
    /// refuses; it never carries the key.
    pub fn from_tls_client(
        client: &crate::tls_client::TlsClient,
    ) -> Result<Self, RevocationSetupError> {
        Self::build(client.parts())
    }

    /// The check over `parts`, the one build both constructors share.
    fn build(parts: Parts<'_>) -> Result<Self, RevocationSetupError> {
        let Parts {
            roots,
            identity,
            min_version,
        } = parts;
        if roots.is_empty() {
            return Err(RevocationSetupError::NoRoots);
        }
        let mut store = RootCertStore::empty();
        let mut anchors = Vec::with_capacity(roots.len());
        for root in roots {
            anchors.push(Certificate::from_der(root).map_err(RevocationSetupError::RootDer)?);
            store
                .add(root.clone())
                .map_err(RevocationSetupError::Root)?;
        }
        let identity = identity.map(|(chain, key)| (chain.to_vec(), key.clone_key()));
        let certificate = identity
            .as_ref()
            .and_then(|(chain, _key)| chain.first().cloned());
        let provider = crate::tls::provider();
        let webpki =
            WebPkiServerVerifier::builder_with_provider(Arc::new(store), Arc::clone(&provider))
                .build()
                .map_err(RevocationSetupError::Verifier)?;
        let versions = crate::tls::protocol_versions(min_version);
        let probe = ClientConfig::builder_with_provider(Arc::clone(&provider))
            .with_protocol_versions(versions)
            .map_err(RevocationSetupError::Tls)?
            .with_webpki_verifier(Arc::clone(&webpki));
        let probe = match &identity {
            None => probe.with_no_client_auth(),
            Some((chain, key)) => probe
                .with_client_auth_cert(chain.clone(), key.clone_key())
                .map_err(RevocationSetupError::Tls)?,
        };
        let cleared = Arc::new(Cleared::default());
        let gate = Arc::new(Gate::new(webpki, Arc::clone(&cleared)));
        let gated = ClientConfig::builder_with_provider(Arc::clone(&provider))
            .with_protocol_versions(versions)
            .map_err(RevocationSetupError::Tls)?
            .dangerous()
            .with_custom_certificate_verifier(Arc::<Gate>::clone(&gate));
        let gated = match identity {
            None => gated.with_no_client_auth(),
            Some((chain, key)) => gated
                .with_client_auth_cert(chain, key)
                .map_err(RevocationSetupError::Tls)?,
        };
        let sources = ClientConfig::builder_with_provider(Arc::clone(&provider))
            .with_protocol_versions(versions)
            .map_err(RevocationSetupError::Tls)?
            .dangerous()
            .with_custom_certificate_verifier(
                crate::tls::platform_verifier(provider).map_err(RevocationSetupError::Tls)?,
            )
            .with_no_client_auth();
        // NOTE: no specification governs this: our own design; a CRL or OCSP source
        // is asked with no redirect, so it answers from where the certificate names.
        let fetch = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .tls_backend_preconfigured(sources)
            .build()
            .map_err(RevocationSetupError::Client)?;
        Ok(Self {
            inner: Arc::new(Inner {
                anchors,
                probe: Arc::new(probe),
                gated: Arc::new(gated),
                gate,
                certificate,
                fetch,
                cleared,
                kept: Mutex::new(BTreeMap::new()),
            }),
        })
    }

    /// The certificate verifier of [`RevocationCheck::config`]: the path
    /// verification against the roots, then the chain must be one a check
    /// cleared.
    #[cfg(feature = "platform-verifier")]
    pub(crate) fn verifier(&self) -> Arc<dyn rustls::client::danger::ServerCertVerifier> {
        let gate: Arc<dyn rustls::client::danger::ServerCertVerifier> =
            Arc::<Gate>::clone(&self.inner.gate);
        gate
    }

    /// The rustls configuration of the link: it presents the client
    /// identity, trusts the roots alone, and completes a handshake only over
    /// a chain [`RevocationCheck::clear`] cleared.
    ///
    /// A product hands it, with [`RevocationCheck::certificate`], to an
    /// outbound client that builds its own HTTP engine, so that client's
    /// connections pass the same gate as [`RevocationCheck::http_client`]'s.
    /// Every clone of the check shares one gate, so a check that clears a
    /// chain admits it to every connection over this configuration.
    #[must_use]
    pub fn config(&self) -> &Arc<ClientConfig> {
        &self.inner.gated
    }

    /// The end-entity certificate the link presents in the handshake, the
    /// first certificate of its client identity (RFC 8446 §4.4.2), or `None`
    /// when it presents no identity.
    #[must_use]
    pub fn certificate(&self) -> Option<&CertificateDer<'static>> {
        self.inner.certificate.as_ref()
    }

    /// The HTTP client of the link over [`RevocationCheck::config`]: it
    /// presents the client identity, trusts the roots alone, follows no
    /// redirect, and completes a handshake only over a chain
    /// [`RevocationCheck::clear`] cleared.
    ///
    /// # Errors
    ///
    /// [`RevocationSetupError::Client`] when the client cannot be built.
    pub fn http_client(&self) -> Result<reqwest::Client, RevocationSetupError> {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .tls_backend_preconfigured(ClientConfig::clone(self.config()))
            .build()
            .map_err(RevocationSetupError::Client)
    }

    /// Checks the chain `endpoint` presents within `within`, and on success
    /// admits it to the connections over [`RevocationCheck::config`] and
    /// [`RevocationCheck::http_client`] for the next five minutes at most.
    ///
    /// # Errors
    ///
    /// A [`RevocationError`] when the endpoint cannot be reached, its chain
    /// is not trusted, or a certificate in it is revoked or has no status.
    pub async fn clear(&self, endpoint: &Url, within: Duration) -> Result<(), RevocationError> {
        let started = Instant::now();
        let deadline = started.checked_add(within).unwrap_or(started);
        let presented = tokio::time::timeout(within, self.presented(endpoint))
            .await
            .map_err(|_elapsed| RevocationError::Timeout)??;
        let parsed = presented
            .iter()
            .map(|der| Certificate::from_der(der))
            .collect::<Result<Vec<_>, _>>()
            .map_err(RevocationError::Certificate)?;
        let mut until = now().saturating_add(CLEARED_FOR);
        for link in chain::links(&parsed, &self.inner.anchors)? {
            until = until.min(self.standing(&link, deadline).await?);
        }
        self.inner.cleared.admit(gate::digest(&presented), until);
        Ok(())
    }

    /// The chain `endpoint` presents in a handshake that sends no data.
    async fn presented(
        &self,
        endpoint: &Url,
    ) -> Result<Vec<CertificateDer<'static>>, RevocationError> {
        if endpoint.scheme() != "https" {
            return Err(RevocationError::Endpoint);
        }
        let port = endpoint
            .port_or_known_default()
            .ok_or(RevocationError::Endpoint)?;
        let (name, stream) = match endpoint.host().ok_or(RevocationError::Endpoint)? {
            Host::Domain(domain) => (
                ServerName::try_from(domain.to_owned())
                    .map_err(|_invalid| RevocationError::Endpoint)?,
                TcpStream::connect((domain, port)).await,
            ),
            Host::Ipv4(address) => (
                ServerName::IpAddress(IpAddr::V4(address).into()),
                TcpStream::connect((address, port)).await,
            ),
            Host::Ipv6(address) => (
                ServerName::IpAddress(IpAddr::V6(address).into()),
                TcpStream::connect((address, port)).await,
            ),
        };
        let stream = stream.map_err(RevocationError::Connect)?;
        let tls = TlsConnector::from(Arc::clone(&self.inner.probe))
            .connect(name, stream)
            .await
            .map_err(RevocationError::Handshake)?;
        let presented = tls
            .get_ref()
            .1
            .peer_certificates()
            .ok_or(RevocationError::NoChain)?
            .iter()
            .map(|certificate| certificate.clone().into_owned())
            .collect::<Vec<_>>();
        if presented.is_empty() {
            return Err(RevocationError::NoChain);
        }
        Ok(presented)
    }

    /// Until when `link`'s certificate is good, asking its sources in turn
    /// before `deadline`.
    async fn standing(&self, link: &Link<'_>, deadline: Instant) -> Result<u64, RevocationError> {
        let depth = link.depth;
        let key = link.key().map_err(RevocationError::Certificate)?;
        if let Some(until) = self.kept(&key) {
            return Ok(until);
        }
        let sources = chain::sources(link.subject).map_err(RevocationError::Certificate)?;
        let mut last = None;
        for source in sources {
            let within = deadline.saturating_duration_since(Instant::now());
            if within.is_zero() {
                return Err(RevocationError::Timeout);
            }
            match self.ask(&source, link, within).await {
                Ok(Standing::Good { until }) => {
                    let until = until.min(now().saturating_add(KEPT_FOR));
                    self.keep(key, until);
                    return Ok(until);
                }
                Ok(Standing::Revoked) => return Err(RevocationError::Revoked { depth }),
                Err(error) => last = Some(error),
            }
        }
        match last {
            Some(source) => Err(RevocationError::Unavailable { depth, source }),
            None => Err(RevocationError::NoSource { depth }),
        }
    }

    /// What `source` says of `link`'s certificate, asked within `within`.
    async fn ask(
        &self,
        source: &StatusSource,
        link: &Link<'_>,
        within: Duration,
    ) -> Result<Standing, StatusError> {
        match source {
            StatusSource::Crl(url) => {
                let list = fetch::get(&self.inner.fetch, url, within).await?;
                crl::standing(&list, link, now())
            }
            StatusSource::Ocsp(url) => {
                let asked = ocsp::Asked::new(link)?;
                let answer = fetch::post(&self.inner.fetch, url, asked.body(), within).await?;
                asked.standing(&answer, link, now())
            }
        }
    }

    /// The kept good status of the certificate `key` names, while it lasts.
    fn kept(&self, key: &[u8; 32]) -> Option<u64> {
        let kept = self
            .inner
            .kept
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        kept.get(key).copied().filter(|until| *until > now())
    }

    /// Keeps the good status of the certificate `key` names until `until`.
    fn keep(&self, key: [u8; 32], until: u64) {
        let mut kept = self
            .inner
            .kept
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let now = now();
        kept.retain(|_, kept_until| *kept_until > now);
        kept.insert(key, until);
    }
}

/// The certificate chain and private key in the PEM `identity`.
fn client_identity(
    identity: &Secret,
) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>), RevocationSetupError> {
    let pem = identity.expose().as_bytes();
    let chain = CertificateDer::pem_slice_iter(pem)
        .collect::<Result<Vec<_>, _>>()
        .map_err(RevocationSetupError::IdentityPem)?;
    if chain.is_empty() {
        return Err(RevocationSetupError::NoClientCertificate);
    }
    let key = PrivateKeyDer::from_pem_slice(pem).map_err(RevocationSetupError::IdentityPem)?;
    Ok((chain, key))
}

/// The current Unix second; a clock before 1970 reads as 1970, at which
/// every status is not yet valid.
fn now() -> u64 {
    jiff::Timestamp::now().as_second().max(0).unsigned_abs()
}

/// The task that keeps every endpoint of a check cleared.
///
/// It clears each endpoint once at its start and then every four minutes, so
/// a connection to any of them passes the gate while their revocation sources
/// answer. A round that fails for an endpoint logs it, and that endpoint's
/// connections fail closed until a later round clears it. Dropping the
/// clearing stops it.
pub struct Clearing {
    task: tokio::task::JoinHandle<()>,
}

impl fmt::Debug for Clearing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Clearing")
            .field("running", &!self.task.is_finished())
            .finish()
    }
}

impl Drop for Clearing {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Clearing {
    /// Clears every one of `endpoints` with `check`, each within `within`,
    /// then keeps them cleared in a task of the current runtime. Returns the
    /// clearing and the first round's outcome, endpoint by endpoint.
    pub async fn start(
        check: RevocationCheck,
        endpoints: Vec<Url>,
        within: Duration,
    ) -> (Self, Vec<(Url, Result<(), RevocationError>)>) {
        let first = round(&check, &endpoints, within).await;
        let task = tokio::spawn(keep(check, endpoints, within, CLEAR_EVERY));
        (Self { task }, first)
    }

    /// Clears every one of `endpoints` with `check`, each within `within`,
    /// in a task of the current runtime that starts at once and logs every
    /// endpoint a round does not clear, for a caller that cannot wait for
    /// the first round.
    ///
    /// # Panics
    ///
    /// Panics outside a Tokio runtime, as `tokio::spawn` does.
    #[must_use]
    pub fn spawn(check: RevocationCheck, endpoints: Vec<Url>, within: Duration) -> Self {
        Self {
            task: tokio::spawn(keep(check, endpoints, within, Duration::ZERO)),
        }
    }
}

/// Clears `endpoints` with `check` after `first`, then every
/// [`CLEAR_EVERY`], logging each endpoint a round does not clear.
#[expect(
    clippy::infinite_loop,
    reason = "the revocation keeper runs until its task is dropped, and an async fn cannot return `!`"
)]
async fn keep(check: RevocationCheck, endpoints: Vec<Url>, within: Duration, first: Duration) {
    let mut wait = first;
    loop {
        tokio::time::sleep(wait).await;
        wait = CLEAR_EVERY;
        for (endpoint, outcome) in round(&check, &endpoints, within).await {
            if let Err(error) = outcome {
                tracing::warn!(
                    host = endpoint.host_str().unwrap_or_default(),
                    port = endpoint.port_or_known_default(),
                    error = %error,
                    "an endpoint was not cleared for revocation, so its connections fail until it is"
                );
            }
        }
    }
}

/// Clears each of `endpoints` with `check`, in turn.
async fn round(
    check: &RevocationCheck,
    endpoints: &[Url],
    within: Duration,
) -> Vec<(Url, Result<(), RevocationError>)> {
    let mut outcomes = Vec::with_capacity(endpoints.len());
    for endpoint in endpoints {
        outcomes.push((endpoint.clone(), check.clear(endpoint, within).await));
    }
    outcomes
}
