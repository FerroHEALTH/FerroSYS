// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The A/B mode: the head of a change judged against its base, both
//! servers measured on one host in one job.
//!
//! Hosts that report the same CPU model and memory still differ by 25 to
//! 45 % in latency and CPU per request, so a baseline stored on one machine
//! cannot judge a run on another. The product starts the base and the head
//! side by side, and the run measures both: the idle phase against the
//! head, held to the plan's absolute limits, then pairs of load phases,
//! one per arm, each after its own warm-up.
//!
//! The two phases of a pair run at once, each arm at the plan's rate, with
//! the arrivals of one arm half an interval after the other's, so the
//! servers take turns and the host's state at every moment reaches both.
//! Phases run one after the other did not: on GitHub's AMD EPYC 9V74
//! runners the latency of unchanged code moved by up to a third from one
//! phase to the next, and four phases an arm put the head up to 37 % off
//! its base (#287). The base leads in the first pair, the head in the next,
//! and so on, with an even count of pairs (#283); the arm that leads is
//! recorded with each pair as its `first`.
//!
//! Both arms cycle through the plan's requests and messages in order, and
//! the follower starts its cycle [`follower_start`] items in. With `n`
//! items, `n` odd, every request of either arm then lands half an interval
//! after the other arm's request of the item `(n - 1) / 2` places later in
//! the cycle, so neither arm meets more of the other's slow items than the
//! other does. Started at the same item, the leader met the follower's
//! previous item and the follower the leader's same item, and the leader's
//! next request paid for a slow item that was still running (#611).
//!
//! Each load metric is judged on the median over the pairs of the head's
//! value over the base's in that pair ([`judge::judge`]). The limit is the larger
//! of the plan's `[tolerance]` and the noise floor, the widest of the two
//! arms' spread and the spread of those ratios
//! ([`crate::baseline::across`]). The metric fails when that median ratio
//! breaches the limit and the head breaches it in most of the pairs, so a
//! stall in one phase does not fail the gate and a real regression, which
//! repeats, does. Each arm may run on two instances or more, which the
//! pairs take in turn ([`instances`]), so a difference between two
//! instances of one build reaches the floor instead of the verdict. A pair
//! whose phase stalled or lagged, or whose comparison moved within the
//! window (the head's ratio of halves over the base's), cannot be judged;
//! the run measures up to [`EXTRA_PAIRS`] more in its place, and without
//! the pairs it wanted it exits 2, as in a run against a baseline; a breach
//! outranks it.
//!
//! [`run_with`] fills each instance's copy of the plan with that instance's
//! [`Values`], so a request can name an id each server assigned on its own
//! (#286); the report records the values of every instance. No
//! specification governs the mode: our own design (#278).

pub mod arm;
pub mod instances;
pub mod judge;

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ferrohealth_secret::secret_url::SecretUrl;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::time::Instant;

use crate::baseline::Tolerances;
use crate::compare::Verdict;
use crate::credentials::Credentials;
use crate::fingerprint::Fingerprint;
use crate::load::Endpoints;
use crate::plan::Plan;
use crate::process::Target;
use crate::report::{IdleReport, LoadReport, PlanIdentity, ReportError, TargetInfo};
use crate::run::{
    Instruments, RunError, client, identity, idle_phase, load_phase, now, server_url, stamp,
};
use crate::summary;
use crate::values::{Values, ValuesError};
use instances::Instances;
use judge::{judge, pair_problems};

/// The schema of the A/B report this version writes; it reads every schema
/// from 1, whose report names one instance per arm.
pub const SCHEMA: u32 = 2;

/// The pairs of load phases a run measures unless told otherwise, an even
/// count.
pub const DEFAULT_PAIRS: u32 = 4;

/// The most pairs a run measures beyond the count it was given, each in
/// place of a pair that could not be judged.
pub const EXTRA_PAIRS: u32 = 2;

/// How long before the leading arm's schedule starts a pair is set up, so
/// both arms read their databases' counts first.
const PHASE_LEAD: Duration = Duration::from_millis(250);

