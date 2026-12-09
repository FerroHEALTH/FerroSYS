// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The transaction counter over verified TLS to the test PostgreSQL.
//!
//! The test server speaks TLS 1.3 alone with a `localhost` certificate of a
//! development CA, and its `pg_hba.conf` admits only `hostssl` connections;
//! the superuser URL names that CA in `sslrootcert`.

use ferrohealth_perf::database::{DatabaseError, Transactions};
use ferrohealth_secret::secret_url::SecretUrl;
use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair};

use crate::support;

/// The PEM of a CA of its own, which signed nothing the server holds.
fn other_ca() -> String {
    let key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.self_signed(&key).unwrap().pem()
}

/// `database` with its host set to `host` and, when given, its
/// `sslrootcert` set to `roots`.
fn moved(database: &str, host: &str, roots: Option<&std::path::Path>) -> SecretUrl {
    let mut url = url::Url::parse(database).unwrap();
    url.set_host(Some(host)).unwrap();
    if let Some(roots) = roots {
        let pairs: Vec<(String, String)> = url
            .query_pairs()
            .map(|(name, value)| {
                let value = if name == "sslrootcert" {
                    roots.to_str().unwrap().to_owned()
                } else {
                    value.into_owned()
                };
                (name.into_owned(), value)
            })
            .collect();
        url.query_pairs_mut().clear().extend_pairs(pairs);
    }
    SecretUrl::new(url.to_string())
}

#[tokio::test]
async fn the_counter_reaches_its_database_over_verified_tls_1_3() {
    let Some(admin) = support::database_url() else {
        return;
    };
    let database = support::fresh_database(&admin).await;
    let transactions = Transactions::connect(&SecretUrl::new(&database))
        .await
        .unwrap();
    transactions.count().await.unwrap();
    let client = support::connect(&admin).await;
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

    let wrong_host = Transactions::connect(&moved(&database, "127.0.0.1", None)).await;
    assert!(
        matches!(wrong_host, Err(DatabaseError::Connect { .. })),
        "the certificate names localhost alone"
    );
    let files = tempfile::tempdir().unwrap();
    let other = files.path().join("other.pem");
    std::fs::write(&other, other_ca()).unwrap();
    let wrong_ca = Transactions::connect(&moved(&database, "localhost", Some(&other))).await;
    assert!(
        matches!(wrong_ca, Err(DatabaseError::Connect { .. })),
        "another CA's roots refuse the chain"
    );
}
