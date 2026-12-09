// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A database URL composed from PostgreSQL's client environment, and the
//! transport rule every product holds a database URL to.
//!
//! libpq reads the connection parameters a URL would carry from `PGHOST`,
//! `PGPORT`, `PGDATABASE`, `PGUSER`, `PGPASSWORD` and `PGSSLMODE`
//! (PostgreSQL 18, "Environment Variables",
//! <https://www.postgresql.org/docs/18/libpq-envars.html>), and managed
//! PostgreSQL integrations inject that set in place of a URL. [`url`] turns
//! it into the `postgres://` URL a product's database key holds, for
//! [`crate::loader::Loader::fallback_composed`].
//!
//! [`judge_transport`] refuses, under the production profile, a connection
//! to a host on the network that does not verify the server's certificate
//! and host name. [`judge_transport_strict`] refuses that connection to any
//! host, under every profile.

use std::collections::BTreeMap;
use std::fmt;

use ferrohealth_secret::secret_url::SecretUrl;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};

mod conninfo;

/// Every variable [`url`] reads.
pub const VARIABLES: &[&str] = &[
    "PGHOST_UNPOOLED",
    "PGHOST",
    "PGPORT",
    "PGDATABASE",
    "PGUSER",
    "PGPASSWORD",
    "PGSSLMODE",
];

// NOTE: RFC 3986 §3.2.1 and §2.3; only the unreserved characters stay as written in the userinfo.
const USERINFO: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// Returns the `postgres://` URL the libpq variables in `environment`
/// describe, or `None` without a host.
///
/// The host is `PGHOST_UNPOOLED` when set, the direct endpoint a managed
/// service offers beside its pooled `PGHOST`, because a transaction pooler
/// does not keep the session state a migration or a `search_path` needs.
/// The user and the password are percent-encoded; a password without a user
/// is not written, as libpq reads no password then. Without `PGDATABASE` the
/// URL names no database, so the client takes its default, the user name.
///
/// ```
/// use std::collections::BTreeMap;
///
/// let mut environment = BTreeMap::new();
/// environment.insert("PGHOST".to_owned(), "db.example".to_owned());
/// environment.insert("PGUSER".to_owned(), "app".to_owned());
/// environment.insert("PGPASSWORD".to_owned(), "p@ss word".to_owned());
/// environment.insert("PGDATABASE".to_owned(), "records".to_owned());
/// environment.insert("PGSSLMODE".to_owned(), "require".to_owned());
/// let expected = "postgres://app:p%40ss%20word@db.example/records?sslmode=require";
/// assert_eq!(Some(expected.to_owned()), ferrohealth_config::libpq::url(&environment));
/// ```
#[must_use]
pub fn url(environment: &BTreeMap<String, String>) -> Option<String> {
    let host = environment
        .get("PGHOST_UNPOOLED")
        .or_else(|| environment.get("PGHOST"))?;
    let mut url = String::from("postgres://");
    if let Some(user) = environment.get("PGUSER") {
        url.extend(utf8_percent_encode(user, USERINFO));
        if let Some(password) = environment.get("PGPASSWORD") {
            url.push(':');
            url.extend(utf8_percent_encode(password, USERINFO));
        }
        url.push('@');
    }
    url.push_str(host);
    if let Some(port) = environment.get("PGPORT") {
        url.push(':');
        url.push_str(port);
    }
    if let Some(database) = environment.get("PGDATABASE") {
        url.push('/');
        url.extend(utf8_percent_encode(database, USERINFO));
    }
    if let Some(mode) = environment.get("PGSSLMODE") {
        url.push_str("?sslmode=");
        url.extend(utf8_percent_encode(mode, USERINFO));
    }
    Some(url)
}

/// The profile a product runs under, as [`judge_transport`] reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    /// The development profile, which takes any transport.
    Development,
    /// The production profile, which holds the transport rule.
    Production,
}

/// An `sslmode` of libpq (PostgreSQL 19 documentation, section 32.19,
/// Table 32.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SslMode {
    /// `disable`: no encryption.
    Disable,
    /// `allow`: encryption only when the server asks for it.
    Allow,
    /// `prefer`: encryption when the server offers it, and libpq's default.
    Prefer,
    /// `require`: encryption with no verification of the server.
    Require,
    /// `verify-ca`: encryption and the server's chain verified, its host
    /// name not.
    VerifyCa,
    /// `verify-full`: encryption, the server's chain and its host name
    /// verified.
    VerifyFull,
}