/// The item of the plan's cycle the follower of a pair starts at.
///
/// For a plan of `items` requests and messages it is `(items + 1) / 2`
/// when `items` is odd, which makes the pair's interleaving the same from
/// either arm. No start does that for an even count, since a cycle of even length is
/// not the square of a permutation; there it is 0, the leader's start, and
/// the verdict warns.
#[must_use]
pub fn follower_start(items: usize) -> usize {
    if items.is_multiple_of(2) {
        return 0;
    }
    items
        .div_euclid(2)
        .saturating_add(1)
        .checked_rem(items)
        .unwrap_or(0)
}

/// One of the two servers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Arm {
    /// The server built from the change's base, `main`.
    Base,
    /// The server built from the change.
    Head,
}

impl Arm {
    /// The arm a pair measures first: the base in the first pair, then the
    /// head, alternating.
    #[must_use]
    pub fn first_of(pair: u32) -> Self {
        if pair.is_multiple_of(2) {
            Self::Base
        } else {
            Self::Head
        }
    }

    /// The other arm.
    #[must_use]
    pub fn other(self) -> Self {
        match self {
            Self::Base => Self::Head,
            Self::Head => Self::Base,
        }
    }
}

impl fmt::Display for Arm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Base => "base",
            Self::Head => "head",
        })
    }
}

/// One server a run measures.
#[derive(Debug, Clone)]
pub struct Server {
    /// Its process or cgroup.
    pub target: Target,
    /// Its base URL.
    pub url: SecretUrl,
    /// Its database, when its transactions are counted.
    pub database_url: Option<SecretUrl>,
    /// Its MLLP listener, `host:port`, in place of the plan's `[mllp]
    /// address`.
    pub mllp_address: Option<String>,
}

/// What an A/B run is given.
#[derive(Debug, Clone)]
pub struct AbOptions {
    /// The plan, the head's.
    pub plan: Plan,
    /// The instances of the server built from the base.
    pub base: Instances<Server>,
    /// The instances of the server built from the change; the idle phase
    /// measures the first.
    pub head: Instances<Server>,
    /// The pairs of load phases, an even count of at least two; [`run`]
    /// measures one pair more for an odd count, and two for a count under
    /// two.
    pub pairs: u32,
    /// The directory the reports are written to.
    pub out_dir: PathBuf,
}

/// One pair of load phases, one per arm.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pair {
    /// The arm measured first.
    pub first: Arm,
    /// The base's instance, from 0; 0 in a report of schema 1.
    #[serde(default)]
    pub base_instance: u32,
    /// The head's instance, from 0; 0 in a report of schema 1.
    #[serde(default)]
    pub head_instance: u32,
    /// The item of the plan's cycle the follower started at
    /// ([`follower_start`]); 0 in a report written before 0.29.0, whose
    /// arms both started at the first.
    #[serde(default)]
    pub follower_start: u32,
    /// The base's phase.
    pub base: LoadReport,
    /// The head's phase.
    pub head: LoadReport,
}

impl Pair {
    /// The phase of `arm`.
    #[must_use]
    pub fn of(&self, arm: Arm) -> &LoadReport {
        match arm {
            Arm::Base => &self.base,
            Arm::Head => &self.head,
        }
    }
}

/// One A/B run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AbReport {
    /// The report schema, [`SCHEMA`].
    pub schema: u32,
    /// The version of `ferrohealth-perf` that wrote it.
    pub tool: String,
    /// When the run started, RFC 3339 in UTC.
    pub started: String,
    /// When the run finished, RFC 3339 in UTC.
    pub finished: String,
    /// The host both arms were measured on.
    pub host: Fingerprint,
    /// The plan the run followed.
    pub plan: PlanIdentity,
    /// The tolerances the plan names.
    pub tolerance: Tolerances,
    /// The base's instances, in the order the pairs take them.
    pub base: Vec<TargetInfo>,
    /// The head's instances, in the order the pairs take them; the idle
    /// phase measured the first.
    pub head: Vec<TargetInfo>,
    /// The head's idle phase.
    pub idle: IdleReport,
    /// The pairs of load phases, in the order they ran.
    pub pairs: Vec<Pair>,
    /// The judgeable pairs the run set out to measure, half led by each
    /// arm; zero in a report written before 0.9.0, which judges every pair.
    #[serde(default)]
    pub wanted: u32,
    /// The judgement the run wrote, for a reader; [`judge::judge`] derives it
    /// again from the phases.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<Verdict>,
}

