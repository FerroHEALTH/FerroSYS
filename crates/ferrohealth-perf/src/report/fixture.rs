// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A report built in memory, for the tests of the modules that read one.

use std::collections::BTreeMap;
use std::time::Duration;

use crate::fingerprint::Fingerprint;
use crate::histogram;
use crate::report::{
    GroupReport, IdleReport, LoadReport, PlanIdentity, Report, SCHEMA, TargetInfo,
};

/// A load phase whose one group, `read`, answered `n` requests per half at
/// `latency_ms`, over a measured window of ten seconds.
pub(crate) fn load(latency_ms: u64, n: u64) -> LoadReport {
    tailed(latency_ms, latency_ms, n)
}

/// A load phase like [`load`] whose slowest one in fifty requests of each
/// half took `tail_ms`, so its p99 moves while its p50 and p95 hold.
pub(crate) fn tailed(latency_ms: u64, tail_ms: u64, n: u64) -> LoadReport {
    let mut half = histogram::empty();
    for i in 0..n {
        let ms = if i % 50 == 0 { tail_ms } else { latency_ms };
        histogram::record(&mut half, Duration::from_millis(ms));
    }
    LoadReport {
        measured_secs: 10.0,
        planned: 2 * n,
        sent: 2 * n,
        saturated: false,
        lag_p50_ms: Some(0.05),
        lag_p99_ms: Some(0.5),
        lag_max_ms: Some(0.8),
        max_lag_ms: 10,
        stall_ratio: Some(10.0),
        peak_memory_bytes: Some(100_000_000),
        cpu_ms: Some(2.0 * 100.0 * 0.5),
        transactions: Some(2 * n),
        halves: None,
        groups: BTreeMap::from([(
            "read".to_owned(),
            GroupReport::new(2 * n, &half, &half).unwrap(),
        )]),
        failures: BTreeMap::new(),
    }
}

/// A quiet run of [`load`] at 10 ms over 250 requests per half.
pub(crate) fn report() -> Report {
    Report {
        schema: SCHEMA,
        tool: "0.0.0".to_owned(),
        started: "2026-11-06T10:00:00Z".to_owned(),
        finished: "2026-11-06T10:02:00Z".to_owned(),
        host: Fingerprint {
            arch: "x86_64".to_owned(),
            os: "linux".to_owned(),
            available_parallelism: Some(4),
            cpu_model: None,
            total_memory_bytes: None,
        },
        target: TargetInfo {
            process: "process 1".to_owned(),
            base_url: "http://127.0.0.1:8080".to_owned(),
            database: Some("app".to_owned()),
            mllp: None,
        },
        plan: PlanIdentity {
            rate: 50.0,
            warmup_secs: 2,
            duration_secs: 10,
            requests: 1,
            groups: vec!["read".to_owned()],
            seed: None,
        },
        idle: IdleReport {
            duration_secs: 60.0,
            cpu_percent: Some(0.3),
            max_cpu_percent: 2.0,
            transactions_per_second: Some(0.1),
            max_transactions_per_second: 5.0,
            memory_start_bytes: Some(90_000_000),
            memory_end_bytes: Some(90_000_000),
        },
        load: load(10, 250),
        calibration: Vec::new(),
        confirmations: Vec::new(),
    }
}
