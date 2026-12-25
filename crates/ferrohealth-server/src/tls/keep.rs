// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What keeps a listener's TLS current: its files read again on every
//! `SIGHUP` and every `reload_interval` of its table.
//!
//! No specification governs the reload: our own design.

use std::sync::Arc;
use std::time::Duration;

use super::ReloadableTls;

impl ReloadableTls {
    /// Reads the files again on every `SIGHUP` and every `reload_interval` of
    /// the table, until the future is dropped.
    ///
    /// `serve::run` runs it for the HTTP listener. A product with a listener of
    /// its own, such as one for MLLP, spawns it beside that listener, takes
    /// [`ReloadableTls::current`] for each connection, and aborts the task when
    /// the listener ends. Files that do not read are logged by the key that names
    /// the certificate, and the running configuration stays.
    pub async fn keep(self: Arc<Self>) {
        tokio::join!(on_signal(&self), on_interval(&self));
    }
}

/// Reads the files of `tls` again on every `SIGHUP`.
#[cfg(unix)]
async fn on_signal(tls: &ReloadableTls) {
    let mut hangups = match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup()) {
        Ok(hangups) => hangups,
        Err(error) => {
            tracing::error!(%error, "cannot listen for SIGHUP; the TLS files are not read again on it");
            return;
        }
    };
    while hangups.recv().await.is_some() {
        read_again(tls, "SIGHUP");
    }
}

/// Waits for nothing: the platform has no `SIGHUP`.
#[cfg(not(unix))]
async fn on_signal(_tls: &ReloadableTls) {
    std::future::pending::<()>().await;
}

/// Reads the files of `tls` again every `reload_interval`, never when the table
/// sets none.
async fn on_interval(tls: &ReloadableTls) {
    let Some(period) = tls
        .section()
        .reload_interval
        .map(ferrohealth_config::units::Duration::get)
    else {
        return;
    };
    every(tls, period).await;
}

/// Reads the files of `tls` again every `period`.
#[expect(
    clippy::infinite_loop,
    reason = "the reload runs until its task is dropped, and an async fn cannot return `!`"
)]
async fn every(tls: &ReloadableTls, period: Duration) {
    let mut ticks = tokio::time::interval(period);
    ticks.tick().await;
    loop {
        ticks.tick().await;
        read_again(tls, "interval");
    }
}

/// Reads the files of `tls` again, and logs the outcome.
fn read_again(tls: &ReloadableTls, cause: &'static str) {
    let listener = tls.keys().certificate_file();
    match tls.reload() {
        Ok(()) => tracing::info!(cause, listener, "the TLS files were read again"),
        Err(error) => {
            tracing::error!(cause, listener, %error, "the TLS files do not read; the running configuration stays");
        }
    }
}