impl AbReport {
    /// Reads an A/B report from `path`.
    ///
    /// # Errors
    ///
    /// [`ReportError::Io`], [`ReportError::Parse`] for a file that is not an
    /// A/B report, or [`ReportError::Schema`] for a newer schema.
    pub fn read(path: &Path) -> Result<Self, ReportError> {
        let (mut value, parse) = crate::report::read_json(path)?;
        if let Some(object) = value.as_object_mut() {
            object.remove(VALUES);
            each_arm_a_list(object);
        }
        let report: Self = serde_json::from_value(value).map_err(parse)?;
        if (1..=SCHEMA).contains(&report.schema) {
            Ok(report)
        } else {
            Err(ReportError::Schema(report.schema))
        }
    }
}

/// The `base` and `head` of a written object as lists: a report or its
/// values of schema 1 name one per arm.
#[expect(
    clippy::disallowed_types,
    reason = "an A/B report is reshaped member by member as JSON"
)]
fn each_arm_a_list(object: &mut serde_json::Map<String, serde_json::Value>) {
    for arm in ["base", "head"] {
        if let Some(one) = object.get_mut(arm).filter(|v| !v.is_array()) {
            *one = serde_json::Value::Array(vec![one.take()]);
        }
    }
}

/// The plan values of each instance of each arm, [`crate::values`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArmValues {
    /// The base's, one per instance.
    #[serde(default)]
    pub base: Vec<Values>,
    /// The head's, one per instance.
    #[serde(default)]
    pub head: Vec<Values>,
}

impl ArmValues {
    /// The values of each instance of `arm`.
    #[must_use]
    pub fn of(&self, arm: Arm) -> &[Values] {
        match arm {
            Arm::Base => &self.base,
            Arm::Head => &self.head,
        }
    }

    /// Whether no instance has a value.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.base.iter().chain(&self.head).all(Values::is_empty)
    }
}

/// An A/B run with plan values that could not be carried out.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum AbError {
    /// An instance's values cannot fill the plan; no load was sent.
    #[error("the {arm}'s plan values are refused for its instance {instance}")]
    Values {
        /// The arm.
        arm: Arm,
        /// The instance, from 1.
        instance: usize,
        /// Why.
        #[source]
        source: ValuesError,
    },
    /// An arm was given values for another count of instances than it has.
    #[error("the {arm} has {instances} instance(s) but values for {values}")]
    Instances {
        /// The arm.
        arm: Arm,
        /// Its instances.
        instances: usize,
        /// The instances it has values for.
        values: usize,
    },
    /// The run failed.
    #[error(transparent)]
    Run(#[from] RunError),
}

/// What an A/B run produced.
#[derive(Debug, Clone)]
pub struct AbResult {
    /// The report, its verdict included.
    pub report: AbReport,
    /// Its judgement.
    pub verdict: Verdict,
    /// The dated report file.
    pub report_path: PathBuf,
    /// The Markdown summary.
    pub summary: String,
}

/// One server's filled plan, its endpoints and its instruments.
#[derive(Debug)]
struct Side {
    plan: Plan,
    /// The `DPoP` keys and client assertion signers of `plan`.
    credentials: Credentials,
    endpoints: Endpoints,
    instruments: Instruments,
}

impl Side {
    /// Where this side's plan starts the follower of a pair
    /// ([`follower_start`]).
    fn follower_start(&self) -> usize {
        follower_start(
            self.plan
                .requests
                .len()
                .saturating_add(self.plan.messages.len()),
        )
    }
}

/// The instances of the two servers.
#[derive(Debug)]
struct Arms {
    base: Instances<Side>,
    head: Instances<Side>,
}

impl Arms {
    fn of(&self, arm: Arm) -> &Instances<Side> {
        match arm {
            Arm::Base => &self.base,
            Arm::Head => &self.head,
        }
    }
}

/// The sides of `servers`, instance `i` over `plans[i]` and filled with
/// the values of instance `i` of `arm` when there are values, each signing
/// with the keys its plan names beside the TLS material of `transport`.
async fn sides(
    servers: &Instances<Server>,
    plans: Vec<Plan>,
    values: Option<&ArmValues>,
    arm: Arm,
    transport: &Credentials,
) -> Result<Instances<Side>, RunError> {
    let values = values.map(|v| v.of(arm));
    let mut built = Vec::new();
    for (index, (server, plan)) in servers.iter().zip(plans).enumerate() {
        let values = values.and_then(|all| all.get(index));
        built.push(side(plan, server, values, transport).await?);
    }
    Instances::from_vec(built).ok_or(RunError::NoInstance)
}

