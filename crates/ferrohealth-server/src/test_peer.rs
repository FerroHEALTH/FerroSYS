// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A TLS 1.3 key exchange test peer and probe, for a product's tests of the
//! groups its listener and its clients agree on (feature `test-peer`).
//!
//! Enable the feature in `[dev-dependencies]` only, so a production build
//! never carries it. Both halves speak TLS 1.3 alone over the aws-lc-rs
//! provider and offer exactly the groups a case names (RFC 8446 §4.2.7).
//! A rustls server from 0.23.49 on picks the group of the two lists by its
//! own rank, a post-quantum group first, then P-384, P-521 and X448, then
//! X25519 and P-256, whatever order the client gives, so a case shows a
//! client's preference by the groups the peer records it offering, and the
//! agreed group by what both sides support.
//!
//! - [`KxPeer`] is the peer an outbound client is pointed at: a loopback
//!   listener that records what it saw of each connection, the groups the
//!   `ClientHello` offered and the agreed group among it, and answers one
//!   HTTP request with `204`. It records after the handshake ends, so a
//!   client that refuses the peer's certificate still shows the group it
//!   agreed on.
//! - [`kx_probe`] is the client a listener is tested with: it completes a
//!   handshake that offers exactly the case's groups and returns the agreed
//!   group.
//!
//! ```
//! use rustls::NamedGroup;
//! use rustls::crypto::aws_lc_rs::kx_group;
//! use rustls::pki_types::ServerName;
//! use ferrohealth_server::test_peer::{KxPeer, kx_probe};
//!
//! # tokio::runtime::Runtime::new().expect("a runtime").block_on(async {
//! let peer = KxPeer::start_trusted(vec![kx_group::X25519]).expect("the peer starts");
//! let name = ServerName::try_from("localhost").expect("a name");
//! let hybrid = vec![kx_group::X25519MLKEM768, kx_group::X25519];
//! let agreed = kx_probe(peer.address(), name, peer.roots(), hybrid).await;
//! assert_eq!(NamedGroup::X25519, agreed.expect("the handshake completes"));
//! assert_eq!(Some(NamedGroup::X25519), peer.first().expect("recorded"));
//! let offered = vec![NamedGroup::X25519MLKEM768, NamedGroup::X25519];
//! assert_eq!(offered, peer.offered(0).expect("recorded"));
//! # });
//! ```
//!
//! No specification governs test infrastructure: our own design.

use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rcgen::{
    BasicConstraints, Certificate, CertificateParams, CertifiedIssuer, ExtendedKeyUsagePurpose,
    IsCa, KeyPair,
};
use rustls::crypto::{CryptoProvider, SupportedKxGroup, aws_lc_rs};
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
use rustls::server::{Accepted, Acceptor};
use rustls::{ClientConfig, NamedGroup, RootCertStore, ServerConfig};

/// How long a wait for a recorded connection, one read or write of the
/// peer, and one probe last before they give up.
const WAIT: Duration = Duration::from_secs(10);

/// The answer the peer gives to the one request it reads.
const NO_CONTENT: &[u8] =
    b"HTTP/1.1 204 No Content\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";

