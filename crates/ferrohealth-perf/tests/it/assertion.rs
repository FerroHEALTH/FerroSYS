// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The client assertion of a request: a fresh one appended to every send's
//! form body (RFC 7523 §2.2) or sent in its `Authorization` header (CDS
//! Hooks 2.0, Trusting CDS Clients), against a server that verifies each
//! and records its `jti`, and the plans that are refused.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::{Arc, Mutex};

use aws_lc_rs::signature::{
    ECDSA_P256_SHA256_FIXED, ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, UnparsedPublicKey,
};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ferrohealth_perf::credentials::{CredentialError, Credentials, JWT_BEARER};
use ferrohealth_perf::load::{Endpoints, LoadOutcome, drive};
use ferrohealth_perf::plan::{Plan, PlanError};
use ferrohealth_perf::values::{Values, ValuesError};
use tokio::time::Instant;
use url::Url;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use crate::bindings::write;

const LOAD: &str = "[load]\nrate = 10.0\nwarmup_secs = 0\nduration_secs = 2\n";

/// A token endpoint that verifies every client assertion against the client
/// key and records its `jti`: `200` for a valid one, `401` for any other.
#[derive(Clone)]
struct AssertionChecker {
    public: Vec<u8>,
    jtis: Arc<Mutex<BTreeSet<String>>>,
    refusals: Arc<Mutex<Vec<String>>>,
    // NOTE: no specification governs this: our own design; wiremock names the request URL without its host, so the checker holds the server's base.
    base: String,
    /// Whether the assertion comes as `Authorization: Bearer` in place of
    /// the form fields.
    bearer: bool,
}

impl AssertionChecker {
    fn new(public: Vec<u8>, base: String, bearer: bool) -> Self {
        Self {
            public,
            jtis: Arc::new(Mutex::new(BTreeSet::new())),
            refusals: Arc::new(Mutex::new(Vec::new())),
            base,
            bearer,
        }
    }

    /// The assertion `request` carries, checked against where it should be.
    fn jwt(&self, request: &Request) -> Result<String, String> {
        if self.bearer {
            if request.body != HOOK.as_bytes() {
                return Err("the request's own body is changed".to_owned());
            }
            let value = request
                .headers
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                .ok_or("no authorization header")?;
            return value
                .strip_prefix("Bearer ")
                .map(str::to_owned)
                .ok_or(format!("not a Bearer token: {value}"));
        }
        let form: Vec<(String, String)> = url::form_urlencoded::parse(&request.body)
            .into_owned()
            .collect();
        let field = |name: &str| {
            form.iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
                .ok_or(format!("no {name}"))
        };
        if field("grant_type")? != "client_credentials" || field("scope")? != "system/Patient.rs" {
            return Err("the request's own fields are lost".to_owned());
        }
        if field("client_assertion_type")? != JWT_BEARER {
            return Err("another client_assertion_type".to_owned());
        }
        field("client_assertion")
    }

    #[expect(
        clippy::disallowed_types,
        reason = "the test's fixtures and wire assertions are JSON"
    )]
    fn check(&self, request: &Request) -> Result<(), String> {
        let jwt = self.jwt(request)?;
        let [head, claims, signature]: [&str; 3] = jwt
            .split('.')
            .collect::<Vec<_>>()
            .try_into()
            .map_err(|_parts| "not three parts".to_owned())?;
        let decode = |part: &str| -> Result<serde_json::Value, String> {
            let bytes = URL_SAFE_NO_PAD.decode(part).map_err(|e| e.to_string())?;
            serde_json::from_slice(&bytes).map_err(|e| e.to_string())
        };
        let (head, body) = (decode(head)?, decode(claims)?);
        if head["alg"] != "ES256" || head["typ"] != "JWT" || head["kid"] != "perf-1" {
            return Err(format!("header {head}"));
        }
        let signature = URL_SAFE_NO_PAD
            .decode(signature)
            .map_err(|e| e.to_string())?;
        let signed = jwt.rsplit_once('.').map_or_default(|(input, _)| input);
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &self.public)
            .verify(signed.as_bytes(), &signature)
            .map_err(|_bad| "the signature does not verify".to_owned())?;
        let audience = format!("{}{}", self.base, request.url.path());
        if body["iss"] != "perf-backend"
            || body["sub"] != "perf-backend"
            || body["aud"] != audience.as_str()
        {
            return Err(format!("claims {body} against {audience}"));
        }
        let now = jiff::Timestamp::now().as_second();
        let (iat, exp) = (
            body["iat"].as_i64().unwrap_or_default(),
            body["exp"].as_i64().unwrap_or_default(),
        );
        // NOTE: SMART App Launch 2.2.0, Client Authentication: Asymmetric: exp no more than five minutes ahead.
        if (now - iat).abs() > 5 || exp <= now || exp - iat > 300 {
            return Err(format!("times {body}"));
        }
        let jti = body["jti"].as_str().unwrap_or_default().to_owned();
        if jti.is_empty() || !self.jtis.lock().unwrap().insert(jti) {
            return Err("a jti is missing or spent twice".to_owned());
        }
        Ok(())
    }
}

