// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The plan a product commits, `perf/plan.toml`: the idle limits, the load
//! settings and the request set.
//!
//! Every table and key is optional except the request set, and an unknown
//! key is refused, so a misspelt limit never falls back to a default
//! unnoticed. No specification governs the format: our own design.
//!
//! ```toml
//! [idle]
//! duration_secs = 60
//! max_cpu_percent = 2.0
//! max_transactions_per_second = 5.0
//!
//! [load]
//! rate = 50.0
//! warmup_secs = 10
//! duration_secs = 60
//!
//! [tolerance]
//! latency = 0.25
//!
//! [[requests]]
//! group = "metadata"
//! method = "GET"
//! path = "/fhir/metadata"
//! status = 200
//!
//! [[requests]]
//! group = "create"
//! method = "POST"
//! path = "/fhir/Patient"
//! status = 201
//! body = '{"resourceType":"Patient"}'
//! headers = { content-type = "application/fhir+json" }
//!
//! [mllp]
//! address = "127.0.0.1:2575"
//!
//! [[messages]]
//! group = "iti-8"
//! file = "perf/messages/a01.hl7"
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ferrohealth_config::tls::TlsClientSection;
use ferrohealth_config::tls::TlsVersion;
use http::{HeaderName, HeaderValue, Method, StatusCode};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::baseline::Tolerances;
use crate::template::{TemplateError, Templates, Var};

/// The plan file, parsed and checked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    /// The idle phase and its absolute limits.
    #[serde(default)]
    pub idle: IdleSettings,
    /// The load phase.
    #[serde(default)]
    pub load: LoadSettings,
    /// The tolerance of each metric kind an A/B run judges the head over
    /// the base with; a run against a baseline takes the entry's own.
    #[serde(default)]
    pub tolerance: Tolerances,
    /// The HTTP request set, sent in order and round again for every
    /// arrival, before the messages.
    #[serde(default)]
    pub requests: Vec<Request>,
    /// The MLLP listener the messages go to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mllp: Option<MllpSettings>,
    /// The HL7 v2 messages, sent over MLLP after the requests in each round.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub messages: Vec<Hl7Message>,
    /// The per-arrival variables the requests and messages name, by name
    /// ([`crate::template`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub vars: BTreeMap<String, Var>,
}

/// The MLLP listener the plan's messages go to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MllpSettings {
    /// The listener, `host:port`; a run's command line may name another.
    pub address: Option<String>,
    /// Whether the listener speaks TLS, with `[load] client_identity_file`
    /// and `trust_roots_file` as the HTTP requests take them.
    pub tls: bool,
    /// The name the listener's certificate is verified against; the host of
    /// the address by default.
    pub server_name: Option<String>,
}

/// One HL7 v2 message of the set, sent over MLLP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hl7Message {
    /// The group its latency is recorded under, as for a request.
    pub group: String,
    /// The file holding the message, read when the plan is.
    pub file: PathBuf,
}

/// The idle phase: no request is sent, and the server must do close to
/// nothing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IdleSettings {
    /// How long the phase measures, in seconds.
    pub duration_secs: u64,
    /// The highest CPU time of the server, as a percentage of one core.
    pub max_cpu_percent: f64,
    /// The most committed and rolled-back transactions per second of the
    /// database.
    pub max_transactions_per_second: f64,
    /// How long the tool waits before the phase, so the statistics of
    /// earlier work reach `pg_stat_database` first, in seconds.
    pub settle_secs: u64,
}

impl Default for IdleSettings {
    fn default() -> Self {
        Self {
            duration_secs: 60,
            max_cpu_percent: 2.0,
            max_transactions_per_second: 5.0,
            // NOTE: PostgreSQL 18 source, pgstat.h PGSTAT_IDLE_INTERVAL: an idle backend
            // flushes its pending statistics within 10 s.
            settle_secs: 11,
        }
    }
}

