// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A whole A/B gate around a product's own arm command.
//!
//! The product keeps only what is its own: the plan, and one command that
//! prepares and serves one arm. The gate resolves the base ([`crate::base`])
//! and extracts its tree, or takes a tree it is given; runs the product's
//! build command in each tree; runs the arm command once per arm; reads the
//! values file each writes; runs [`crate::ab`] over both; and stops both
//! arms on every way out, an error, a failed run or `SIGINT` and `SIGTERM`
//! included.
//!
//! A command runs under `sh -c` in the gate's working directory with three
//! variables: `FERROHEALTH_PERF_ARM` (`base` or `head`),
//! `FERROHEALTH_PERF_DIR` (the arm's tree) and, for the arm command,
//! `FERROHEALTH_PERF_VALUES` (the file it writes). The arm command starts
//! the arm's server and what the server needs, waits until it takes load,
//! writes the values file and exits 0, leaving the server running. The
//! file holds one `KEY=VALUE` a line; a blank line or one starting with `#`
//! is skipped:
//!
//! - `URL`, the base URL of an instance, once per instance;
//! - `PID` or `CGROUP`, each instance's process or cgroup v2 directory;
//! - `DATABASE_URL` and `MLLP_ADDRESS`, none or one per instance;
//! - `VAR`, a plan value `NAME=VALUE` or `N:NAME=VALUE` for instance `N`;
//! - `STOP`, a command that stops the arm; with none, the gate sends
//!   `SIGTERM` to each `PID`, and `SIGKILL` to one still running after
//!   [`STOP_WITHIN`].
//!
//! No specification governs this: our own design (#660).

use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::time::Duration;

use ferrohealth_secret::secret_url::SecretUrl;
use thiserror::Error;

use crate::ab::arm::{ArmError, ArmFlags, servers};
use crate::ab::instances::Instances;
use crate::ab::{AbError, AbOptions, AbResult, ArmValues, Server};
use crate::base::{Base, BaseError, resolve};
use crate::plan::{Plan, PlanError};
use crate::values::{Values, ValuesError};

/// How long a stopped arm's process has to exit before it is killed.
pub const STOP_WITHIN: Duration = Duration::from_secs(30);

/// How often a running command is looked at.
const POLL: Duration = Duration::from_millis(100);

/// Where the base's tree comes from.
#[derive(Debug, Clone)]
pub enum BaseTree {
    /// A tree the caller prepared.
    Dir(PathBuf),
    /// The commit [`resolve`] names in the checkout, extracted with
    /// `git archive` under the working directory.
    Resolve {
        /// The ref whose merge base with `HEAD` is the base.
        reference: Option<String>,
        /// The paths the base must carry.
        contract: Vec<PathBuf>,
    },
}

/// What a gate is given.
#[derive(Debug, Clone)]
pub struct GateOptions {
    /// The plan file.
    pub plan: PathBuf,
    /// The command that prepares and serves one arm.
    pub arm: String,
    /// The command that builds one arm in its tree, if any.
    pub build: Option<String>,
    /// The base's tree.
    pub base: BaseTree,
    /// The head's tree.
    pub head_dir: PathBuf,
    /// Where the values files and an extracted base tree go.
    pub work_dir: PathBuf,
    /// How long a build or arm command may run.
    pub command_within: Duration,
    /// Where a container's cgroup is looked up.
    pub cgroup_root: PathBuf,
    /// The pairs of load phases.
    pub pairs: u32,
    /// Where the reports are written.
    pub out_dir: PathBuf,
}

