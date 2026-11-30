// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The installed console writes its lines on its own thread, and
//! `Telemetry::shutdown`, which a server calls in the drain that follows
//! `SIGTERM`, writes every line queued before it. The child half installs
//! the process subscriber, so it runs in a child process of this test
//! binary that ends right after the shutdown.

use std::process::Command;

use ferrohealth_telemetry::section::{Format, TelemetrySection};
use ferrohealth_telemetry::telemetry::{Console, Service, Telemetry};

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
fn console_drain_child() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let section = TelemetrySection {
        format: Format::Json,
        ..TelemetrySection::default()
    };
    let telemetry = Telemetry::new(&section, Service::new("child", "0")).expect("telemetry");
    telemetry
        .install(&section, &Console::new(false, None))
        .expect("the subscriber installs");
    for line in 0..LINES {
        tracing::info!(line, "a queued line");
    }
    telemetry.shutdown().expect("the shutdown");
    tracing::info!("after the shutdown");
    std::process::exit(0);
}

#[test]
fn the_lines_before_the_shutdown_reach_stdout() {
    let output = Command::new(std::env::current_exe().expect("the test binary"))
        .args([
            "console_drain::console_drain_child",
            "--exact",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, "1")
        .output()
        .expect("the child runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "the child failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let queued: Vec<&str> = stdout
        .lines()
        .filter(|line| line.contains("\"message\":\"a queued line\""))
        .collect();
    assert_eq!(
        LINES,
        queued.len(),
        "every line before the shutdown is written"
    );
    assert!(
        queued
            .iter()
            .enumerate()
            .all(|(index, line)| line.contains(&format!("\"line\":{index}"))),
        "the lines keep their order"
    );
    assert!(
        stdout.contains("\"message\":\"after the shutdown\""),
        "a line after the shutdown is written too"
    );
}