/// The load phase: an open-loop arrival schedule at a fixed rate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LoadSettings {
    /// The arrivals per second.
    pub rate: f64,
    /// How long the warm-up runs before measuring, in seconds.
    pub warmup_secs: u64,
    /// How long the phase measures after the warm-up, in seconds.
    pub duration_secs: u64,
    /// The most requests outstanding at once.
    pub max_in_flight: u32,
    /// How long one arrival may wait for an in-flight slot before the run
    /// stops as saturated, in milliseconds.
    pub saturation_ms: u64,
    /// How long one request may take before it counts as failed, in
    /// milliseconds.
    pub timeout_ms: u64,
    /// The p99 of the generator's own lag above which the run is refused,
    /// in milliseconds; when absent, half the interval between two
    /// arrivals ([`LoadSettings::lag_bound_ms`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_lag_ms: Option<u64>,
    /// How often the server's memory is sampled for its peak, in
    /// milliseconds.
    pub sample_ms: u64,
    /// How long the tool waits after the phase before it reads the
    /// transaction count, in seconds.
    pub settle_secs: u64,
    /// The ratio of p99 to p50 above which every request group at once
    /// marks a stalled runner, refused as unsteady; above one.
    pub stall_ratio: f64,
    /// A PEM file of a certificate chain and its private key, presented on
    /// every TLS connection to the target (RFC 8705 §3).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_identity_file: Option<PathBuf>,
    /// A PEM file of the roots that verify an `https` target, beside the
    /// platform's; a target whose chain reaches one is cleared for
    /// revocation before the load phase.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trust_roots_file: Option<PathBuf>,
    /// A PEM file of roots beside the platform's whose PKI publishes no
    /// revocation service, trusted with no revocation check.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trust_roots_without_revocation_file: Option<PathBuf>,
    /// The oldest TLS version the load client and the MLLP sender speak:
    /// `"1.3"` unless lowered to `"1.2"`, as for every FerroHEALTH outbound
    /// TLS table.
    pub min_version: TlsVersion,
    /// The seed of the per-arrival variables' sequences
    /// ([`crate::template`]); one seed sends the same values again.
    pub seed: u64,
}

impl Default for LoadSettings {
    fn default() -> Self {
        Self {
            rate: 50.0,
            warmup_secs: 10,
            duration_secs: 60,
            max_in_flight: 256,
            saturation_ms: 5_000,
            timeout_ms: 10_000,
            max_lag_ms: None,
            sample_ms: 100,
            settle_secs: 11,
            // NOTE: no specification governs this: our own design; a healthy run's p99 was 1.5 to 3 times its p50, a stalled 9V74 runner's 20 to 60 times.
            stall_ratio: 10.0,
            client_identity_file: None,
            trust_roots_file: None,
            trust_roots_without_revocation_file: None,
            min_version: TlsVersion::default(),
            seed: 0,
        }
    }
}

impl LoadSettings {
    /// The outbound TLS table the client identity, the trust roots and the
    /// oldest version make, as `ferrohealth-server` reads it.
    #[must_use]
    pub fn tls(&self) -> TlsClientSection {
        TlsClientSection {
            client_identity_file: self.client_identity_file.clone(),
            trust_roots_file: self.trust_roots_file.clone(),
            trust_roots_without_revocation_file: self.trust_roots_without_revocation_file.clone(),
            min_version: self.min_version,
            ..TlsClientSection::default()
        }
    }

    /// The p99 of the generator's own lag above which a phase is refused,
    /// in milliseconds: the plan's `max_lag_ms`, or else half the interval
    /// between two arrivals, `500 / rate`, in whole milliseconds and at
    /// least one.
    ///
    /// Every latency is timed from the arrival's intended instant, so the
    /// lag is charged to the server and hides nothing from it; the bound
    /// keeps the arrival process the plan's. An arrival less than half an
    /// interval late still comes after the one before it and before the
    /// next, at least half an interval from each, and in an A/B pair, whose
    /// arms are half an interval apart, before the other arm's next one, so
    /// the servers keep taking turns. At the default 50 per second that is
    /// 10 ms. No specification governs this: our own design (#357).
    #[must_use]
    pub fn lag_bound_ms(&self) -> u64 {
        self.max_lag_ms.unwrap_or_else(|| {
            let half = Duration::try_from_secs_f64(0.5 / self.rate).unwrap_or(Duration::MAX);
            u64::try_from(half.as_millis()).unwrap_or(u64::MAX).max(1)
        })
    }