/// The side of `server` over `plan`, its message files filled with
/// `values` when there are any.
async fn side(
    plan: Plan,
    server: &Server,
    values: Option<&Values>,
    transport: &Credentials,
) -> Result<Side, RunError> {
    let credentials = transport.signing(&plan)?;
    let url = server_url(&server.url)?;
    let mllp = server.mllp_address.as_deref();
    let endpoints = match values {
        Some(values) => Endpoints::filled(&plan, url, mllp, values)?,
        None => Endpoints::new(&plan, url, mllp)?,
    };
    let instruments = Instruments::open(&server.target, server.database_url.as_ref()).await?;
    Ok(Side {
        plan,
        credentials,
        endpoints,
        instruments,
    })
}

/// The report as written: the run, and the plan values of each arm when
/// there are any.
#[derive(Serialize)]
struct Written<'a> {
    #[serde(flatten)]
    report: &'a AbReport,
    #[serde(skip_serializing_if = "ArmValues::is_empty")]
    values: &'a ArmValues,
}

/// The key of the written report that holds the plan values.
const VALUES: &str = "values";

/// The plan values the A/B report at `path` records, none for a run that
/// had none.
///
/// # Errors
///
/// [`ReportError::Io`], or [`ReportError::Parse`] for values that do not
/// read.
pub fn recorded_values(path: &Path) -> Result<ArmValues, ReportError> {
    let (value, parse) = crate::report::read_json(path)?;
    match value.get(VALUES) {
        Some(values) => {
            let mut values = values.clone();
            if let Some(object) = values.as_object_mut() {
                each_arm_a_list(object);
            }
            serde_json::from_value(values).map_err(parse)
        }
        None => Ok(ArmValues::default()),
    }
}

/// Carries out one A/B run: the head's idle phase, then `pairs` pairs of
/// load phases in alternating order, raised to an even count of at least
/// two, the judgement and the report files.
///
/// # Errors
///
/// A [`RunError`] when the run cannot be carried out: a URL that is not a
/// URL, a server or database that cannot be read, a load phase that fails,
/// or a report that cannot be written.
pub async fn run(options: &AbOptions) -> Result<AbResult, RunError> {
    let plans = |servers: &Instances<Server>| vec![options.plan.clone(); servers.count()];
    let plans = (plans(&options.base), plans(&options.head));
    carry_out(options, plans, None).await
}

/// Carries out the A/B run of [`run`], each instance's plan filled with
/// its `values`.
///
/// Every placeholder of the requests and the message files needs a value
/// for every instance, and every value a placeholder.
///
/// # Errors
///
/// [`AbError::Instances`] when an arm has values for another count of
/// instances, [`AbError::Values`] before any phase when an instance's values
/// cannot fill the plan, naming it, and [`AbError::Run`] for every error of
/// [`run`].
pub async fn run_with(options: &AbOptions, values: &ArmValues) -> Result<AbResult, AbError> {
    let fill = |arm, servers: &Instances<Server>| {
        let given = values.of(arm);
        if given.len() != servers.count() {
            return Err(AbError::Instances {
                arm,
                instances: servers.count(),
                values: given.len(),
            });
        }
        given
            .iter()
            .enumerate()
            .map(|(index, values)| {
                values
                    .fill_plan(&options.plan)
                    .map_err(|source| AbError::Values {
                        arm,
                        instance: index.saturating_add(1),
                        source,
                    })
            })
            .collect::<Result<Vec<_>, _>>()
    };
    let plans = (
        fill(Arm::Base, &options.base)?,
        fill(Arm::Head, &options.head)?,
    );
    Ok(carry_out(options, plans, Some(values)).await?)
}

