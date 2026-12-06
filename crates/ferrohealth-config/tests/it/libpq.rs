// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The PostgreSQL transport rule: every `sslmode` in both connection string
//! forms, the local hosts it lets through, the escape hatch and its warning.

use std::sync::{Arc, Mutex};

use ferrohealth_config::libpq::{Profile, SslMode, Transport, TransportError, judge_transport};
use ferrohealth_secret::secret_url::SecretUrl;

/// A password written into every fixture, which no refusal may show.
const PASSWORD: &str = "Qz7pw";

fn production(text: &str) -> Result<Transport, TransportError> {
    judge_transport("db.url", &SecretUrl::new(text), Profile::Production, false)
}

fn escaped(text: &str) -> Result<Transport, TransportError> {
    judge_transport("db.url", &SecretUrl::new(text), Profile::Production, true)
}

/// Every mode short of `verify-full`, as each form writes it, with the mode
/// the refusal names.
fn weak_modes() -> [(&'static str, &'static str, Option<SslMode>); 6] {
    [
        (
            "?sslmode=disable",
            " sslmode=disable",
            Some(SslMode::Disable),
        ),
        ("?sslmode=allow", " sslmode=allow", Some(SslMode::Allow)),
        ("?sslmode=prefer", " sslmode=prefer", Some(SslMode::Prefer)),
        (
            "?sslmode=require",
            " sslmode=require",
            Some(SslMode::Require),
        ),
        (
            "?sslmode=verify-ca",
            " sslmode=verify-ca",
            Some(SslMode::VerifyCa),
        ),
        ("", "", None),
    ]
}

#[expect(clippy::expect_used, reason = "test fixture over literal URLs")]
fn assert_refused(text: &str, mode: Option<SslMode>) {
    let error = production(text).expect_err(text);
    assert_eq!(
        TransportError::Unverified {
            key: "db.url".to_owned(),
            mode,
        },
        error,
        "{text}"
    );
    let message = error.to_string();
    assert!(message.starts_with("db.url names "), "{message}");
    assert!(
        message.contains("PostgreSQL 19 documentation, section 32.19, Table 32.1"),
        "{message}"
    );
    assert!(!message.contains(PASSWORD), "{message}");
}

#[test]
fn production_refuses_every_mode_short_of_verify_full_to_a_network_host_in_the_url_form() {
    for (query, _, mode) in weak_modes() {
        for scheme in ["postgres", "postgresql"] {
            let url = format!("{scheme}://app:{PASSWORD}@db.example.org:5432/records{query}");
            assert_refused(&url, mode);
            let developed =
                judge_transport("db.url", &SecretUrl::new(&url), Profile::Development, false);
            assert_eq!(Ok(Transport::Unjudged), developed, "{url}");
        }
    }
}

#[test]
fn production_refuses_every_mode_short_of_verify_full_to_a_network_host_in_the_keyword_form() {
    for (_, keyword, mode) in weak_modes() {
        let url = format!("host=db.example.org port=5432 user=app password={PASSWORD}{keyword}");
        assert_refused(&url, mode);
        let address = format!("hostaddr=203.0.113.7 password='{PASSWORD}'{keyword}");
        assert_refused(&address, mode);
    }
}

#[test]
fn the_refusal_names_the_key_the_mode_and_the_rule_and_nothing_else() {
    let named = production("postgres://db.example.org/x?sslmode=require").unwrap_err();
    assert_eq!(
        "db.url names sslmode=require, which does not verify the server's certificate and host name; a host on the network asks for sslmode=verify-full (PostgreSQL 19 documentation, section 32.19, Table 32.1)",
        named.to_string()
    );
    let absent = production("postgres://db.example.org/x").unwrap_err();
    assert_eq!(
        "db.url names no sslmode (libpq reads prefer), which does not verify the server's certificate and host name; a host on the network asks for sslmode=verify-full (PostgreSQL 19 documentation, section 32.19, Table 32.1)",
        absent.to_string()
    );
    for message in [named.to_string(), absent.to_string()] {
        assert!(!message.contains("profile"), "{message}");
        assert!(!message.contains("escape hatch"), "{message}");
    }
}

