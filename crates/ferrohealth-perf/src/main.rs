// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `ferrohealth-perf`: the performance gate a product's CI job runs.
//!
//! `run` measures a server and judges it against the baseline; `ab`
//! measures the base and the head of a change side by side and judges the
//! head over the base; `compare` judges a saved report again and contacts
//! nothing. Each prints the
//! Markdown summary, append it to `$GITHUB_STEP_SUMMARY` when that is set,
//! and exit 0 for a pass, 1 for a breach and 2 for a run that cannot be
//! judged or a harness error.
#![expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "a binary writes its summary to stdout and its errors to stderr"
)]

use std::error::Error;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};
use ferrohealth_perf::ab::arm::{ArmError, ArmFlags, servers};
use ferrohealth_perf::ab::{AbOptions, AbReport, ArmValues, DEFAULT_PAIRS};
use ferrohealth_perf::baseline::Baselines;
use ferrohealth_perf::compare::judge_file;
use ferrohealth_perf::gate::{BaseTree, GateOptions};
use ferrohealth_perf::plan::Plan;
use ferrohealth_perf::process::{Target, container_cgroup};
use ferrohealth_perf::report::{Report, ReportError};
use ferrohealth_perf::run::{DEFAULT_RUNS, RunOptions, run};
use ferrohealth_perf::summary;
use ferrohealth_perf::values::Values;
use ferrohealth_secret::secret_url::SecretUrl;

/// The exit code of a harness or setup error.
const HARNESS: u8 = 2;

/// The performance gate of the FerroHEALTH servers.
#[derive(Debug, Parser)]
#[command(name = "ferrohealth-perf", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Measures a running server and judges it against the baseline.
    Run(RunArgs),
    /// Measures the head of a change and its base side by side on this
    /// host and judges the head over the base.
    Ab(AbArgs),
    /// Judges a saved report against the baseline, or a saved A/B report
    /// again; contacts no server.
    Compare(CompareArgs),
    /// Merges the baselines several `--update` jobs wrote into the
    /// committed one, so each host shape's noise floor holds the spread
    /// between runners; contacts no server.
    Merge(MergeArgs),
    /// Prints the commit an A/B run's base arm is built from, then why;
    /// contacts no server.
    Base(BaseArgs),
    /// Runs a whole A/B gate around the product's arm command: resolves
    /// and extracts the base, builds and starts both arms, runs `ab` over
    /// them and stops both on every exit.
    Gate(GateArgs),
}

#[derive(Debug, Args)]
struct GateArgs {
    /// The plan: limits, load, tolerances and request set.
    #[arg(long, value_name = "PATH", default_value = "perf/plan.toml")]
    plan: PathBuf,
    /// The command that prepares and serves one arm, run under `sh -c` with
    /// `FERROHEALTH_PERF_ARM`, `FERROHEALTH_PERF_DIR` and
    /// `FERROHEALTH_PERF_VALUES` set; it writes the values file and exits 0
    /// once the arm takes load.
    #[arg(long, value_name = "COMMAND")]
    arm: String,
    /// The command that builds one arm, run under `sh -c` in each tree's
    /// turn with `FERROHEALTH_PERF_ARM` and `FERROHEALTH_PERF_DIR` set.
    #[arg(long, value_name = "COMMAND")]
    build: Option<String>,
    /// The base's tree, prepared by the caller; with none, the base is
    /// resolved as `base` does and extracted under `--work-dir`.
    #[arg(long, value_name = "DIR", conflicts_with_all = ["base_ref", "contract"])]
    base_dir: Option<PathBuf>,
    /// The ref whose merge base with HEAD is the base; with none, the
    /// previous `v*` release.
    #[arg(long, value_name = "REF")]
    base_ref: Option<String>,
    /// A path the resolved base must carry.
    #[arg(long, value_name = "PATH")]
    contract: Vec<PathBuf>,
    /// The head's tree.
    #[arg(long, value_name = "DIR", default_value = ".")]
    head_dir: PathBuf,
    /// Where the values files and the extracted base go.
    #[arg(long, value_name = "DIR", default_value = "target/perf-gate")]
    work_dir: PathBuf,
    /// How long one build or arm command may run, in seconds.
    #[arg(long, value_name = "SECONDS", default_value_t = 1800)]
    command_secs: u64,
    #[command(flatten)]
    run: AbRun,
}