impl SslMode {
    /// The mode as libpq spells it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Disable => "disable",
            Self::Allow => "allow",
            Self::Prefer => "prefer",
            Self::Require => "require",
            Self::VerifyCa => "verify-ca",
            Self::VerifyFull => "verify-full",
        }
    }

    /// The mode libpq spells `text`, `None` for a word it does not know.
    fn from_keyword(text: &str) -> Option<Self> {
        [
            Self::Disable,
            Self::Allow,
            Self::Prefer,
            Self::Require,
            Self::VerifyCa,
            Self::VerifyFull,
        ]
        .into_iter()
        .find(|mode| mode.as_str() == text)
    }
}

impl fmt::Display for SslMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What [`judge_transport`] found a database URL to be.
#[must_use = "an accepted unverified transport is warned about with `Transport::warn`"]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Transport {
    /// The development profile judges no transport.
    Unjudged,
    /// `sslmode=verify-full`.
    Verified,
    /// Every host is a loopback address, `localhost` or a Unix socket.
    Local,
    /// The escape hatch accepted a mode short of `verify-full` to a host on
    /// the network.
    Accepted {
        /// The key of the URL.
        key: String,
        /// The `sslmode` the URL names, `None` when it names none.
        mode: Option<SslMode>,
    },
}

impl Transport {
    /// Writes one warning line naming the key and the `sslmode` when the
    /// escape hatch accepted a transport that does not verify the server,
    /// and nothing otherwise.
    pub fn warn(&self) {
        if let Self::Accepted { key, mode } = self {
            tracing::warn!(
                key = key.as_str(),
                sslmode = Spelled(*mode).as_str(),
                "the unverified-transport escape hatch accepts a database connection that does not verify the server's certificate and host name"
            );
        }
    }
}

/// A database URL the transport rule refuses. No variant quotes the URL,
/// which may carry a password.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TransportError {
    /// The URL reaches a host on the network with an `sslmode` short of
    /// `verify-full`. The message names no profile and no escape hatch, which
    /// the product adds when it wraps the error.
    #[error(
        "{key} names {}, which does not verify the server's certificate and host name; a host on the network asks for sslmode=verify-full (PostgreSQL 19 documentation, section 32.19, Table 32.1)",
        Named(*mode)
    )]
    Unverified {
        /// The key of the URL.
        key: String,
        /// The `sslmode` the URL names, `None` when it names none.
        mode: Option<SslMode>,
    },
    /// The URL is not a connection string libpq reads.
    #[error("{key} is not a PostgreSQL connection string: {reason}")]
    Unreadable {
        /// The key of the URL.
        key: String,
        /// What makes it unreadable.
        reason: &'static str,
    },
    /// The URL reaches some host, loopback addresses and Unix sockets
    /// included, with an `sslmode` short of `verify-full`, which
    /// [`judge_transport_strict`] refuses.
    #[error(
        "{key} names {}, which does not verify the server's certificate and host name; every connection asks for sslmode=verify-full, a loopback host and a Unix socket included (PostgreSQL 19 documentation, section 32.19, Table 32.1)",
        Named(*mode)
    )]
    NotVerifyFull {
        /// The key of the URL.
        key: String,
        /// The `sslmode` the URL names, `None` when it names none.
        mode: Option<SslMode>,
    },
}

/// The `sslmode` a URL names as a log field: the mode, or `unset`.
struct Spelled(Option<SslMode>);

impl Spelled {
    const fn as_str(&self) -> &'static str {
        match self.0 {
            Some(mode) => mode.as_str(),
            None => "unset",
        }
    }
}

/// The `sslmode` a URL names, in a sentence.
struct Named(Option<SslMode>);

impl fmt::Display for Named {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(mode) => write!(f, "sslmode={mode}"),
            None => f.write_str("no sslmode (libpq reads prefer)"),
        }
    }
}