#[test]
fn verify_full_passes_to_a_network_host_in_both_forms() {
    for url in [
        "postgres://app@db.example.org/records?sslmode=verify-full",
        "postgresql://app@db.example.org/records?sslmode=verify-full&sslrootcert=/run/secrets/db-root.pem",
        "postgres://app@[2001:db8::7]:5432/records?sslmode=verify-full",
        "host=db.example.org sslmode=verify-full sslrootcert=/run/secrets/db-root.pem",
        "host = db.example.org sslmode = 'verify-full'",
    ] {
        assert_eq!(Ok(Transport::Verified), production(url), "{url}");
        assert_eq!(Ok(Transport::Verified), escaped(url), "{url}");
    }
}

#[test]
fn a_loopback_host_passes_under_every_mode() {
    for (query, keyword, _) in weak_modes() {
        for host in [
            "127.0.0.1",
            "127.8.9.10",
            "[::1]",
            "[::ffff:127.0.0.1]",
            "localhost",
            "LOCALHOST",
        ] {
            let url = format!("postgres://app:{PASSWORD}@{host}:5432/records{query}");
            assert_eq!(Ok(Transport::Local), production(&url), "{url}");
        }
        for host in ["127.0.0.1", "::1", "localhost"] {
            let url = format!("host={host} port=5432{keyword}");
            assert_eq!(Ok(Transport::Local), production(&url), "{url}");
        }
        let address = format!("host=db.example.org hostaddr=127.0.0.1{keyword}");
        assert_eq!(Ok(Transport::Local), production(&address), "{address}");
    }
}

#[test]
fn a_unix_socket_host_passes_under_every_mode() {
    for (query, keyword, _) in weak_modes() {
        let separator = if query.is_empty() { "?" } else { "&" };
        for url in [
            format!("postgres://app@%2Frun%2Fpostgresql/records{query}"),
            format!(
                "postgres:///records?host=/run/postgresql{}",
                query.replace('?', "&")
            ),
            format!("postgres://db.example.org/records{query}{separator}host=%2Frun%2Fpostgresql"),
            format!("host=/run/postgresql dbname=records{keyword}"),
            format!("host='/var/run/my pg' dbname=records{keyword}"),
            format!("host=@ferro-abstract dbname=records{keyword}"),
        ] {
            assert_eq!(Ok(Transport::Local), production(&url), "{url}");
        }
    }
}

#[test]
fn every_host_must_be_local() {
    assert_eq!(
        Ok(Transport::Local),
        production("postgres://127.0.0.1:5432,[::1]:5433/x?sslmode=disable")
    );
    assert_refused(
        "postgres://127.0.0.1:5432,db.example.org:5432/x?sslmode=require",
        Some(SslMode::Require),
    );
    assert_refused("host=/run/postgresql,db.example.org", None);
}

#[test]
fn a_hostaddr_is_judged_in_place_of_its_host() {
    assert_refused(
        "host=localhost hostaddr=203.0.113.7 sslmode=require",
        Some(SslMode::Require),
    );
    assert_refused(
        "postgres://localhost/x?hostaddr=203.0.113.7&sslmode=disable",
        Some(SslMode::Disable),
    );
    assert_eq!(
        Ok(Transport::Local),
        production("host=db.example.org hostaddr=::1 sslmode=disable")
    );
}

#[test]
fn a_query_host_replaces_the_authority_host() {
    assert_refused(
        "postgres://127.0.0.1/x?host=db.example.org&sslmode=require",
        Some(SslMode::Require),
    );
}

#[test]
fn ssl_true_in_a_uri_reads_as_require() {
    assert_refused(
        "postgres://db.example.org/x?ssl=true",
        Some(SslMode::Require),
    );
}