/// What an A/B run is given beyond its arms, shared by `ab` and `gate`.
#[derive(Debug, Args)]
struct AbRun {
    /// Where the cgroup v2 hierarchy is mounted.
    #[arg(long, value_name = "DIR", default_value = "/sys/fs/cgroup")]
    cgroup_root: PathBuf,
    /// The pairs of load phases, one per server each, in alternating order:
    /// an even count of at least two.
    #[arg(long, value_name = "N", default_value_t = DEFAULT_PAIRS, value_parser = even_pairs)]
    pairs: u32,
    /// The directory the JSON reports are written to.
    #[arg(long, value_name = "DIR", default_value = "target/perf")]
    out_dir: PathBuf,
    /// A file the Markdown summary is also written to.
    #[arg(long, value_name = "PATH")]
    summary: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct BaseArgs {
    /// The ref whose merge base with HEAD is the base, such as
    /// `origin/main`; with none, the previous `v*` release.
    #[arg(value_name = "REF")]
    reference: Option<String>,
    /// A path the base must carry; a previous release that lacks one gives
    /// way to the oldest later commit that has them all.
    #[arg(long, value_name = "PATH")]
    contract: Vec<PathBuf>,
    /// The checkout.
    #[arg(long, value_name = "DIR", default_value = ".")]
    repo: PathBuf,
}

#[derive(Debug, Args)]
struct MergeArgs {
    /// The committed baseline file the entries are merged into.
    #[arg(long, value_name = "PATH", default_value = "perf/baseline.toml")]
    baseline: PathBuf,
    /// The baseline files the jobs wrote, one or more.
    #[arg(value_name = "JOB", required = true)]
    jobs: Vec<PathBuf>,
}

#[derive(Debug, Args)]
struct Output {
    /// The baseline file, one entry per host shape.
    #[arg(long, value_name = "PATH", default_value = "perf/baseline.toml")]
    baseline: PathBuf,
    /// A file the Markdown summary is also written to.
    #[arg(long, value_name = "PATH")]
    summary: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct RunArgs {
    /// The plan: limits, load and request set.
    #[arg(long, value_name = "PATH", default_value = "perf/plan.toml")]
    plan: PathBuf,
    /// The server's process id.
    #[arg(long, value_name = "PID", group = "server", required_unless_present_any = ["cgroup", "container", "no_process"])]
    pid: Option<u32>,
    /// The server's cgroup v2 directory.
    #[arg(long, value_name = "DIR", group = "server")]
    cgroup: Option<PathBuf>,
    /// The server's container id, full or leading, found under the cgroup
    /// root.
    #[arg(long, value_name = "ID", group = "server")]
    container: Option<String>,
    /// Runs against a server whose process this runner cannot see, such as
    /// one in a virtual machine or on another host: the load and its
    /// latencies are measured, the server's CPU and memory are not, and the
    /// report says so.
    #[arg(long, group = "server", conflicts_with = "update")]
    no_process: bool,
    /// Where the cgroup v2 hierarchy is mounted.
    #[arg(long, value_name = "DIR", default_value = "/sys/fs/cgroup")]
    cgroup_root: PathBuf,
    /// The server's base URL.
    #[arg(long, value_name = "URL")]
    base_url: String,
    /// The server's MLLP listener, `host:port`, in place of the plan's
    /// `[mllp] address`.
    #[arg(long, value_name = "HOST:PORT")]
    mllp_address: Option<String>,
    /// The server's PostgreSQL database, whose transactions are counted.
    #[arg(
        long,
        value_name = "URL",
        env = "FERROHEALTH_PERF_DATABASE_URL",
        hide_env_values = true
    )]
    database_url: Option<String>,
    /// The directory the JSON reports are written to.
    #[arg(long, value_name = "DIR", default_value = "target/perf")]
    out_dir: PathBuf,
    /// Writes the baseline entry of the runner's host shape from a run that
    /// passes: the median of `--runs` load phases, with their spread as the
    /// noise floor.
    #[arg(long)]
    update: bool,
    /// The load phases `--update` measures, each after its own warm-up.
    #[arg(long, value_name = "N", requires = "update", value_parser = clap::value_parser!(u32).range(2..))]
    runs: Option<u32>,
    #[command(flatten)]
    output: Output,
}

