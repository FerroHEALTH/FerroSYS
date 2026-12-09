// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The strict PostgreSQL transport rule: `verify-full` to every host, a
//! loopback host and a Unix socket included, in both connection string forms.

use ferrohealth_config::libpq::{SslMode, TransportError, judge_transport_strict};
use ferrohealth_secret::secret_url::SecretUrl;

/// A password written into every fixture, which no refusal may show.
const PASSWORD: &str = "Qz7pw";

fn strict(text: &str) -> Result<(), TransportError> {
    judge_transport_strict("db.url", &SecretUrl::new(text))
}

/// Every mode short of `verify-full`, as the URL form and the keyword form
/// write it, with the mode the refusal names.
const WEAK_MODES: [(&str, &str, Option<SslMode>); 6] = [
    (
        "sslmode=disable",
        " sslmode=disable",
        Some(SslMode::Disable),
    ),
    ("sslmode=allow", " sslmode=allow", Some(SslMode::Allow)),
    ("sslmode=prefer", " sslmode=prefer", Some(SslMode::Prefer)),
    (
        "sslmode=require",
        " sslmode=require",
        Some(SslMode::Require),
    ),
    (
        "sslmode=verify-ca",
        " sslmode=verify-ca",
        Some(SslMode::VerifyCa),
    ),
    ("", "", None),
];

/// The URL form of a connection to `host` with the query `query`.
fn uri(host: &str, query: &str) -> String {
    let separator = if query.is_empty() { "" } else { "?" };
    format!("postgres://app:{PASSWORD}@{host}:5432/records{separator}{query}")
}

/// Each host in the URL form: a network host, `localhost`, the IPv4 and
/// IPv6 loopback addresses and a Unix socket directory.
const URI_HOSTS: [&str; 6] = [
    "db.example.org",
    "localhost",
    "127.0.0.1",
    "[::1]",
    "[::ffff:127.0.0.1]",
    "%2Frun%2Fpostgresql",
];

/// Each host in the keyword form, the same set.
const KEYWORD_HOSTS: [&str; 7] = [
    "host=db.example.org",
    "host=localhost",
    "host=127.0.0.1",
    "host=::1",
    "host=db.example.org hostaddr=127.0.0.1",
    "host=/run/postgresql",
    "host=@ferro-abstract",
];

#[expect(clippy::expect_used, reason = "test fixture over literal URLs")]
fn assert_refused(text: &str, mode: Option<SslMode>) {
    let error = strict(text).expect_err(text);
    assert_eq!(
        TransportError::NotVerifyFull {
            key: "db.url".to_owned(),
            mode,
        },
        error,
        "{text}"
    );
    let message = error.to_string();
    assert!(message.starts_with("db.url names "), "{message}");
    assert!(!message.contains(PASSWORD), "{message}");
    assert!(!format!("{error:?}").contains(PASSWORD), "{error:?}");
}

#[test]
fn every_mode_short_of_verify_full_is_refused_to_every_host_in_the_url_form() {
    for (query, _, mode) in WEAK_MODES {
        for host in URI_HOSTS {
            assert_refused(&uri(host, query), mode);
        }
        let socket = if query.is_empty() {
            "postgres:///records?host=/run/postgresql".to_owned()
        } else {
            format!("postgres:///records?host=/run/postgresql&{query}")
        };
        assert_refused(&socket, mode);
    }
}

#[test]
fn every_mode_short_of_verify_full_is_refused_to_every_host_in_the_keyword_form() {
    for (_, keyword, mode) in WEAK_MODES {
        for host in KEYWORD_HOSTS {
            assert_refused(&format!("{host} password={PASSWORD}{keyword}"), mode);
        }
    }
}

#[test]
fn a_plaintext_loopback_url_prefer_and_require_are_refused() {
    assert_refused(
        &format!("postgres://app:{PASSWORD}@127.0.0.1/records"),
        None,
    );
    assert_refused(
        "postgres://app@localhost/records?sslmode=disable",
        Some(SslMode::Disable),
    );
    assert_refused(
        "postgres://app@[::1]/records?sslmode=prefer",
        Some(SslMode::Prefer),
    );
    assert_refused(
        "host=/run/postgresql sslmode=require",
        Some(SslMode::Require),
    );
}

#[test]
fn verify_full_passes_to_every_host_in_both_forms() {
    for host in URI_HOSTS {
        let url = uri(
            host,
            "sslmode=verify-full&sslrootcert=/run/secrets/db-root.pem",
        );
        assert_eq!(Ok(()), strict(&url), "{url}");
    }
    for host in KEYWORD_HOSTS {
        let url = format!("{host} sslmode='verify-full' sslrootcert=/run/secrets/db-root.pem");
        assert_eq!(Ok(()), strict(&url), "{url}");
    }
}

#[test]
fn the_refusal_names_the_key_the_mode_and_the_rule_and_nothing_else() {
    let named = strict(&format!(
        "postgres://app:{PASSWORD}@127.0.0.1/x?sslmode=require"
    ))
    .unwrap_err();
    assert_eq!(
        "db.url names sslmode=require, which does not verify the server's certificate and host name; every connection asks for sslmode=verify-full, a loopback host and a Unix socket included (PostgreSQL 19 documentation, section 32.19, Table 32.1)",
        named.to_string()
    );
    let absent = strict("host=localhost").unwrap_err();
    assert_eq!(
        "db.url names no sslmode (libpq reads prefer), which does not verify the server's certificate and host name; every connection asks for sslmode=verify-full, a loopback host and a Unix socket included (PostgreSQL 19 documentation, section 32.19, Table 32.1)",
        absent.to_string()
    );
    for message in [named.to_string(), absent.to_string()] {
        assert!(!message.contains("127.0.0.1"), "{message}");
        assert!(!message.contains("localhost"), "{message}");
        assert!(!message.contains("profile"), "{message}");
        assert!(!message.contains("escape hatch"), "{message}");
    }
}

#[test]
fn an_unreadable_url_is_refused_without_quoting_it() {
    for (url, reason) in [
        (
            "postgres://app:Qz7pw@localhost/x?sslmode=verify_full",
            "an sslmode libpq does not know",
        ),
        (
            "host=localhost password='Qz7pw",
            "an unterminated quoted value",
        ),
        (
            "dbname='host=db.example.org password=Qz7pw sslmode=verify-full' host=localhost",
            "a dbname that holds a connection string",
        ),
    ] {
        let error = strict(url).expect_err(url);
        assert_eq!(
            TransportError::Unreadable {
                key: "db.url".to_owned(),
                reason,
            },
            error,
            "{url}"
        );
        assert!(!error.to_string().contains(PASSWORD), "{error}");
    }
}