#[test]
fn a_url_without_a_host_is_judged_as_a_network_host() {
    assert_refused(
        "postgres:///records?sslmode=disable",
        Some(SslMode::Disable),
    );
    assert_refused("dbname=records sslmode=prefer", Some(SslMode::Prefer));
    assert_refused("", None);
}

#[test]
fn an_unreadable_url_is_refused_under_production_without_quoting_it() {
    for (url, reason) in [
        (
            "postgres://app:Qz7pw@db.example.org/x?sslmode=verify_full",
            "an sslmode libpq does not know",
        ),
        ("host=db password='Qz7pw", "an unterminated quoted value"),
        ("host=db secretword", "a keyword without ="),
        ("host=db Password=Qz7pw", "a keyword libpq does not read"),
        (
            "postgres://db.example.org/x?Qz7pw",
            "a URI query parameter without a value",
        ),
        (
            "dbname='host=db.example.org password=Qz7pw' host=localhost",
            "a dbname that holds a connection string",
        ),
        (
            "postgres://[::1/x",
            "an IPv6 address without its closing bracket",
        ),
    ] {
        let error = production(url).expect_err(url);
        assert_eq!(
            TransportError::Unreadable {
                key: "db.url".to_owned(),
                reason,
            },
            error,
            "{url}"
        );
        assert!(!error.to_string().contains(PASSWORD), "{error}");
        assert!(!format!("{error:?}").contains(PASSWORD), "{error:?}");
        let developed =
            judge_transport("db.url", &SecretUrl::new(url), Profile::Development, false);
        assert_eq!(Ok(Transport::Unjudged), developed, "{url}");
    }
}

#[test]
fn the_escape_hatch_accepts_every_weaker_mode_and_names_it() {
    for (query, keyword, mode) in weak_modes() {
        let url = format!("postgres://app@db.example.org/x{query}");
        let accepted = Transport::Accepted {
            key: "db.url".to_owned(),
            mode,
        };
        assert_eq!(Ok(accepted.clone()), escaped(&url), "{url}");
        let keyword = format!("host=db.example.org{keyword}");
        assert_eq!(Ok(accepted), escaped(&keyword), "{keyword}");
    }
    assert_eq!(
        Ok(Transport::Local),
        escaped("postgres://127.0.0.1/x?sslmode=disable")
    );
}

/// The lines `transport.warn()` writes.
#[expect(
    clippy::unwrap_used,
    reason = "test fixture over a buffer this test fills"
)]
fn warned(transport: &Transport) -> String {
    let written = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&written);
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(move || Sink(Arc::clone(&sink)))
        .finish();
    tracing::subscriber::with_default(subscriber, || transport.warn());
    let bytes = written.lock().unwrap().clone();
    String::from_utf8(bytes).unwrap()
}

#[test]
fn an_accepted_mode_warns_in_one_line_naming_the_key_and_the_mode() {
    let accepted = escaped(&format!(
        "postgres://app:{PASSWORD}@db.example.org/x?sslmode=require"
    ))
    .unwrap();
    let log = warned(&accepted);
    assert_eq!(1, log.lines().count(), "{log}");
    assert!(log.contains("WARN"), "{log}");
    assert!(log.contains("key=\"db.url\""), "{log}");
    assert!(log.contains("sslmode=\"require\""), "{log}");
    assert!(!log.contains(PASSWORD), "{log}");
    let unset = escaped("host=db.example.org").unwrap();
    assert!(warned(&unset).contains("sslmode=\"unset\""));
}

#[test]
fn a_verified_local_or_unjudged_transport_warns_nothing() {
    for transport in [Transport::Verified, Transport::Local, Transport::Unjudged] {
        assert_eq!("", warned(&transport), "{transport:?}");
    }
}

/// A log writer into a shared buffer.
struct Sink(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .map_err(|_poisoned| std::io::Error::other("the log buffer is poisoned"))?
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
