// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The transaction counter over verified TLS to the test PostgreSQL.
//!
//! The case turns TLS on in the test server: it writes a `localhost`
//! certificate signed by a CA of its own into the data directory with
//! `COPY ... TO PROGRAM`, the key readable by the server's user alone,
//! points `ssl_cert_file` and `ssl_key_file` at it and reloads the
//! configuration (PostgreSQL 18, the `pg_settings` view: the three take
//! the `sighup` context, set by a reload). Plain connections keep working, so
//! the other cases are unaffected. The TLS stays on in the test server.

use std::time::Duration;

use ferrohealth_perf::database::{DatabaseError, Transactions};
use ferrohealth_secret::secret_url::SecretUrl;
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};

use crate::support;

/// A CA and the `localhost` server certificate it signed, as PEM.
struct Authority {
    ca: String,
    server: String,
    key: String,
}

impl Authority {
    fn new() -> Self {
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
        Self {
            ca: ca.pem(),
            server: server.pem(),
            key: server_key.serialize_pem(),
        }
    }
}

async fn admin_client(admin: &str) -> tokio_postgres::Client {
    let (client, connection) = tokio_postgres::connect(admin, tokio_postgres::NoTls)
        .await
        .unwrap();
    tokio::spawn(connection);
    client
}

/// Writes `pem` to `path` on the server, one row per line, readable by the
/// server's user alone as PostgreSQL asks of a private key.
async fn write_server_file(client: &tokio_postgres::Client, path: &str, pem: &str) {
    let lines = pem
        .lines()
        .map(|line| {
            assert!(
                line.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+/=- ".contains(c))
            );
            format!("'{line}'")
        })
        .collect::<Vec<_>>()
        .join(",");
    client
        .batch_execute(&format!(
            "COPY (SELECT unnest(ARRAY[{lines}]::text[])) TO PROGRAM 'umask 077 && rm -f {path} && cat > {path}'"
        ))
        .await
        .unwrap();
}

/// Turns TLS on in the server at `admin` with `authority`'s certificate.
async fn enable_tls(admin: &str, authority: &Authority) {
    let client = admin_client(admin).await;
    let directory: String = client
        .query_one("SHOW data_directory", &[])
        .await
        .unwrap()
        .get(0);
    write_server_file(
        &client,
        &format!("{directory}/perf_tls.crt"),
        &authority.server,
    )
    .await;
    write_server_file(
        &client,
        &format!("{directory}/perf_tls.key"),
        &authority.key,
    )
    .await;
    for statement in [
        "ALTER SYSTEM SET ssl_cert_file = 'perf_tls.crt'",
        "ALTER SYSTEM SET ssl_key_file = 'perf_tls.key'",
        "ALTER SYSTEM SET ssl = on",
        "SELECT pg_reload_conf()",
    ] {
        client.batch_execute(statement).await.unwrap();
    }
}

/// `database` reached at `host` with `sslmode=verify-full` and the roots
/// in `ca`.
fn verified(database: &str, host: &str, ca: &std::path::Path) -> SecretUrl {
    let mut url = url::Url::parse(database).unwrap();
    url.set_host(Some(host)).unwrap();
    url.query_pairs_mut()
        .append_pair("sslmode", "verify-full")
        .append_pair("sslrootcert", ca.to_str().unwrap());
    SecretUrl::new(url.to_string())
}

#[tokio::test]
async fn the_counter_reaches_its_database_over_verified_tls_1_3() {
    let Some(admin) = support::database_url() else {
        return;
    };
    let authority = Authority::new();
    enable_tls(&admin, &authority).await;
    let files = tempfile::tempdir().unwrap();
    let ca = files.path().join("ca.pem");
    std::fs::write(&ca, &authority.ca).unwrap();
    let other = files.path().join("other.pem");
    std::fs::write(&other, Authority::new().ca).unwrap();
    let database = support::fresh_database(&admin).await;

    // The postmaster loads the TLS configuration on the reload's signal, so
    // the first connections may still find TLS off.
    let url = verified(&database, "localhost", &ca);
    let mut attempt = 0;
    let transactions = loop {
        match Transactions::connect(&url).await {
            Ok(transactions) => break transactions,
            Err(error) if attempt < 100 => {
                attempt += 1;
                drop(error);
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(error) => {
                panic!("no verified connection; the server's log names the cause: {error:?}")
            }
        }
    };
    transactions.count().await.unwrap();
    let client = admin_client(&admin).await;
    let row = client
        .query_one(
            "SELECT count(*), bool_and(s.ssl), min(s.version), max(s.version) \
             FROM pg_stat_ssl s JOIN pg_stat_activity a USING (pid) WHERE a.datname = $1",
            &[&transactions.name()],
        )
        .await
        .unwrap();
    assert_eq!(2, row.get::<_, i64>(0), "the reader and the watcher");
    assert_eq!(Some(true), row.get::<_, Option<bool>>(1));
    assert_eq!(Some("TLSv1.3"), row.get::<_, Option<&str>>(2));
    assert_eq!(Some("TLSv1.3"), row.get::<_, Option<&str>>(3));

    let wrong_host = Transactions::connect(&verified(&database, "127.0.0.1", &ca)).await;
    assert!(
        matches!(wrong_host, Err(DatabaseError::Connect { .. })),
        "the certificate names localhost alone"
    );
    let wrong_ca = Transactions::connect(&verified(&database, "localhost", &other)).await;
    assert!(
        matches!(wrong_ca, Err(DatabaseError::Connect { .. })),
        "another CA's roots refuse the chain"
    );
}