#[derive(Debug, Args)]
struct AbArgs {
    /// The plan: limits, load, tolerances and request set.
    #[arg(long, value_name = "PATH", default_value = "perf/plan.toml")]
    plan: PathBuf,
    /// The base URL of each of the base's instances, in the order the pairs
    /// take them; repeat it for each instance. Two instances or more put the
    /// spread between instances of one build into the noise floor.
    #[arg(long, value_name = "URL", required = true)]
    base_url: Vec<String>,
    /// The process id of each base instance, in the order of `--base-url`.
    #[arg(long, value_name = "PID", group = "base", required_unless_present_any = ["base_cgroup", "base_container"])]
    base_pid: Vec<u32>,
    /// The cgroup v2 directory of each base instance.
    #[arg(long, value_name = "DIR", group = "base")]
    base_cgroup: Vec<PathBuf>,
    /// The container id of each base instance, full or leading.
    #[arg(long, value_name = "ID", group = "base")]
    base_container: Vec<String>,
    /// The PostgreSQL database of each base instance, whose transactions
    /// are counted; none, or one per instance.
    #[arg(
        long,
        value_name = "URL",
        env = "FERROHEALTH_PERF_BASE_DATABASE_URL",
        hide_env_values = true
    )]
    base_database_url: Vec<String>,
    /// The MLLP listener of each base instance, `host:port`; none, or one
    /// per instance.
    #[arg(long, value_name = "HOST:PORT")]
    base_mllp_address: Vec<String>,
    /// The base URL of each of the head's instances, as `--base-url` is of
    /// the base's; the idle phase measures the first.
    #[arg(long, value_name = "URL", required = true)]
    head_url: Vec<String>,
    /// The process id of each head instance, in the order of `--head-url`.
    #[arg(long, value_name = "PID", group = "head", required_unless_present_any = ["head_cgroup", "head_container"])]
    head_pid: Vec<u32>,
    /// The cgroup v2 directory of each head instance.
    #[arg(long, value_name = "DIR", group = "head")]
    head_cgroup: Vec<PathBuf>,
    /// The container id of each head instance, full or leading.
    #[arg(long, value_name = "ID", group = "head")]
    head_container: Vec<String>,
    /// The PostgreSQL database of each head instance, whose transactions
    /// are counted and, for the first, held to the idle limit; none, or one
    /// per instance.
    #[arg(
        long,
        value_name = "URL",
        env = "FERROHEALTH_PERF_HEAD_DATABASE_URL",
        hide_env_values = true
    )]
    head_database_url: Vec<String>,
    /// The MLLP listener of each head instance, `host:port`; none, or one
    /// per instance.
    #[arg(long, value_name = "HOST:PORT")]
    head_mllp_address: Vec<String>,
    /// A value of the base's plan, `NAME=VALUE`, filling each `@NAME@` of
    /// its request paths, header values, bodies and message files on every
    /// instance, or `N:NAME=VALUE` on instance `N` alone, from 1; repeat it
    /// for each name.
    #[arg(long = "base-var", value_name = "NAME=VALUE")]
    base_vars: Vec<String>,
    /// A value of the head's plan, as `--base-var` is of the base's.
    #[arg(long = "head-var", value_name = "NAME=VALUE")]
    head_vars: Vec<String>,
    #[command(flatten)]
    run: AbRun,
}

#[derive(Debug, Args)]
struct CompareArgs {
    /// The saved JSON report.
    #[arg(long, value_name = "PATH")]
    report: PathBuf,
    #[command(flatten)]
    output: Output,
}