impl Respond for AssertionChecker {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        match self.check(request) {
            Ok(()) => ResponseTemplate::new(200),
            Err(reason) => {
                self.refusals.lock().unwrap().push(reason.clone());
                ResponseTemplate::new(401).set_body_string(reason)
            }
        }
    }
}

/// A fresh P-256 key: its PKCS#8 PEM and its public point.
fn p256() -> (String, Vec<u8>) {
    let document = EcdsaKeyPair::generate_pkcs8(
        &ECDSA_P256_SHA256_FIXED_SIGNING,
        &aws_lc_rs::rand::SystemRandom::new(),
    )
    .unwrap();
    let pair =
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, document.as_ref()).unwrap();
    let pem = format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
        STANDARD.encode(document.as_ref())
    );
    (
        pem,
        aws_lc_rs::signature::KeyPair::public_key(&pair)
            .as_ref()
            .to_vec(),
    )
}

const FORM: &str = "headers = { content-type = \"application/x-www-form-urlencoded\" }\n";

/// The body of a CDS Hooks call, sent unchanged beside its header assertion.
const HOOK: &str =
    r#"{"hook":"patient-view","hookInstance":"d1577c69-dfbe-44ad-ba6d-3e05e953b2ea"}"#;

#[tokio::test(flavor = "multi_thread")]
async fn every_send_carries_a_fresh_client_assertion_that_verifies() {
    let request = "group = \"token\"\nmethod = \"POST\"\npath = \"/token\"\nstatus = 200\n\
         body = 'grant_type=client_credentials&scope=system%2FPatient.rs'\n";
    each_send_verifies(&format!("{request}{FORM}"), "", false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn every_cds_hooks_call_carries_a_fresh_bearer_assertion_that_verifies() {
    let request = format!(
        "group = \"cds\"\nmethod = \"POST\"\npath = \"/cds-services/patient-greeting\"\n\
         status = 200\nbody = '{HOOK}'\nheaders = {{ content-type = \"application/json\" }}\n"
    );
    each_send_verifies(&request, ", header = \"authorization\"", true).await;
}

/// Drives `request` with a client assertion whose table ends in `extra`
/// against a checker that verifies every send.
async fn each_send_verifies(request: &str, extra: &str, bearer: bool) {
    let server = MockServer::start().await;
    let (pem, public) = p256();
    let checker = AssertionChecker::new(public, server.uri(), bearer);
    Mock::given(wiremock::matchers::any())
        .respond_with(checker.clone())
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let key = write(dir.path(), "client.pem", &pem);
    let text = format!(
        "{LOAD}[[requests]]\n{request}\
         client_assertion = {{ client_id = \"perf-backend\", key_file = '{key}', kid = \"perf-1\"{extra} }}\n"
    );
    let plan_path = write(dir.path(), "plan.toml", &text);
    let plan = Plan::read(Path::new(&plan_path)).unwrap();
    let outcome = drive_against(&plan, &server).await;
    assert!(
        outcome.failures.is_empty(),
        "{:?}: {:?}",
        outcome.failures,
        checker.refusals.lock().unwrap().first()
    );
    assert_eq!(20, outcome.sent);
    assert_eq!(
        20,
        checker.jtis.lock().unwrap().len(),
        "a new jti for every send"
    );
}

/// Drives `plan` once against `server`, signing with the keys it names.
async fn drive_against(plan: &Plan, server: &MockServer) -> LoadOutcome {
    drive(
        plan,
        &Endpoints::new(plan, Url::parse(&server.uri()).unwrap(), None).unwrap(),
        &reqwest::Client::new(),
        &Credentials::load(plan).unwrap(),
        Instant::now(),
        0,
    )
    .await
    .unwrap()
}

/// A plan whose one token request signs with the key at `key_file`.
fn token_plan(key_file: &str) -> String {
    format!(
        "{LOAD}[[requests]]\ngroup = \"token\"\nmethod = \"POST\"\npath = \"/token\"\nstatus = 200\n\
         body = 'grant_type=client_credentials&scope=system%2FPatient.rs'\n{FORM}\
         client_assertion = {{ client_id = \"perf-backend\", key_file = '{key_file}', kid = \"perf-1\" }}\n"
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn each_arm_signs_with_the_key_its_values_name() {
    let dir = tempfile::tempdir().unwrap();
    let keys: Vec<(&str, Vec<u8>)> = ["base", "head"]
        .into_iter()
        .map(|arm| {
            let (pem, public) = p256();
            write(dir.path(), &format!("client-{arm}.pem"), &pem);
            (arm, public)
        })
        .collect();
    let arm_key = dir.path().join("client-@ARM@.pem").display().to_string();
    let plan_path = write(dir.path(), "plan.toml", &token_plan(&arm_key));
    let plan = Plan::read(Path::new(&plan_path))
        .expect("a per-arm key path is read with its arm's values");
    for (arm, _) in &keys {
        let filled = Values::parse(&[format!("ARM={arm}")])
            .unwrap()
            .fill_plan(&plan)
            .unwrap();
        for (other, other_public) in &keys {
            let server = MockServer::start().await;
            let checker = AssertionChecker::new(other_public.clone(), server.uri(), false);
            Mock::given(wiremock::matchers::any())
                .respond_with(checker.clone())
                .mount(&server)
                .await;
            let outcome = drive_against(&filled, &server).await;
            assert_eq!(20, outcome.sent);
            if arm == other {
                assert!(
                    outcome.failures.is_empty(),
                    "{arm}: {:?}",
                    checker.refusals.lock().unwrap().first()
                );
            } else {
                assert!(
                    !outcome.failures.is_empty(),
                    "the {arm} arm signs with its own key, never the {other} arm's"
                );
            }
        }
    }
}

#[test]
fn an_arm_key_that_is_missing_or_unreadable_after_filling_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (pem, _) = p256();
    write(dir.path(), "client-mismatch.pem", &pem);
    write(dir.path(), "client-junk.pem", "nothing here\n");
    let arm_key = dir.path().join("client-@ARM@.pem").display().to_string();
    let plan = token_plan(&arm_key);
    let mismatch = plan.replace(
        "kid = \"perf-1\"",
        "kid = \"perf-1\", algorithm = \"RS256\"",
    );
    let read =
        |name: &str, text: &str| Plan::read(Path::new(&write(dir.path(), name, text))).unwrap();
    let (plan, mismatch) = (read("plan.toml", &plan), read("mismatch.toml", &mismatch));
    let fill = |plan: &Plan, arm: &str| {
        Values::parse(&[format!("ARM={arm}")])
            .unwrap()
            .fill_plan(plan)
    };
    let body = pem
        .lines()
        .find(|line| !line.starts_with("-----"))
        .unwrap()
        .to_owned();
    for (plan, arm) in [(&plan, "absent"), (&plan, "junk"), (&mismatch, "mismatch")] {
        let error = fill(plan, arm).expect_err(arm);
        let ValuesError::Plan(PlanError::Credential(
            CredentialError::Read { what, .. } | CredentialError::Parse { what, .. },
        )) = &error
        else {
            panic!("{arm}: {error:?}");
        };
        let mut shown = format!("{error} {error:?}");
        let mut cause: Option<&dyn std::error::Error> = std::error::Error::source(&error);
        while let Some(next) = cause {
            write!(shown, " {next} {next:?}").unwrap();
            cause = next.source();
        }
        assert_eq!("client_assertion.key_file", *what, "{arm}");
        assert!(
            shown.contains("client_assertion.key_file"),
            "{arm}: {shown}"
        );
        assert!(
            !shown.contains(&body),
            "{arm} prints no key material: {shown}"
        );
    }
    assert!(
        fill(&plan, "mismatch").is_ok(),
        "the arm's key read after filling"
    );
}

#[test]
fn a_client_assertion_plan_that_cannot_be_used_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (pem, _) = p256();
    let key = write(dir.path(), "client.pem", &pem);
    let not_a_key = write(dir.path(), "not-a-key.pem", "nothing here\n");
    let request = |headers: &str, table: &str| {
        format!(
            "{LOAD}[[requests]]\ngroup = \"token\"\nmethod = \"POST\"\npath = \"/token\"\nstatus = 200\n\
             body = 'grant_type=client_credentials'\n{headers}client_assertion = {table}\n"
        )
    };
    let read = |text: String| Plan::read(Path::new(&write(dir.path(), "plan.toml", &text)));
    let no_form = request("", &format!("{{ client_id = \"c\", key_file = '{key}' }}"));
    assert!(
        matches!(read(no_form), Err(PlanError::Invalid(reason)) if reason.contains("content-type")),
        "a body that is not a form"
    );
    let header = format!("{{ client_id = \"c\", key_file = '{key}', header = \"authorization\" }}");
    assert!(
        read(request("", &header)).is_ok(),
        "a header assertion needs no form body"
    );
    let twice = request("headers = { Authorization = \"Bearer x\" }\n", &header);
    assert!(
        matches!(read(twice), Err(PlanError::Invalid(reason)) if reason.contains("also one of")),
        "the header is also one of the request's own"
    );
    let bad_name = request(
        "",
        &format!("{{ client_id = \"c\", key_file = '{key}', header = \"not a name\" }}"),
    );
    assert!(
        matches!(read(bad_name), Err(PlanError::Invalid(_))),
        "a header that is no field name"
    );
    let no_client = request(FORM, &format!("{{ client_id = \"\", key_file = '{key}' }}"));
    assert!(
        matches!(read(no_client), Err(PlanError::Invalid(_))),
        "no client id"
    );
    for table in [
        format!("{{ client_id = \"c\", key_file = '{not_a_key}' }}"),
        format!(
            "{{ client_id = \"c\", key_file = '{}' }}",
            dir.path().join("absent.pem").display()
        ),
        format!("{{ client_id = \"c\", key_file = '{key}', algorithm = \"RS256\" }}"),
        format!("{{ client_id = \"c\", key_file = '{key}', algorithm = \"RS256\" }}"),
    ] {
        assert!(
            matches!(read(request(FORM, &table)), Err(PlanError::Credential(_))),
            "{table}"
        );
    }
}