async fn carry_out(
    options: &AbOptions,
    (base_plans, head_plans): (Vec<Plan>, Vec<Plan>),
    values: Option<&ArmValues>,
) -> Result<AbResult, RunError> {
    let plan = &options.plan;
    let transport = Credentials::transport(plan)?;
    let client = client(&transport)?;
    let urls = options
        .base
        .iter()
        .chain(options.head.iter())
        .map(|server| server_url(&server.url))
        .collect::<Result<Vec<_>, _>>()?;
    let _clearing = transport.keep_cleared(urls).await?;
    let arms = Arms {
        base: sides(&options.base, base_plans, values, Arm::Base, &transport).await?,
        head: sides(&options.head, head_plans, values, Arm::Head, &transport).await?,
    };
    let started = now();
    let idle = idle_phase(plan, &arms.head.first().instruments).await?;
    let mut pairs: Vec<Pair> = Vec::new();
    let lag = Duration::try_from_secs_f64(0.5 / plan.load.rate).unwrap_or(Duration::ZERO);
    let wanted = even_pairs(options.pairs);
    let half = wanted.div_euclid(2);
    let mut kept = BTreeMap::from([(Arm::Base, 0_u32), (Arm::Head, 0_u32)]);
    let count = |kept: &BTreeMap<Arm, u32>, arm| kept.get(&arm).copied().unwrap_or(0);
    for index in 0..wanted.saturating_add(EXTRA_PAIRS) {
        let first = if index < wanted {
            Arm::first_of(index)
        } else if count(&kept, Arm::Base) < half {
            Arm::Base
        } else if count(&kept, Arm::Head) < half {
            Arm::Head
        } else {
            break;
        };
        let lead = Instant::now()
            .checked_add(PHASE_LEAD)
            .unwrap_or_else(Instant::now);
        let follow = lead.checked_add(lag).unwrap_or(lead);
        let (base_instance, base_side) = arms.of(Arm::Base).of_pair(index);
        let (head_instance, head_side) = arms.of(Arm::Head).of_pair(index);
        let (leader, follower) = match first {
            Arm::Base => (base_side, head_side),
            Arm::Head => (head_side, base_side),
        };
        let start = leader.follower_start();
        let (one, two) = tokio::try_join!(
            phase(leader, &client, lead, 0),
            phase(follower, &client, follow, start),
        )?;
        let (base, head) = match first {
            Arm::Base => (one, two),
            Arm::Head => (two, one),
        };
        let pair = Pair {
            first,
            base_instance,
            head_instance,
            follower_start: u32::try_from(start).unwrap_or(u32::MAX),
            base,
            head,
        };
        if pair_problems(&pair)?.is_empty()
            && let Some(judgeable) = kept.get_mut(&first)
        {
            *judgeable = judgeable.saturating_add(1);
        }
        pairs.push(pair);
    }
    let mut report = AbReport {
        schema: SCHEMA,
        tool: env!("CARGO_PKG_VERSION").to_owned(),
        started,
        finished: now(),
        host: Fingerprint::detect(),
        plan: identity(plan),
        tolerance: plan.tolerance,
        base: describe(&options.base, &arms.base),
        head: describe(&options.head, &arms.head),
        idle,
        pairs,
        wanted,
        verdict: None,
    };
    let verdict = judge(&report)?;
    report.verdict = Some(verdict.clone());
    let none = ArmValues::default();
    let values = values.unwrap_or(&none);
    let written = Written {
        report: &report,
        values,
    };
    let report_path = crate::report::write(&written, &options.out_dir, &stamp())?;
    let summary = summary::ab_markdown_with_values(&report, &verdict, values);
    Ok(AbResult {
        report,
        verdict,
        report_path,
        summary,
    })
}

/// Each instance of an arm as the report names it.
fn describe(servers: &Instances<Server>, sides: &Instances<Side>) -> Vec<TargetInfo> {
    servers
        .iter()
        .zip(sides.iter())
        .map(|(server, side)| TargetInfo {
            process: server.target.describe(),
            base_url: server.url.redacted(),
            database: side
                .instruments
                .database
                .as_ref()
                .map(|d| d.name().to_owned()),
            mllp: side.endpoints.mllp_address().map(str::to_owned),
        })
        .collect()
}

/// One load phase of `side`.
async fn phase(
    side: &Side,
    client: &reqwest::Client,
    start: Instant,
    first: usize,
) -> Result<LoadReport, RunError> {
    load_phase(
        &side.plan,
        &side.endpoints,
        client,
        &side.credentials,
        &side.instruments,
        start,
        first,
    )
    .await
}

/// `pairs` raised to an even count of at least two, so the head runs first
/// in as many pairs as the base.
fn even_pairs(pairs: u32) -> u32 {
    pairs.max(2).saturating_add(1) & !1
}

#[cfg(test)]
mod tests;