    /// The warm-up.
    #[must_use]
    pub fn warmup(&self) -> Duration {
        Duration::from_secs(self.warmup_secs)
    }

    /// The measured window.
    #[must_use]
    pub fn duration(&self) -> Duration {
        Duration::from_secs(self.duration_secs)
    }
}

/// One request of the set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// The group its latency is recorded under: lower-case letters, digits,
    /// `-` and `_`.
    pub group: String,
    /// The HTTP method.
    pub method: String,
    /// The path and query below the base URL, starting with `/`.
    pub path: String,
    /// The status the server must answer.
    pub status: u16,
    /// The body sent, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// Header fields sent with it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// A P-256, P-384 or ML-DSA private key in PEM that signs a fresh
    /// `DPoP` proof for every send of this request (RFC 9449 §4, RFC 9964);
    /// its bearer token, if any, goes out under the `DPoP` scheme.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dpop_key_file: Option<PathBuf>,
    /// The client assertion signed fresh for every send of this request:
    /// appended to its form body as a `private_key_jwt` (RFC 7523 §2.2), or
    /// sent in the table's `header` under the `Bearer` scheme.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_assertion: Option<ClientAssertion>,
}

/// The `client_assertion` table of a request: who the assertion names and
/// the key that signs it (RFC 7523 §3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientAssertion {
    /// The client id, the assertion's `iss` and `sub`.
    pub client_id: String,
    /// The private key in PEM that signs it, read by `ferrohealth-smart`'s
    /// `AssertionKey`: EC, RSA, Ed25519 or ML-DSA. It may hold a per-arm value,
    /// `@NAME@`, so each arm of an A/B run signs with its own key.
    pub key_file: PathBuf,
    /// The assertion's `aud`; the request's URL without query or fragment,
    /// its token endpoint, when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audience: Option<String>,
    /// The `kid` of its header; the key's RFC 7638 thumbprint when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kid: Option<String>,
    /// The JWS algorithm; the key's own when unset (an RSA key signs RS384).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub algorithm: Option<String>,
    /// The header's `typ`: `JWT` when unset, as SMART App Launch 2.2.0
    /// (Client Authentication: Asymmetric) has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typ: Option<String>,
    /// The header field the assertion is sent in as `Bearer <JWT>`, in place
    /// of the form body: `authorization` for a CDS Hooks 2.0 service
    /// (Trusting CDS Clients).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
}

/// The media type of the form body a client assertion is appended to.
const FORM: &str = "application/x-www-form-urlencoded";

/// The `typ` of a client assertion when its table names none.
pub const ASSERTION_TYP: &str = "JWT";

