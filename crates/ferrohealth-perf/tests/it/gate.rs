// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The binary's gate mode: a product's arm command starts each arm and
//! writes its values file, and the gate runs `ab` over both and stops
//! both on every way out.

use std::path::Path;
use std::process::{Command, Output};
use std::time::Duration;

use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::support;

/// The arm command of these tests: a `sleep` stands for the arm's server,
/// its URL is the arm's mock, and the head stops through a `STOP` line
/// that leaves a mark. `HEAD_FAILS` makes the head's command exit 1 after
/// it started its process and wrote its file.
const ARM: &str = r##"
case "$FERROHEALTH_PERF_ARM" in base) url=$BASE_URI ;; head) url=$HEAD_URI ;; esac
sleep 300 > /dev/null 2>&1 &
pid=$!
echo "$pid" > "$WORK/$FERROHEALTH_PERF_ARM.pid"
{
  echo "# the $FERROHEALTH_PERF_ARM arm in $FERROHEALTH_PERF_DIR"
  echo "URL=$url"
  echo "PID=$pid"
  if [ "$FERROHEALTH_PERF_ARM" = head ]; then
    echo "STOP=touch $WORK/head.stopped; kill $pid"
  fi
} > "$FERROHEALTH_PERF_VALUES"
if [ "$FERROHEALTH_PERF_ARM" = head ] && [ -n "$HEAD_FAILS" ]; then exit 1; fi
"##;

async fn server() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/ok"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    server
}

/// Runs the gate over the two mocks with `HEAD_FAILS` set or not, from a
/// working directory under `dir`; with `resolve`, `dir` is a repository
/// whose previous release is the base, extracted by the gate.
async fn gate(dir: &Path, head_fails: bool, resolve: bool) -> Output {
    let (base, head) = (server().await, server().await);
    let plan = dir.join("plan.toml");
    std::fs::write(&plan, support::plan(&support::request("ok", "/ok", 200))).unwrap();
    let work = dir.join("work");
    let mut command = Command::new(env!("CARGO_BIN_EXE_ferrohealth-perf"));
    command
        .args([
            "gate",
            "--plan",
            plan.to_str().unwrap(),
            "--arm",
            ARM,
            "--build",
            "echo built > \"$WORK/$FERROHEALTH_PERF_ARM.built\"",
            "--head-dir",
            dir.to_str().unwrap(),
            "--work-dir",
            work.to_str().unwrap(),
            "--pairs",
            "2",
            "--out-dir",
            dir.join("reports").to_str().unwrap(),
        ])
        .env("BASE_URI", base.uri())
        .env("HEAD_URI", head.uri())
        .env("WORK", &work)
        .env("GITHUB_STEP_SUMMARY", dir.join("step.md"))
        .env_remove("FERROHEALTH_PERF_BASE_DATABASE_URL")
        .env_remove("FERROHEALTH_PERF_HEAD_DATABASE_URL");
    if head_fails {
        command.env("HEAD_FAILS", "1");
    }
    if resolve {
        release(dir);
        command.current_dir(dir).args(["--contract", "plan.toml"]);
    } else {
        command.args(["--base-dir", dir.to_str().unwrap()]);
    }
    command.output().unwrap()
}

/// Makes `dir` a repository whose release `v1.0.0` carries the plan, with
/// one commit after it.
fn release(dir: &Path) {
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "tag.gpgsign=false",
                "-c",
                "user.name=perf",
                "-c",
                "user.email=perf@example.invalid",
            ])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    };
    git(&["init", "--quiet"]);
    git(&["add", "plan.toml"]);
    git(&["commit", "--quiet", "-m", "one"]);
    git(&["tag", "v1.0.0"]);
    git(&["commit", "--quiet", "--allow-empty", "-m", "two"]);
}

/// Whether the process the arm wrote to `<arm>.pid` still runs.
fn alive(work: &Path, arm: &str) -> bool {
    let pid = std::fs::read_to_string(work.join(format!("{arm}.pid"))).unwrap();
    Command::new("kill")
        .args(["-0", pid.trim()])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

/// Waits up to five seconds for `arm`'s process to be gone.
fn gone(work: &Path, arm: &str) -> bool {
    for _ in 0..50 {
        if !alive(work, arm) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

#[tokio::test(flavor = "multi_thread")]
async fn the_gate_builds_starts_judges_and_stops_both_arms() {
    let dir = tempfile::tempdir().unwrap();
    let output = gate(dir.path(), false, false).await;
    let stdout = String::from_utf8_lossy(&output.stdout);
    // NOTE: no specification governs this: our own design; a verdict of any kind, an unjudgeable run on a busy host included, shows the gate reached its report.
    assert!(
        stdout.contains("report: "),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let work = dir.path().join("work");
    for arm in ["base", "head"] {
        assert!(work.join(format!("{arm}.built")).exists(), "{arm} built");
        assert!(gone(&work, arm), "the {arm}'s process is stopped");
    }
    assert!(work.join("head.stopped").exists(), "the head's STOP ran");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_arm_command_that_fails_still_has_both_arms_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let output = gate(dir.path(), true, false).await;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(Some(2), output.status.code(), "{stderr}");
    assert!(
        stderr.contains("the arm command of the head exited"),
        "{stderr}"
    );
    let work = dir.path().join("work");
    assert!(gone(&work, "base"), "the base is stopped");
    assert!(gone(&work, "head"), "the head is stopped");
    assert!(work.join("head.stopped").exists(), "the head's STOP ran");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_gate_resolves_and_extracts_the_base_when_given_no_tree() {
    let dir = tempfile::tempdir().unwrap();
    let output = gate(dir.path(), false, true).await;
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("base: ") && stdout.contains("the previous release v1.0.0"),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let work = dir.path().join("work");
    assert!(work.join("base-tree/plan.toml").exists(), "the base's tree");
    assert!(gone(&work, "base") && gone(&work, "head"));
}