/// Judges the transport of the database URL at `key` under `profile`.
///
/// `url` is a URL (`postgres://` or `postgresql://`) or a keyword/value
/// connection string (PostgreSQL 19 documentation, section 32.1.1). Under
/// [`Profile::Production`] it passes with `sslmode=verify-full`, or when
/// every host it reaches is a loopback address, `localhost` or a Unix
/// socket. A `hostaddr` is the address judged in place of its `host`. A URL
/// that names no host is judged as one on the network, since libpq then
/// takes `PGHOST` from the environment. `unverified_transport` is the
/// operator's escape hatch: it accepts any other mode as
/// [`Transport::Accepted`], which [`Transport::warn`] logs.
///
/// ```
/// use ferrohealth_config::libpq::{judge_transport, Profile, Transport};
/// use ferrohealth_secret::secret_url::SecretUrl;
///
/// let url = SecretUrl::new("postgres://app@db.example.org/records?sslmode=verify-full");
/// let verdict = judge_transport("db.url", &url, Profile::Production, false);
/// assert_eq!(Ok(Transport::Verified), verdict);
///
/// let url = SecretUrl::new("host=db.example.org dbname=records sslmode=require");
/// assert!(judge_transport("db.url", &url, Profile::Production, false).is_err());
/// ```
///
/// # Errors
///
/// Under [`Profile::Production`], returns [`TransportError::Unreadable`]
/// for a URL libpq would not read (an unknown `sslmode`, an unterminated
/// quoted value, a keyword without `=`, a query parameter without a value,
/// a `dbname` that holds a connection string), and
/// [`TransportError::Unverified`] for a host on the network reached with
/// `disable`, `allow`, `prefer`, `require`, `verify-ca` or no `sslmode`
/// unless `unverified_transport` accepts it. [`Profile::Development`]
/// returns no error.
pub fn judge_transport(
    key: &str,
    url: &SecretUrl,
    profile: Profile,
    unverified_transport: bool,
) -> Result<Transport, TransportError> {
    if profile == Profile::Development {
        return Ok(Transport::Unjudged);
    }
    let conninfo = read(key, url)?;
    // NOTE: PostgreSQL 19 documentation, section 32.19, Table 32.1; only verify-full protects against a man in the middle whatever the CA policy.
    match conninfo.sslmode() {
        Some(SslMode::VerifyFull) => Ok(Transport::Verified),
        _ if conninfo.is_local() => Ok(Transport::Local),
        mode if unverified_transport => Ok(Transport::Accepted {
            key: key.to_owned(),
            mode,
        }),
        mode => Err(TransportError::Unverified {
            key: key.to_owned(),
            mode,
        }),
    }
}

/// Judges the transport of the database URL at `key` with no exception:
/// it passes only with `sslmode=verify-full`, whatever host it reaches.
///
/// `url` takes both forms [`judge_transport`] reads, through the same
/// reader. A loopback address, `localhost` and a Unix socket are held to
/// `verify-full` like a host on the network, and there is no profile and no
/// escape hatch, for a product that connects to PostgreSQL only over
/// verified TLS.
///
/// ```
/// use ferrohealth_config::libpq::judge_transport_strict;
/// use ferrohealth_secret::secret_url::SecretUrl;
///
/// let url = SecretUrl::new("postgres://app@db.example.org/records?sslmode=verify-full");
/// assert_eq!(Ok(()), judge_transport_strict("db.url", &url));
///
/// let url = SecretUrl::new("postgres://app@127.0.0.1/records?sslmode=require");
/// assert!(judge_transport_strict("db.url", &url).is_err());
/// ```
///
/// # Errors
///
/// Returns [`TransportError::Unreadable`] for a URL libpq would not read,
/// as [`judge_transport`] does, and [`TransportError::NotVerifyFull`] for a
/// URL with `disable`, `allow`, `prefer`, `require`, `verify-ca` or no
/// `sslmode`, whatever host it reaches.
pub fn judge_transport_strict(key: &str, url: &SecretUrl) -> Result<(), TransportError> {
    // NOTE: PostgreSQL 19 documentation, section 32.19, Table 32.1; only verify-full protects against a man in the middle whatever the CA policy.
    match read(key, url)?.sslmode() {
        Some(SslMode::VerifyFull) => Ok(()),
        mode => Err(TransportError::NotVerifyFull {
            key: key.to_owned(),
            mode,
        }),
    }
}

/// The connection string at `key`, read as libpq reads it.
fn read(key: &str, url: &SecretUrl) -> Result<conninfo::Conninfo, TransportError> {
    conninfo::Conninfo::parse(url.expose()).map_err(|reason| TransportError::Unreadable {
        key: key.to_owned(),
        reason,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::url;

    fn environment(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect()
    }

    #[test]
    fn no_host_gives_no_url() {
        assert_eq!(None, url(&environment(&[("PGUSER", "app")])));
    }

    #[test]
    fn the_direct_host_wins_over_the_pooled_one() {
        let set = environment(&[
            ("PGHOST", "pooler.example"),
            ("PGHOST_UNPOOLED", "direct.example"),
            ("PGPORT", "5433"),
        ]);
        assert_eq!(Some("postgres://direct.example:5433".to_owned()), url(&set));
    }

    #[test]
    fn a_password_without_a_user_is_not_written() {
        let set = environment(&[("PGHOST", "db"), ("PGPASSWORD", "secret")]);
        assert_eq!(Some("postgres://db".to_owned()), url(&set));
    }

    #[test]
    fn the_userinfo_is_percent_encoded() {
        let set = environment(&[
            ("PGHOST", "db"),
            ("PGUSER", "a:b@c"),
            ("PGPASSWORD", "/?#[]"),
        ]);
        assert_eq!(
            Some("postgres://a%3Ab%40c:%2F%3F%23%5B%5D@db".to_owned()),
            url(&set)
        );
    }
}