/// Parses `--pairs`: an even count of at least two, so the head runs first in
/// as many pairs as the base and a drift over the job leans on neither (#283).
fn even_pairs(value: &str) -> Result<u32, String> {
    let pairs: u32 = value
        .parse()
        .map_err(|error| format!("{value} is not a count of pairs: {error}"))?;
    if pairs >= 2 && pairs.is_multiple_of(2) {
        Ok(pairs)
    } else {
        Err(format!(
            "{pairs} is not an even count of at least 2: an odd count runs the head second in \
             most of the pairs, so a drift over the job leans against it"
        ))
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match dispatch(cli.command) {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            let mut text = format!("ferrohealth-perf: {error}");
            let mut cause = error.source();
            while let Some(inner) = cause {
                text.push_str(": ");
                text.push_str(&inner.to_string());
                cause = inner.source();
            }
            eprintln!("{text}");
            ExitCode::from(HARNESS)
        }
    }
}

fn dispatch(command: Command) -> Result<u8, Box<dyn Error>> {
    match command {
        Command::Run(args) => run_command(args),
        Command::Ab(args) => ab_command(args),
        Command::Compare(args) => compare_command(&args),
        Command::Merge(args) => merge_command(&args),
        Command::Base(args) => base_command(&args),
        Command::Gate(args) => gate_command(args),
    }
}

fn gate_command(args: GateArgs) -> Result<u8, Box<dyn Error>> {
    let base = match args.base_dir {
        Some(dir) => BaseTree::Dir(dir),
        None => BaseTree::Resolve {
            reference: args.base_ref,
            contract: args.contract,
        },
    };
    let options = GateOptions {
        plan: args.plan,
        arm: args.arm,
        build: args.build,
        base,
        head_dir: args.head_dir,
        work_dir: args.work_dir,
        command_within: std::time::Duration::from_secs(args.command_secs),
        cgroup_root: args.run.cgroup_root,
        pairs: args.run.pairs,
        out_dir: args.run.out_dir,
    };
    let result = runtime()?.block_on(ferrohealth_perf::gate::run(&options))?;
    if let Some(base) = &result.base {
        println!("base: {}, {}", base.commit, base.reason);
    }
    publish(&result.ab.summary, args.run.summary.as_deref())?;
    println!("report: {}", result.ab.report_path.display());
    Ok(result.ab.verdict.outcome.code())
}

fn base_command(args: &BaseArgs) -> Result<u8, Box<dyn Error>> {
    let base =
        ferrohealth_perf::base::resolve(&args.repo, args.reference.as_deref(), &args.contract)?;
    println!("{}", base.commit);
    println!("{}", base.reason);
    Ok(0)
}

fn merge_command(args: &MergeArgs) -> Result<u8, Box<dyn Error>> {
    let into = Baselines::read(&args.baseline)?;
    let mut inputs = Vec::new();
    for job in &args.jobs {
        let file = Baselines::read(job)?
            .ok_or_else(|| format!("the job baseline {} does not exist", job.display()))?;
        inputs.push(file);
    }
    let written = jiff::Timestamp::now().to_string();
    let (file, merged) =
        ferrohealth_perf::baseline::merge(into, &inputs, env!("CARGO_PKG_VERSION"), &written)?;
    file.write(&args.baseline)?;
    println!("merged into {}:", args.baseline.display());
    for model in merged {
        println!("- the host {} over {} jobs", model.model, model.jobs);
    }
    Ok(0)
}

fn run_command(args: RunArgs) -> Result<u8, Box<dyn Error>> {
    let plan = Plan::read(&args.plan)?;
    let target = if args.no_process {
        Target::Unseen
    } else {
        target(args.pid, args.cgroup, args.container, &args.cgroup_root)?
    };
    let options = RunOptions {
        plan,
        target,
        base_url: SecretUrl::new(args.base_url),
        mllp_address: args.mllp_address,
        database_url: args.database_url.map(SecretUrl::new),
        baseline: args.output.baseline.clone(),
        out_dir: args.out_dir,
        update: args.update,
        runs: args.runs.unwrap_or(DEFAULT_RUNS),
    };
    let result = runtime()?.block_on(run(&options))?;
    publish(&result.summary, args.output.summary.as_deref())?;
    println!("report: {}", result.report_path.display());
    Ok(result.verdict.outcome.code())
}