/// A gate that could not be run to a verdict.
#[derive(Debug, Error)]
pub enum GateError {
    /// The base cannot be resolved.
    #[error("the base cannot be resolved")]
    Base(#[source] BaseError),
    /// A file or directory of the gate cannot be prepared.
    #[error("cannot prepare {path}")]
    Prepare {
        /// The file or directory.
        path: String,
        /// The cause.
        #[source]
        source: std::io::Error,
    },
    /// A command could not be started.
    #[error("the {what} command of the {arm} could not be started")]
    Spawn {
        /// Which command.
        what: &'static str,
        /// The arm.
        arm: &'static str,
        /// The cause.
        #[source]
        source: std::io::Error,
    },
    /// A command exited unsuccessfully.
    #[error("the {what} command of the {arm} exited with {status}")]
    Failed {
        /// Which command.
        what: &'static str,
        /// The arm.
        arm: &'static str,
        /// Its exit status.
        status: ExitStatus,
    },
    /// A command ran past its bound and was killed.
    #[error("the {what} command of the {arm} ran past {within:?} and was killed")]
    Timeout {
        /// Which command.
        what: &'static str,
        /// The arm.
        arm: &'static str,
        /// The bound.
        within: Duration,
    },
    /// A values file is refused.
    #[error("the {arm}'s values file {path}, line {line}: {reason}")]
    ValuesFile {
        /// The arm.
        arm: &'static str,
        /// The file.
        path: String,
        /// The line, from 1.
        line: usize,
        /// Why.
        reason: String,
    },
    /// A values file names no arm.
    #[error("the {arm}'s values file names no server")]
    Arm {
        /// The arm.
        arm: &'static str,
        /// The cause.
        #[source]
        source: ArmError,
    },
    /// An arm's plan values are refused.
    #[error("the {arm}'s plan values are refused")]
    Values {
        /// The arm.
        arm: &'static str,
        /// The cause.
        #[source]
        source: Box<ValuesError>,
    },
    /// The plan is refused.
    #[error("the plan is refused")]
    Plan(#[source] Box<PlanError>),
    /// The A/B run failed.
    #[error("the A/B run failed")]
    Ab(#[source] Box<AbError>),
    /// A signal handler could not be installed.
    #[error("cannot listen for SIGINT and SIGTERM")]
    Listen(#[source] std::io::Error),
    /// The gate was interrupted.
    #[error("interrupted by {0}")]
    Interrupted(&'static str),
    /// An arm's process outlived `SIGTERM` and was killed.
    #[error("the {arm}'s process {pid} outlived SIGTERM by {within:?} and was killed")]
    Stop {
        /// The arm.
        arm: &'static str,
        /// The process.
        pid: String,
        /// How long it had.
        within: Duration,
    },
}

/// What one arm command wrote.
#[derive(Debug, Default)]
struct Written {
    flags: ArmFlags,
    vars: Vec<String>,
    stops: Vec<String>,
}

/// What stops one started arm.
#[derive(Debug)]
struct Started {
    arm: &'static str,
    dir: PathBuf,
    pids: Vec<u32>,
    stops: Vec<String>,
}

/// What a gate reached.
#[derive(Debug)]
pub struct GateResult {
    /// The A/B run.
    pub ab: AbResult,
    /// The base it resolved, when it resolved one.
    pub base: Option<Base>,
}

/// Runs the gate: prepares both trees, builds and starts each arm, runs the
/// A/B comparison and stops every arm it started, on every way out.
///
/// # Errors
///
/// Every [`GateError`]. [`GateError::Stop`] is returned only when the run
/// itself reached a result, so the first failure is the one reported.
pub async fn run(options: &GateOptions) -> Result<GateResult, GateError> {
    let plan = Plan::read(&options.plan).map_err(|error| GateError::Plan(Box::new(error)))?;
    let mut interrupted = interruption()?;
    let mut started = Vec::new();
    let result = gate(options, plan, &mut interrupted, &mut started).await;
    let mut stopped = Ok(());
    for arm in started.iter().rev() {
        let outcome = stop(arm).await;
        if stopped.is_ok() {
            stopped = outcome;
        }
    }
    let result = result?;
    stopped?;
    Ok(result)
}

async fn gate(
    options: &GateOptions,
    plan: Plan,
    interrupted: &mut Interruption,
    started: &mut Vec<Started>,
) -> Result<GateResult, GateError> {
    create(&options.work_dir)?;
    let (base_dir, resolved) = match &options.base {
        BaseTree::Dir(dir) => (dir.clone(), None),
        BaseTree::Resolve {
            reference,
            contract,
        } => {
            let (dir, base) = extract(options, reference.as_deref(), contract, interrupted).await?;
            (dir, Some(base))
        }
    };
    let trees = [("base", base_dir), ("head", options.head_dir.clone())];
    if let Some(build) = &options.build {
        for (arm, dir) in &trees {
            let step = Step::new("build", build, arm, dir);
            command(&step, None, options.command_within, Some(&mut *interrupted)).await?;
        }
    }
    let [(_, base_dir), (_, head_dir)] = &trees;
    let base = start("base", base_dir, options, interrupted, started).await?;
    let head = start("head", head_dir, options, interrupted, started).await?;
    let (base, base_values) = instances("base", base, options)?;
    let (head, head_values) = instances("head", head, options)?;
    let ab = AbOptions {
        plan,
        base,
        head,
        pairs: options.pairs,
        out_dir: options.out_dir.clone(),
    };
    let values = ArmValues {
        base: base_values,
        head: head_values,
    };
    let ab = tokio::select! {
        result = crate::ab::run_with(&ab, &values) => result.map_err(|error| GateError::Ab(Box::new(error)))?,
        signal = interrupted.next() => return Err(GateError::Interrupted(signal)),
    };
    Ok(GateResult { ab, base: resolved })
}

/// Runs the arm command of `arm` in `dir` and reads its values file,
/// recording what it started so it is stopped.
async fn start(
    arm: &'static str,
    dir: &Path,
    options: &GateOptions,
    interrupted: &mut Interruption,
    started: &mut Vec<Started>,
) -> Result<Written, GateError> {
    let values = options.work_dir.join(format!("{arm}.values"));
    remove(&values)?;
    let step = Step::new("arm", &options.arm, arm, dir);
    let outcome = command(
        &step,
        Some(&values),
        options.command_within,
        Some(interrupted),
    )
    .await;
    // NOTE: no specification governs this: our own design; what a failed or interrupted arm command wrote is still stopped.
    let written = read_values(arm, &values);
    if let Ok(written) = &written {
        started.push(Started {
            arm,
            dir: dir.to_path_buf(),
            pids: written.flags.pids.clone(),
            stops: written.stops.clone(),
        });
    }
    outcome?;
    written
}

/// The servers and plan values an arm's values file names.
fn instances(
    arm: &'static str,
    written: Written,
    options: &GateOptions,
) -> Result<(Instances<Server>, Vec<Values>), GateError> {
    let servers = servers(arm, written.flags, &options.cgroup_root)
        .map_err(|source| GateError::Arm { arm, source })?;
    let values = Values::per_instance(&written.vars, servers.count()).map_err(|source| {
        GateError::Values {
            arm,
            source: Box::new(source),
        }
    })?;
    Ok((servers, values))
}

/// The `SIGINT` and `SIGTERM` listeners, installed before anything starts,
/// so an interrupted gate still stops what it started.
#[derive(Debug)]
struct Interruption {
    term: tokio::signal::unix::Signal,
    int: tokio::signal::unix::Signal,
}

impl Interruption {
    async fn next(&mut self) -> &'static str {
        tokio::select! {
            _ = self.int.recv() => "SIGINT",
            _ = self.term.recv() => "SIGTERM",
        }
    }
}

fn interruption() -> Result<Interruption, GateError> {
    use tokio::signal::unix::{SignalKind, signal};
    Ok(Interruption {
        term: signal(SignalKind::terminate()).map_err(GateError::Listen)?,
        int: signal(SignalKind::interrupt()).map_err(GateError::Listen)?,
    })
}

/// The base's tree under the working directory: the resolved commit,
/// extracted with `git archive`.
async fn extract(
    options: &GateOptions,
    reference: Option<&str>,
    contract: &[PathBuf],
    interrupted: &mut Interruption,
) -> Result<(PathBuf, Base), GateError> {
    let base = resolve(Path::new("."), reference, contract).map_err(GateError::Base)?;
    let tree = options.work_dir.join("base-tree");
    if tree.exists() {
        std::fs::remove_dir_all(&tree).map_err(|source| prepare(&tree, source))?;
    }
    create(&tree)?;
    let line =
        "git archive --format=tar \"$FERROHEALTH_PERF_BASE\" | tar -x -C \"$FERROHEALTH_PERF_DIR\"";
    let mut step = Step::new("git archive", line, "base", &tree);
    step.base = Some(base.commit.clone());
    command(&step, None, options.command_within, Some(interrupted)).await?;
    Ok((tree, base))
}

/// One command of the gate.
#[derive(Debug)]
struct Step<'a> {
    what: &'static str,
    line: &'a str,
    arm: &'static str,
    dir: &'a Path,
    base: Option<String>,
}

impl<'a> Step<'a> {
    fn new(what: &'static str, line: &'a str, arm: &'static str, dir: &'a Path) -> Self {
        Self {
            what,
            line,
            arm,
            dir,
            base: None,
        }
    }
}

/// Runs `step` under `sh -c` within `within`, killed on a signal.
async fn command(
    step: &Step<'_>,
    values: Option<&Path>,
    within: Duration,
    interrupted: Option<&mut Interruption>,
) -> Result<(), GateError> {
    let (what, arm) = (step.what, step.arm);
    let mut command = tokio::process::Command::new("sh");
    command
        .args(["-c", step.line])
        .env("FERROHEALTH_PERF_ARM", arm)
        .env("FERROHEALTH_PERF_DIR", step.dir)
        .kill_on_drop(true);
    if let Some(values) = values {
        command.env("FERROHEALTH_PERF_VALUES", values);
    }
    if let Some(base) = &step.base {
        command.env("FERROHEALTH_PERF_BASE", base);
    }
    let mut child = command
        .spawn()
        .map_err(|source| GateError::Spawn { what, arm, source })?;
    let signal = async {
        match interrupted {
            Some(interrupted) => interrupted.next().await,
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        status = tokio::time::timeout(within, child.wait()) => match status {
            Ok(Ok(status)) if status.success() => Ok(()),
            Ok(Ok(status)) => Err(GateError::Failed { what, arm, status }),
            Ok(Err(source)) => Err(GateError::Spawn { what, arm, source }),
            Err(_elapsed) => Err(GateError::Timeout { what, arm, within }),
        },
        signal = signal => Err(GateError::Interrupted(signal)),
    }
}

/// The values file `path` of `arm`.
fn read_values(arm: &'static str, path: &Path) -> Result<Written, GateError> {
    let shown = path.display().to_string();
    let text = std::fs::read_to_string(path).map_err(|source| prepare(path, source))?;
    parse_values(&text).map_err(|(line, reason)| GateError::ValuesFile {
        arm,
        path: shown,
        line,
        reason,
    })
}

/// The lines of a values file, or the line and reason of the first it
/// refuses.
fn parse_values(text: &str) -> Result<Written, (usize, String)> {
    let mut written = Written::default();
    for (index, line) in text.lines().enumerate() {
        let number = index.saturating_add(1);
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let refuse = |reason: String| (number, reason);
        let (key, value) = line
            .split_once('=')
            .ok_or_else(|| refuse("not KEY=VALUE".to_owned()))?;
        let value = value.to_owned();
        match key {
            "URL" => written.flags.urls.push(value),
            "PID" => written.flags.pids.push(
                value
                    .parse()
                    .map_err(|_bad| refuse(format!("PID {value:?} is no process id")))?,
            ),
            "CGROUP" => written.flags.cgroups.push(PathBuf::from(value)),
            "DATABASE_URL" => written.flags.databases.push(SecretUrl::new(value)),
            "MLLP_ADDRESS" => written.flags.mllp.push(value),
            "VAR" => written.vars.push(value),
            "STOP" => written.stops.push(value),
            other => return Err(refuse(format!("unknown key {other:?}"))),
        }
    }
    Ok(written)
}

/// Stops one arm: its `STOP` commands, or else `SIGTERM` to each process
/// and `SIGKILL` to one still running after [`STOP_WITHIN`].
async fn stop(arm: &Started) -> Result<(), GateError> {
    let mut first = Ok(());
    for line in &arm.stops {
        let step = Step::new("stop", line, arm.arm, &arm.dir);
        let outcome = command(&step, None, STOP_WITHIN, None).await;
        if first.is_ok() {
            first = outcome;
        }
    }
    if !arm.stops.is_empty() {
        return first;
    }
    for pid in &arm.pids {
        let pid = pid.to_string();
        if !signal("-TERM", &pid).await {
            continue;
        }
        let started = tokio::time::Instant::now();
        while signal("-0", &pid).await {
            if started.elapsed() > STOP_WITHIN {
                signal("-KILL", &pid).await;
                return Err(GateError::Stop {
                    arm: arm.arm,
                    pid,
                    within: STOP_WITHIN,
                });
            }
            tokio::time::sleep(POLL).await;
        }
    }
    Ok(())
}

/// Whether `kill <signal> <pid>` succeeded.
async fn signal(signal: &str, pid: &str) -> bool {
    tokio::process::Command::new("kill")
        .args([signal, pid])
        .stderr(std::process::Stdio::null())
        .status()
        .await
        .is_ok_and(|status| status.success())
}

fn create(dir: &Path) -> Result<(), GateError> {
    std::fs::create_dir_all(dir).map_err(|source| prepare(dir, source))
}

fn remove(file: &Path) -> Result<(), GateError> {
    match std::fs::remove_file(file) {
        Err(source) if source.kind() != std::io::ErrorKind::NotFound => Err(prepare(file, source)),
        _ => Ok(()),
    }
}

fn prepare(path: &Path, source: std::io::Error) -> GateError {
    GateError::Prepare {
        path: path.display().to_string(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_values_file_names_its_instances_values_and_stops() {
        let written = parse_values(
            "# arm\nURL=http://127.0.0.1:1\nPID=42\n\nDATABASE_URL=postgres://u:p@h/d\nVAR=READ_ID=c-1\nSTOP=kill 42\n",
        )
        .unwrap();
        assert_eq!(vec!["http://127.0.0.1:1"], written.flags.urls);
        assert_eq!(vec![42], written.flags.pids);
        assert_eq!(1, written.flags.databases.len());
        assert_eq!(vec!["READ_ID=c-1"], written.vars);
        assert_eq!(vec!["kill 42"], written.stops);
    }

    #[test]
    fn a_line_the_values_file_cannot_hold_is_refused_with_its_number() {
        assert_eq!(2, parse_values("URL=x\nnothing\n").unwrap_err().0);
        assert_eq!(1, parse_values("PID=abc\n").unwrap_err().0);
        assert_eq!(1, parse_values("PORT=1\n").unwrap_err().0);
    }
}