/// A plan file that cannot be read or is refused.
#[derive(Debug, Error)]
pub enum PlanError {
    /// The file could not be read.
    #[error("cannot read the plan {path}")]
    Read {
        /// The file.
        path: String,
        /// The cause.
        #[source]
        source: std::io::Error,
    },
    /// The file is not a plan.
    #[error("the plan {path} does not parse")]
    Parse {
        /// The file.
        path: String,
        /// The cause.
        #[source]
        source: toml::de::Error,
    },
    /// A value the plan holds is refused.
    #[error("the plan is refused: {0}")]
    Invalid(String),
    /// A credential file the plan names cannot be used.
    #[error("the plan is refused: a credential file cannot be used")]
    Credential(#[from] crate::credentials::CredentialError),
    /// An HL7 v2 message file the plan names cannot be used.
    #[error("the plan is refused: an HL7 v2 message cannot be used")]
    Message(#[from] crate::mllp::MllpError),
    /// A variable of the plan cannot be used.
    #[error("the plan is refused: a variable cannot be used")]
    Template(#[from] TemplateError),
}

impl Plan {
    /// Reads and checks the plan at `path`.
    ///
    /// # Errors
    ///
    /// [`PlanError::Read`] when the file cannot be read, [`PlanError::Parse`]
    /// when it is not a plan, [`PlanError::Invalid`] for a value
    /// [`Plan::parse`] refuses, [`PlanError::Credential`] for a credential
    /// file that cannot be read or parsed, and [`PlanError::Message`] for an
    /// HL7 v2 message file that cannot be read or holds no MSH-10, and
    /// [`PlanError::Template`] for a data file that cannot be used, a
    /// placeholder of a message file that names no variable, or a variable
    /// nothing names.
    pub fn read(path: &Path) -> Result<Self, PlanError> {
        let shown = path.display().to_string();
        let text = std::fs::read_to_string(path).map_err(|source| PlanError::Read {
            path: shown.clone(),
            source,
        })?;
        let plan = Self::parse(&text).map_err(|error| match error {
            PlanError::Parse { source, .. } => PlanError::Parse {
                path: shown,
                source,
            },
            other => other,
        })?;
        // NOTE: no specification governs this: our own design (#680); a key file named per arm is read when its arm's values fill the plan.
        if plan.names_arm_key() {
            crate::credentials::Credentials::transport(&plan)?;
        } else {
            crate::credentials::Credentials::load(&plan)?;
        }
        // NOTE: no specification governs this: our own design (#658); a data file named per arm is read when its arm's values fill the plan.
        if !plan.names_arm_data() {
            plan.compile_templates()?;
        }
        Ok(plan)
    }

    /// Whether a request's `client_assertion.key_file` holds a per-arm
    /// value, `@NAME@`.
    pub(crate) fn names_arm_key(&self) -> bool {
        self.requests.iter().any(|request| {
            request.client_assertion.as_ref().is_some_and(|table| {
                table
                    .key_file
                    .to_str()
                    .is_some_and(|path| !crate::values::placeholders(path.as_bytes()).is_empty())
            })
        })
    }

    /// Whether a `file` variable's path holds a per-arm value, `@NAME@`.
    pub(crate) fn names_arm_data(&self) -> bool {
        self.vars.values().any(|var| match var {
            Var::File(file) => file
                .path
                .to_str()
                .is_some_and(|path| !crate::values::placeholders(path.as_bytes()).is_empty()),
            _ => false,
        })
    }

    /// Reads the message and data files and compiles the variables against
    /// every place that names them.
    pub(crate) fn compile_templates(&self) -> Result<(), PlanError> {
        let messages = self
            .messages
            .iter()
            .map(|message| crate::mllp::Message::read(&message.file))
            .collect::<Result<Vec<_>, _>>()?;
        Templates::compile(self, &messages.iter().collect::<Vec<_>>())?;
        Ok(())
    }

    /// Parses and checks a plan.
    ///
    /// # Errors
    ///
    /// [`PlanError::Parse`] for text that is not a plan, and
    /// [`PlanError::Invalid`] for an empty request set, a bad request, a
    /// rate that is not finite and positive, a zero measured window or
    /// in-flight budget, a limit that is negative or not finite, a bad
    /// variable, or a placeholder of a request that names no variable.
    pub fn parse(text: &str) -> Result<Self, PlanError> {
        let plan: Self = toml::from_str(text).map_err(|source| PlanError::Parse {
            path: String::from("<text>"),
            source,
        })?;
        plan.check()?;
        Ok(plan)
    }

    pub(crate) fn check(&self) -> Result<(), PlanError> {
        let invalid = |text: String| Err(PlanError::Invalid(text));
        if self.requests.is_empty() && self.messages.is_empty() {
            return invalid("the request set is empty".to_owned());
        }
        let load = &self.load;
        if !(load.rate.is_finite() && load.rate > 0.0) {
            return invalid(format!(
                "load.rate must be finite and positive, not {}",
                load.rate
            ));
        }
        if load.duration_secs == 0 {
            return invalid("load.duration_secs must be at least 1".to_owned());
        }
        if !(load.stall_ratio.is_finite() && load.stall_ratio > 1.0) {
            return invalid(format!(
                "load.stall_ratio must be finite and above 1, not {}",
                load.stall_ratio
            ));
        }
        if load.max_in_flight == 0 || load.sample_ms == 0 || load.timeout_ms == 0 {
            return invalid(
                "load.max_in_flight, load.sample_ms and load.timeout_ms must be at least 1"
                    .to_owned(),
            );
        }
        let idle = &self.idle;
        for (name, limit) in [
            ("idle.max_cpu_percent", idle.max_cpu_percent),
            (
                "idle.max_transactions_per_second",
                idle.max_transactions_per_second,
            ),
        ] {
            if !(limit.is_finite() && limit >= 0.0) {
                return invalid(format!(
                    "{name} must be finite and not negative, not {limit}"
                ));
            }
        }
        if idle.duration_secs == 0 {
            return invalid("idle.duration_secs must be at least 1".to_owned());
        }
        self.tolerance.check().map_err(PlanError::Invalid)?;
        for (name, var) in &self.vars {
            crate::template::check_name(name)
                .and_then(|()| var.check())
                .map_err(|reason| PlanError::Invalid(format!("vars.{name}: {reason}")))?;
        }
        for (index, request) in self.requests.iter().enumerate() {
            request
                .check(&self.vars)
                .map_err(|reason| PlanError::Invalid(format!("request {index}: {reason}")))?;
        }
        for (index, message) in self.messages.iter().enumerate() {
            check_group(&message.group)
                .map_err(|reason| PlanError::Invalid(format!("message {index}: {reason}")))?;
        }
        Ok(())
    }

    /// The request groups, sorted and without repeats.
    #[must_use]
    pub fn groups(&self) -> Vec<String> {
        let mut groups: Vec<String> = self
            .requests
            .iter()
            .map(|r| r.group.clone())
            .chain(self.messages.iter().map(|m| m.group.clone()))
            .collect();
        groups.sort();
        groups.dedup();
        groups
    }
}

/// Checks a group name: lower-case letters, digits, `-` and `_`.
fn check_group(group: &str) -> Result<(), String> {
    let group_ok = !group.is_empty()
        && group
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if group_ok {
        Ok(())
    } else {
        Err(format!(
            "group {group:?} must be lower-case letters, digits, '-' and '_'"
        ))
    }
}

impl Request {
    fn check(&self, vars: &BTreeMap<String, Var>) -> Result<(), String> {
        check_group(&self.group)?;
        self.method()?;
        if !self.path.starts_with('/') {
            return Err(format!("path {:?} must start with '/'", self.path));
        }
        self.expected()?;
        let placeholders = |text: &str| crate::template::check_placeholders(text, vars);
        placeholders(&self.path)?;
        for (name, value) in &self.headers {
            HeaderName::try_from(name.as_str())
                .map_err(|error| format!("header name {name:?}: {error}"))?;
            HeaderValue::try_from(value.as_str())
                .map_err(|error| format!("the value of header {name:?}: {error}"))?;
            placeholders(value)?;
        }
        if let Some(body) = &self.body {
            placeholders(body)?;
        }
        if let Some(assertion) = &self.client_assertion {
            if let Some(header) = &assertion.header {
                HeaderName::try_from(header.as_str())
                    .map_err(|error| format!("client_assertion.header {header:?}: {error}"))?;
                if self
                    .headers
                    .keys()
                    .any(|name| name.eq_ignore_ascii_case(header))
                {
                    return Err(format!(
                        "client_assertion.header {header:?} is also one of the request's headers"
                    ));
                }
            } else if !self.headers.iter().any(|(name, value)| {
                name.eq_ignore_ascii_case("content-type")
                    && value
                        .split(';')
                        .next()
                        .is_some_and(|media| media.trim().eq_ignore_ascii_case(FORM))
            }) {
                return Err(format!(
                    "client_assertion needs a content-type header of {FORM}, the body it is appended to, or a header to go in"
                ));
            }
            if assertion.client_id.is_empty() {
                return Err(String::from("client_assertion.client_id must not be empty"));
            }
        }
        Ok(())
    }

    /// The method, parsed.
    ///
    /// # Errors
    ///
    /// The reason, when the method is not an HTTP token.
    pub fn method(&self) -> Result<Method, String> {
        Method::from_bytes(self.method.as_bytes())
            .map_err(|error| format!("method {:?}: {error}", self.method))
    }

    /// The expected status, parsed.
    ///
    /// # Errors
    ///
    /// The reason, when the status is outside 100 to 599.
    pub fn expected(&self) -> Result<StatusCode, String> {
        StatusCode::from_u16(self.status)
            .ok()
            .filter(|status| (100..600).contains(&status.as_u16()))
            .ok_or_else(|| format!("status {} must lie in 100 to 599", self.status))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: &str =
        "[[requests]]\ngroup = \"read\"\nmethod = \"GET\"\npath = \"/x\"\nstatus = 200\n";

    #[test]
    fn a_plan_of_one_request_takes_every_default() {
        let plan = Plan::parse(ONE).unwrap();
        assert_eq!(IdleSettings::default(), plan.idle);
        assert_eq!(LoadSettings::default(), plan.load);
        assert_eq!(vec!["read".to_owned()], plan.groups());
        assert_eq!(Method::GET, plan.requests[0].method().unwrap());
    }

    #[test]
    fn the_defaults_are_the_issue_s_limits() {
        let idle = IdleSettings::default();
        assert_eq!(60, idle.duration_secs);
        assert!(
            (idle.max_cpu_percent - 2.0).abs() < f64::EPSILON,
            "2 % of one core"
        );
        assert!(
            (idle.max_transactions_per_second - 5.0).abs() < f64::EPSILON,
            "5/s"
        );
    }

    #[test]
    fn the_lag_bound_is_half_an_interval_unless_the_plan_names_one() {
        let at = |rate, max_lag_ms| {
            LoadSettings {
                rate,
                max_lag_ms,
                ..LoadSettings::default()
            }
            .lag_bound_ms()
        };
        assert_eq!(10, at(50.0, None), "the 10 ms of 0.8.0 at the default rate");
        assert_eq!(25, at(20.0, None));
        assert_eq!(16, at(30.0, None), "whole milliseconds, rounded down");
        assert_eq!(1, at(2_000.0, None), "at least one");
        assert_eq!(100, at(5.0, None));
        assert_eq!(10, at(20.0, Some(10)), "the plan's own bound");
    }

    #[test]
    fn an_unknown_key_is_refused() {
        let text = format!("[idle]\nmax_cpu = 3.0\n{ONE}");
        assert!(matches!(Plan::parse(&text), Err(PlanError::Parse { .. })));
    }

    #[test]
    fn the_oldest_tls_version_is_1_3_unless_lowered_to_1_2() {
        assert_eq!(
            TlsVersion::Tls13,
            Plan::parse(ONE).unwrap().load.min_version
        );
        let text = format!("[load]\nmin_version = \"1.2\"\n{ONE}");
        let plan = Plan::parse(&text).unwrap();
        assert_eq!(TlsVersion::Tls12, plan.load.tls().min_version);
        let text = format!("[load]\nmin_version = \"1.1\"\n{ONE}");
        assert!(matches!(Plan::parse(&text), Err(PlanError::Parse { .. })));
    }

    #[test]
    fn a_stall_ratio_of_one_or_less_is_refused() {
        for ratio in ["1.0", "0.5", "inf"] {
            let text = format!("[load]\nstall_ratio = {ratio}\n{ONE}");
            assert!(
                matches!(Plan::parse(&text), Err(PlanError::Invalid(reason)) if reason.contains("stall_ratio")),
                "{ratio}"
            );
        }
        let text = format!("[load]\nstall_ratio = 6.0\n{ONE}");
        assert!((Plan::parse(&text).unwrap().load.stall_ratio - 6.0).abs() < f64::EPSILON);
    }

    #[test]
    fn a_tolerance_takes_the_defaults_and_refuses_a_bad_value() {
        assert_eq!(Tolerances::default(), Plan::parse(ONE).unwrap().tolerance);
        let text = format!("[tolerance]\nlatency = 0.1\n{ONE}");
        let plan = Plan::parse(&text).unwrap();
        assert!((plan.tolerance.latency - 0.1).abs() < f64::EPSILON);
        assert!(
            (plan.tolerance.cpu - 0.25).abs() < f64::EPSILON,
            "a default"
        );
        for bad in ["latency = -0.1", "throughput = 1.0", "cpu = nan"] {
            let text = format!("[tolerance]\n{bad}\n{ONE}");
            assert!(
                matches!(Plan::parse(&text), Err(PlanError::Invalid(reason)) if reason.contains("tolerance")),
                "{bad}"
            );
        }
    }

    #[test]
    fn an_empty_request_set_is_refused() {
        assert!(matches!(
            Plan::parse("requests = []\n"),
            Err(PlanError::Invalid(reason)) if reason.contains("empty")
        ));
    }

    #[test]
    fn a_bad_request_is_refused_with_its_index() {
        for (bad, word) in [
            ("group = \"Read\"", "group"),
            ("method = \"G T\"", "method"),
            ("path = \"x\"", "path"),
            ("status = 700", "status"),
            ("headers = { \"a b\" = \"c\" }", "header"),
        ] {
            let key = bad.split(' ').next().unwrap();
            let mut lines: Vec<String> = ONE
                .lines()
                .filter(|line| !line.starts_with(&format!("{key} ")))
                .map(str::to_owned)
                .collect();
            lines.push(bad.to_owned());
            let text = lines.join("\n");
            match Plan::parse(&text) {
                Err(PlanError::Invalid(reason)) => {
                    assert!(reason.starts_with("request 0: "), "{reason}");
                    assert!(reason.contains(word), "{reason}");
                }
                other => panic!("{bad} gave {other:?}"),
            }
        }
    }

    #[test]
    fn a_rate_or_limit_out_of_range_is_refused() {
        for table in [
            "[load]\nrate = 0.0\n",
            "[load]\nrate = -1.0\n",
            "[load]\nduration_secs = 0\n",
            "[load]\nmax_in_flight = 0\n",
            "[idle]\nmax_cpu_percent = -1.0\n",
            "[idle]\nduration_secs = 0\n",
        ] {
            let text = format!("{table}{ONE}");
            assert!(
                matches!(Plan::parse(&text), Err(PlanError::Invalid(_))),
                "{table} is refused"
            );
        }
    }

    #[test]
    fn the_module_example_parses() {
        let text = "[idle]\nduration_secs = 60\nmax_cpu_percent = 2.0\n\
                    max_transactions_per_second = 5.0\n[load]\nrate = 50.0\nwarmup_secs = 10\n\
                    duration_secs = 60\n[[requests]]\ngroup = \"metadata\"\nmethod = \"GET\"\n\
                    path = \"/fhir/metadata\"\nstatus = 200\n[[requests]]\ngroup = \"create\"\n\
                    method = \"POST\"\npath = \"/fhir/Patient\"\nstatus = 201\n\
                    body = '{\"resourceType\":\"Patient\"}'\n\
                    headers = { content-type = \"application/fhir+json\" }\n";
        let plan = Plan::parse(text).unwrap();
        assert_eq!(
            vec!["create".to_owned(), "metadata".to_owned()],
            plan.groups()
        );
        assert_eq!(StatusCode::CREATED, plan.requests[1].expected().unwrap());
    }
}