/// The server a process id, a cgroup or a container id names.
fn target(
    pid: Option<u32>,
    cgroup: Option<PathBuf>,
    container: Option<String>,
    cgroup_root: &Path,
) -> Result<Target, Box<dyn Error>> {
    Ok(match (pid, cgroup, container) {
        (Some(pid), _, _) => Target::Pid(pid),
        (_, Some(dir), _) => Target::Cgroup(dir),
        (_, _, Some(id)) => Target::Cgroup(container_cgroup(cgroup_root, &id)?),
        (None, None, None) => return Err("give a process id, a cgroup or a container".into()),
    })
}

fn runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
}

fn ab_command(args: AbArgs) -> Result<u8, Box<dyn Error>> {
    let base = servers(
        "base",
        ArmFlags {
            urls: args.base_url,
            pids: args.base_pid,
            cgroups: args.base_cgroup,
            containers: args.base_container,
            databases: args
                .base_database_url
                .into_iter()
                .map(SecretUrl::new)
                .collect(),
            mllp: args.base_mllp_address,
        },
        &args.run.cgroup_root,
    )
    .map_err(flag_error)?;
    let head = servers(
        "head",
        ArmFlags {
            urls: args.head_url,
            pids: args.head_pid,
            cgroups: args.head_cgroup,
            containers: args.head_container,
            databases: args
                .head_database_url
                .into_iter()
                .map(SecretUrl::new)
                .collect(),
            mllp: args.head_mllp_address,
        },
        &args.run.cgroup_root,
    )
    .map_err(flag_error)?;
    let values = ArmValues {
        base: Values::per_instance(&args.base_vars, base.count())
            .map_err(|e| format!("--base-var: {e}"))?,
        head: Values::per_instance(&args.head_vars, head.count())
            .map_err(|e| format!("--head-var: {e}"))?,
    };
    let options = AbOptions {
        plan: Plan::read(&args.plan)?,
        base,
        head,
        pairs: args.run.pairs,
        out_dir: args.run.out_dir,
    };
    let result = runtime()?.block_on(ferrohealth_perf::ab::run_with(&options, &values))?;
    publish(&result.summary, args.run.summary.as_deref())?;
    println!("report: {}", result.report_path.display());
    Ok(result.verdict.outcome.code())
}

/// An arm error of `ab`, naming the flags.
fn flag_error(error: ArmError) -> Box<dyn Error> {
    match error {
        ArmError::Count {
            arm,
            what,
            count,
            given,
        } => format!("--{arm}-url names {count} instance(s) but --{arm}-{what} {given}").into(),
        ArmError::Empty(arm) => format!("--{arm}-url names no instance").into(),
        other @ ArmError::Container { .. } => other.into(),
    }
}

fn compare_command(args: &CompareArgs) -> Result<u8, Box<dyn Error>> {
    let report = match Report::read(&args.report) {
        Ok(report) => report,
        // NOTE: no specification governs this: our own design; a file that is no run report is read as an A/B report, and its own error names it when it is neither.
        Err(ReportError::Parse { .. }) => {
            let report = AbReport::read(&args.report)?;
            let values = ferrohealth_perf::ab::recorded_values(&args.report)?;
            let verdict = ferrohealth_perf::ab::judge::judge(&report)?;
            publish(
                &summary::ab_markdown_with_values(&report, &verdict, &values),
                args.output.summary.as_deref(),
            )?;
            return Ok(verdict.outcome.code());
        }
        Err(error) => return Err(error.into()),
    };
    let baseline = Baselines::read(&args.output.baseline)?;
    let verdict = judge_file(&report, baseline.as_ref(), false)?;
    publish(
        &summary::markdown(&report, &verdict),
        args.output.summary.as_deref(),
    )?;
    Ok(verdict.outcome.code())
}

/// Prints the summary, writes it to `path`, and appends it to the step
/// summary of a GitHub Actions job.
#[expect(
    clippy::disallowed_methods,
    reason = "GitHub Actions names the job summary file in GITHUB_STEP_SUMMARY, which is no configuration"
)]
fn publish(text: &str, path: Option<&Path>) -> Result<(), Box<dyn Error>> {
    print!("{text}");
    if let Some(path) = path {
        std::fs::write(path, text)?;
    }
    if let Some(step) = std::env::var_os("GITHUB_STEP_SUMMARY").filter(|s| !s.is_empty()) {
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(step)?;
        file.write_all(text.as_bytes())?;
    }
    Ok(())
}
