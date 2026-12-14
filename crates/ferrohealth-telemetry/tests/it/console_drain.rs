// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The installed console writes its lines on its own thread, and
//! `Telemetry::shutdown`, which a server calls in the drain that follows
//! `SIGTERM`, writes every line queued before it; dropping the telemetry
//! does the same for a `main` that returns early without the shutdown. Each
//! child half installs the process subscriber, so it runs in a child process
//! of this test binary that ends right after the shutdown or the drop.

use std::process::{Command, Output};

use ferrohealth_telemetry::section::{Format, TelemetrySection};
use ferrohealth_telemetry::telemetry::{Console, InitError, Service, Telemetry};

/// Asks the child half to run.
const CHILD: &str = "FERROHEALTH_TELEMETRY_CONSOLE_DRAIN";

/// The lines the child emits, more than the channel holds, so emitters wait
/// for room on the way.
const LINES: usize = 40_000;

/// The child half: the console installed on stdout, `LINES` lines, then the
/// shutdown of the drain and the end of the process at once, as a server's
/// `main` returns after its drain.
#[test]
#[ignore = "the child half of the_lines_before_the_shutdown_reach_stdout, run in its own process"]
#[expect(
    clippy::exit,
    reason = "the process ends right after the shutdown, with no time for the writer thread to catch up"
)]
#[expect(
    clippy::disallowed_methods,
    reason = "a test-run switch is an environment variable of the test runner, which is no configuration"
)]
fn console_drain_child() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let telemetry = installed().expect("the console installs");
    telemetry.shutdown().expect("the shutdown");
    tracing::info!("after the shutdown");
    std::process::exit(0);
}

/// Runs the ignored child half `child` in a child process.
fn run_child(child: &str) -> std::io::Result<Output> {
    Command::new(std::env::current_exe()?)
        .args([
            child,
            "--exact",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, "1")
        .output()
}

/// Returns the stdout of the child that wrote `output`, once it exited with
/// success.
fn stdout_of(output: &Output) -> String {
    assert!(
        output.status.success(),
        "the child failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Asserts `stdout` holds each queued line exactly once, in order.
fn assert_every_queued_line_once(stdout: &str) {
    let queued: Vec<&str> = stdout
        .lines()
        .filter(|line| line.contains("\"message\":\"a queued line\""))
        .collect();
    assert_eq!(LINES, queued.len(), "every queued line is written once");
    assert!(
        queued
            .iter()
            .enumerate()
            .all(|(index, line)| line.contains(&format!("\"line\":{index}"))),
        "the lines keep their order"
    );
}

/// Installs the console on stdout and emits `LINES` lines.
fn installed() -> Result<Telemetry, InitError> {
    let section = TelemetrySection {
        format: Format::Json,
        ..TelemetrySection::default()
    };
    let telemetry = Telemetry::new(&section, Service::new("child", "0"))?;
    telemetry.install(&section, &Console::new(false, None))?;
    for line in 0..LINES {
        tracing::info!(line, "a queued line");
    }
    Ok(telemetry)
}

#[test]
fn the_lines_before_the_shutdown_reach_stdout() {
    let stdout =
        stdout_of(&run_child("console_drain::console_drain_child").expect("the child runs"));
    assert_every_queued_line_once(&stdout);
    assert!(
        stdout.contains("\"message\":\"after the shutdown\""),
        "a line after the shutdown is written too"
    );
}

/// The child half of an early return: the refusal is logged and `main`
/// returns its error without the shutdown, dropping the telemetry on the
/// way out, and the process ends at once.
#[test]
#[ignore = "the child half of an_early_return_without_the_shutdown_keeps_its_lines, run in its own process"]
#[expect(
    clippy::exit,
    reason = "the process ends right after the drop, with no time for the writer thread to catch up"
)]
#[expect(
    clippy::disallowed_methods,
    reason = "a test-run switch is an environment variable of the test runner, which is no configuration"
)]
fn early_return_child() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    assert!(serve().is_err(), "the start is refused");
    std::process::exit(0);
}

/// A `serve` that returns its refusal without the shutdown, dropping the
/// telemetry on the way out.
fn serve() -> Result<(), Box<dyn std::error::Error>> {
    let _telemetry = installed()?;
    tracing::error!("the refusal that ends the start");
    Err("refused".into())
}

#[test]
fn an_early_return_without_the_shutdown_keeps_its_lines() {
    let stdout =
        stdout_of(&run_child("console_drain::early_return_child").expect("the child runs"));
    assert_every_queued_line_once(&stdout);
    assert_eq!(
        1,
        stdout.matches("the refusal that ends the start").count(),
        "the line saying why the start ended is written"
    );
}

/// The child half of a shutdown followed by the drop of the telemetry.
#[test]
#[ignore = "the child half of a_drop_after_the_shutdown_writes_each_line_once, run in its own process"]
#[expect(
    clippy::exit,
    reason = "the process ends right after the drop, with no time for the writer thread to catch up"
)]
#[expect(
    clippy::disallowed_methods,
    reason = "a test-run switch is an environment variable of the test runner, which is no configuration"
)]
fn shutdown_then_drop_child() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let telemetry = installed().expect("the console installs");
    telemetry.shutdown().expect("the shutdown");
    tracing::info!("between the shutdown and the drop");
    drop(telemetry);
    tracing::info!("after the drop");
    std::process::exit(0);
}

#[test]
fn a_drop_after_the_shutdown_writes_each_line_once() {
    let stdout =
        stdout_of(&run_child("console_drain::shutdown_then_drop_child").expect("the child runs"));
    assert_every_queued_line_once(&stdout);
    for line in ["between the shutdown and the drop", "after the drop"] {
        assert_eq!(1, stdout.matches(line).count(), "{line} is written once");
    }
}