/// Why a [`KxPeer`] could not start.
#[derive(Debug, thiserror::Error)]
pub enum PeerError {
    /// A key or a certificate could not be minted.
    #[error("the peer's certificate could not be minted")]
    Certificate(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// rustls refused the configuration.
    #[error("rustls refused the peer's configuration")]
    Config(#[from] rustls::Error),
    /// The loopback port could not be bound.
    #[error("the peer could not bind a loopback port")]
    Bind(#[from] std::io::Error),
}

/// The connection a wait asked for was not recorded within its bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("connection {index} did not reach the peer in time; {recorded} were recorded")]
pub struct NotRecorded {
    /// The index of the connection asked for.
    pub index: usize,
    /// How many connections the peer had recorded when the wait gave up.
    pub recorded: usize,
}

/// What the peer saw of one connection's handshake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Handshake {
    /// The key exchange group agreed on, `None` when the handshake failed
    /// before one was.
    pub group: Option<NamedGroup>,
    /// Whether the handshake completed: the client accepted the peer's
    /// certificate and, when the peer asks for one, the peer accepted the
    /// client's.
    pub completed: bool,
    /// How many certificates the client presented, 0 for none.
    pub client_certificates: usize,
}

/// One recorded connection: its `ClientHello`'s groups and its handshake.
#[derive(Debug, Clone)]
struct Seen {
    /// The groups of the `supported_groups` extension, in the client's order
    /// of preference (RFC 8446 §4.2.7), empty when no `ClientHello` was read
    /// or it carried no such extension.
    offered: Vec<NamedGroup>,
    /// How the handshake went.
    handshake: Handshake,
}

/// A TLS 1.3 peer on a loopback port that records each connection.
///
/// The listener runs on its own thread, so the peer serves a client on any
/// runtime or none, one connection at a time; dropping the peer stops it.
#[derive(Debug)]
pub struct KxPeer {
    address: SocketAddr,
    trust: CertificateDer<'static>,
    trust_pem: String,
    seen: Arc<Mutex<Vec<Seen>>>,
    stop: Arc<AtomicBool>,
}

impl KxPeer {
    /// Starts a peer that offers exactly `groups`, in that order of
    /// preference, with a certificate for `localhost` it signs itself.
    ///
    /// A client trusts the peer only when it is handed [`Self::roots`] or
    /// [`Self::trust_pem`]; one that is not ends after the key exchange,
    /// which the peer has recorded by then.
    ///
    /// # Errors
    ///
    /// [`PeerError`] when the certificate, the configuration or the port
    /// cannot be made.
    pub fn start(groups: Vec<&'static dyn SupportedKxGroup>) -> Result<Self, PeerError> {
        let (certificate, key) = self_signed().map_err(minted)?;
        let config = config(groups, certificate.der().clone(), &key)?;
        Self::serving(config, certificate.pem())
    }

    /// Starts a peer that offers exactly `groups`, in that order of
    /// preference, with a server certificate for `localhost` and `127.0.0.1`
    /// that a certificate authority minted with it signed.
    ///
    /// [`Self::roots`] and [`Self::trust_pem`] name that authority, so a
    /// client that verifies its peer completes the handshake and its request.
    ///
    /// # Errors
    ///
    /// [`PeerError`] when a certificate, the configuration or the port cannot
    /// be made.
    pub fn start_trusted(groups: Vec<&'static dyn SupportedKxGroup>) -> Result<Self, PeerError> {
        let (authority, server, key) = authority_signed().map_err(minted)?;
        let config = config(groups, server.der().clone(), &key)?;
        Self::serving(config, authority)
    }

    /// Starts a peer over a configuration the caller built, such as one that
    /// presents ML-DSA material or asks for a client certificate;
    /// `trust_pem` is the certificate a client trusts it by, PEM.
    ///
    /// The peer offers the groups of `config`'s provider; it speaks the
    /// versions `config` was built with, so build it for TLS 1.3 alone.
    ///
    /// # Errors
    ///
    /// [`PeerError::Certificate`] when `trust_pem` holds no certificate, and
    /// [`PeerError::Bind`] when the port cannot be bound.
    pub fn serving(config: ServerConfig, trust_pem: String) -> Result<Self, PeerError> {
        let trust = CertificateDer::from_pem_slice(trust_pem.as_bytes())
            .map_err(|error| PeerError::Certificate(Box::new(error)))?;
        let config = Arc::new(config);
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (record, stopped) = (Arc::clone(&seen), Arc::clone(&stop));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stopped.load(Ordering::Acquire) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                serve(Arc::clone(&config), stream, &record);
            }
        });
        Ok(Self {
            address,
            trust,
            trust_pem,
            seen,
            stop,
        })
    }

    /// The peer's loopback address.
    #[must_use]
    pub const fn address(&self) -> SocketAddr {
        self.address
    }

    /// The peer's URL, `https://127.0.0.1:<port>/`.
    #[must_use]
    pub fn url(&self) -> String {
        format!("https://{}/", self.address)
    }

    /// The certificate a client trusts the peer by: the peer's own
    /// certificate for [`Self::start`], the authority for
    /// [`Self::start_trusted`].
    #[must_use]
    pub const fn trust(&self) -> &CertificateDer<'static> {
        &self.trust
    }

    /// [`Self::trust`] as PEM, for a client that reads its roots from a file.
    #[must_use]
    pub fn trust_pem(&self) -> &str {
        &self.trust_pem
    }

    /// A root store holding [`Self::trust`] alone.
    #[must_use]
    pub fn roots(&self) -> RootCertStore {
        let mut roots = RootCertStore::empty();
        let (added, _ignored) = roots.add_parsable_certificates([self.trust.clone()]);
        debug_assert_eq!(1, added, "the peer's own certificate parses");
        roots
    }

    /// The group of the first connection, `None` when it agreed on none,
    /// waiting until that connection is recorded.
    ///
    /// The wait blocks the calling thread for up to ten seconds; call it
    /// once the client's call has returned.
    ///
    /// # Errors
    ///
    /// [`NotRecorded`] when no connection was recorded in time.
    pub fn first(&self) -> Result<Option<NamedGroup>, NotRecorded> {
        self.handshake(0).map(|handshake| handshake.group)
    }

    /// The group of the `index`th connection, `None` when it agreed on
    /// none, waiting as [`Self::first`] does.
    ///
    /// # Errors
    ///
    /// [`NotRecorded`] when that connection was not recorded in time.
    pub fn agreed(&self, index: usize) -> Result<Option<NamedGroup>, NotRecorded> {
        self.handshake(index).map(|handshake| handshake.group)
    }

    /// The groups the `index`th connection's `ClientHello` offered, in the
    /// client's order of preference, waiting as [`Self::first`] does.
    ///
    /// # Errors
    ///
    /// [`NotRecorded`] when that connection was not recorded in time.
    pub fn offered(&self, index: usize) -> Result<Vec<NamedGroup>, NotRecorded> {
        self.seen(index).map(|seen| seen.offered)
    }

    /// What the peer saw of the `index`th connection, waiting as
    /// [`Self::first`] does.
    ///
    /// # Errors
    ///
    /// [`NotRecorded`] when that connection was not recorded in time.
    pub fn handshake(&self, index: usize) -> Result<Handshake, NotRecorded> {
        self.seen(index).map(|seen| seen.handshake)
    }

    /// The `index`th recorded connection, waiting as [`Self::first`] does.
    fn seen(&self, index: usize) -> Result<Seen, NotRecorded> {
        let deadline = Instant::now() + WAIT;
        loop {
            let recorded = {
                let seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(connection) = seen.get(index) {
                    return Ok(connection.clone());
                }
                seen.len()
            };
            if Instant::now() >= deadline {
                return Err(NotRecorded { index, recorded });
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for KxPeer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // NOTE: no specification governs this: our own design; a connection of
        // its own wakes the listener's blocking accept, so it sees the stop.
        drop(TcpStream::connect_timeout(&self.address, WAIT));
    }
}

/// Why [`kx_probe`] agreed on no group.
#[derive(Debug, thiserror::Error)]
pub enum ProbeError {
    /// rustls refused the client configuration, such as a group list that
    /// holds no TLS 1.3 group.
    #[error("rustls refused the probe's configuration")]
    Config(#[from] rustls::Error),
    /// The listener could not be reached.
    #[error("the probe could not reach the listener")]
    Connect(#[source] std::io::Error),
    /// The handshake failed, as when the listener offers none of the groups
    /// or the roots do not verify its certificate.
    #[error("the probe's handshake failed")]
    Handshake(#[source] std::io::Error),
    /// The handshake did not finish within ten seconds.
    #[error("the probe's handshake did not finish in time")]
    TimedOut,
}

/// Completes a TLS 1.3 handshake with the listener at `address` as
/// `server_name`, verifying its certificate to `roots` and offering exactly
/// `groups` in that order of preference, and returns the group agreed on.
///
/// The probe sends no request and closes the connection with `close_notify`.
///
/// # Errors
///
/// [`ProbeError`] when the configuration is refused, the listener cannot be
/// reached, or the handshake fails or takes longer than ten seconds.
pub async fn kx_probe(
    address: SocketAddr,
    server_name: ServerName<'static>,
    roots: impl Into<Arc<RootCertStore>>,
    groups: Vec<&'static dyn SupportedKxGroup>,
) -> Result<NamedGroup, ProbeError> {
    let provider = CryptoProvider {
        kx_groups: groups,
        ..aws_lc_rs::default_provider()
    };
    let config = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
    let handshake = async {
        let stream = tokio::net::TcpStream::connect(address)
            .await
            .map_err(ProbeError::Connect)?;
        connector
            .connect(server_name, stream)
            .await
            .map_err(ProbeError::Handshake)
    };
    let mut tls = tokio::time::timeout(WAIT, handshake)
        .await
        .map_err(|_elapsed| ProbeError::TimedOut)??;
    let (_, connection) = tls.get_ref();
    let group = connection
        .negotiated_key_exchange_group()
        .map(SupportedKxGroup::name);
    // NOTE: RFC 8446 §6.1; the probe ends its side with close_notify, and the
    // listener's answer to it does not change the group already agreed on.
    drop(tokio::io::AsyncWriteExt::shutdown(&mut tls).await);
    group.ok_or_else(|| {
        ProbeError::Handshake(std::io::Error::other("the handshake agreed on no group"))
    })
}

/// A self-signed certificate for `localhost` and its key.
fn self_signed() -> Result<(Certificate, KeyPair), rcgen::Error> {
    let key = KeyPair::generate()?;
    let certificate = CertificateParams::new(vec![String::from("localhost")])?.self_signed(&key)?;
    Ok((certificate, key))
}

/// An authority's certificate as PEM, and a `serverAuth` certificate for
/// `localhost` and `127.0.0.1` it signed with its key.
fn authority_signed() -> Result<(String, Certificate, KeyPair), rcgen::Error> {
    let mut authority = CertificateParams::new(Vec::<String>::new())?;
    authority.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let authority = CertifiedIssuer::self_signed(authority, KeyPair::generate()?)?;
    let key = KeyPair::generate()?;
    let mut server =
        CertificateParams::new(vec![String::from("localhost"), String::from("127.0.0.1")])?;
    server.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let server = server.signed_by(&key, &authority)?;
    Ok((authority.pem(), server, key))
}

/// The [`PeerError`] of a key or certificate rcgen could not mint.
fn minted(error: rcgen::Error) -> PeerError {
    PeerError::Certificate(Box::new(error))
}

/// A TLS 1.3 server configuration offering exactly `groups`, presenting
/// `certificate` with `key`.
fn config(
    groups: Vec<&'static dyn SupportedKxGroup>,
    certificate: CertificateDer<'static>,
    key: &KeyPair,
) -> Result<ServerConfig, rustls::Error> {
    let provider = CryptoProvider {
        kx_groups: groups,
        ..aws_lc_rs::default_provider()
    };
    ServerConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(
            vec![certificate],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
        )
}

/// Drives one connection and records what it saw into `record` once its
/// handshake ends, then answers one request with `204`.
fn serve(config: Arc<ServerConfig>, mut stream: TcpStream, record: &Mutex<Vec<Seen>>) {
    let push = |seen: Seen| {
        record
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(seen);
    };
    let failed = |offered: Vec<NamedGroup>| Seen {
        offered,
        handshake: Handshake {
            group: None,
            completed: false,
            client_certificates: 0,
        },
    };
    let timeouts = stream
        .set_read_timeout(Some(WAIT))
        .and_then(|()| stream.set_write_timeout(Some(WAIT)));
    if timeouts.is_err() {
        push(failed(Vec::new()));
        return;
    }
    let Some(accepted) = client_hello(&mut stream) else {
        push(failed(Vec::new()));
        return;
    };
    let offered = accepted
        .client_hello()
        .named_groups()
        .map_or_default(<[_]>::to_vec);
    let mut connection = match accepted.into_connection(config) {
        Ok(connection) => connection,
        Err((_error, mut alert)) => {
            drop(alert.write_all(&mut stream));
            push(failed(offered));
            return;
        }
    };
    let mut handshake = Ok((0, 0));
    while connection.is_handshaking() && handshake.is_ok() {
        handshake = connection.complete_io(&mut stream);
    }
    push(Seen {
        offered,
        handshake: Handshake {
            group: connection
                .negotiated_key_exchange_group()
                .map(SupportedKxGroup::name),
            completed: handshake.is_ok(),
            client_certificates: connection.peer_certificates().map_or(0, <[_]>::len),
        },
    });
    if handshake.is_err() {
        return;
    }
    let mut tls = rustls::Stream::new(&mut connection, &mut stream);
    let mut request = [0_u8; 4096];
    if matches!(tls.read(&mut request), Ok(read) if read > 0) {
        let answered = tls.write_all(NO_CONTENT).and_then(|()| tls.flush());
        if answered.is_ok() {
            tls.conn.send_close_notify();
            drop(tls.conn.complete_io(tls.sock));
        }
    }
}

/// Reads the connection's `ClientHello`, `None` when the stream ends or
/// carries no valid one before it does.
fn client_hello(stream: &mut TcpStream) -> Option<Accepted> {
    let mut acceptor = Acceptor::default();
    loop {
        match acceptor.read_tls(stream) {
            Ok(0) | Err(_) => return None,
            Ok(_) => {}
        }
        match acceptor.accept() {
            Ok(Some(accepted)) => return Some(accepted),
            Ok(None) => {}
            Err((_error, mut alert)) => {
                drop(alert.write_all(stream));
                return None;
            }
        }
    }
}
